use proc_macro2::TokenStream as TokenStream2;
use quote::quote;

use crate::context::BuildContext;
use crate::parse::{ModelField, RelationKind};

/// For each relation, the statements that rebuild its wrapper from the
/// model's own fields and keep the runtime state of the wrapper it replaces.
pub(crate) fn build_relation_wiring(ctx: &BuildContext) -> syn::Result<Vec<TokenStream2>> {
    ctx.relation_fields
        .iter()
        .map(|field| {
            let ident = field.ident();
            let assignment = build_relation_assignment(ctx, field)?;
            Ok(quote! {
                let own = ::std::mem::take(&mut self.#ident);
                #assignment
                self.#ident.preserve_runtime_state_from(&own);
            })
        })
        .collect()
}

pub(crate) fn generate_with_relations_method(ctx: &BuildContext) -> TokenStream2 {
    let relation_wiring = &ctx.relation_wiring;
    quote! {
        /// The model with each relation wrapper built from its own fields,
        /// ready to `load()`: for a model written as a literal, since a loaded
        /// one has them already.
        pub fn with_relations(mut self) -> Self {
            self.__wire_relations();
            self
        }

        /// Build every relation wrapper from the model's own fields, keeping
        /// the runtime state of the one it replaces.
        #[doc(hidden)]
        pub fn __wire_relations(&mut self) {
            #(#relation_wiring)*
        }
    }
}

/// Emit the statements that rebuild a relation wrapper from the model's own
/// fields and assign it to `self.#ident`.
fn build_relation_assignment(ctx: &BuildContext, field: &ModelField) -> syn::Result<TokenStream2> {
    let ident = field.ident();
    let kind = field
        .relation_kind()
        .expect("relation fields have a relation wrapper type");
    let foreign_key = field.foreign_key.as_deref();

    let relation = match kind {
        RelationKind::HasOne | RelationKind::HasMany | RelationKind::HasManyThrough => {
            let local = ctx.relation_local_field(field)?;
            let (local_key_ident, local_key) = (local.ident(), local.column_name());
            let foreign_key = foreign_key.expect("validated relation foreign_key");
            let constructor = match kind {
                RelationKind::HasOne => {
                    quote!(::tideorm::relations::HasOne::new(#foreign_key, #local_key))
                }
                RelationKind::HasMany => {
                    quote!(::tideorm::relations::HasMany::new(#foreign_key, #local_key))
                }
                _ => {
                    let related_key = field.related_key.as_deref().expect("validated related_key");
                    let related_local_key = field.owner_key.as_deref().unwrap_or("id");
                    // The pivot rows are read through the pivot model, so its
                    // table is the pivot's unless one is named.
                    let pivot_table = match field.pivot.as_deref() {
                        Some(pivot) => quote!(#pivot),
                        None => {
                            let pivot_ty = field.related_types().into_iter().nth(1);
                            let pivot_ty =
                                pivot_ty.expect("relation checks require the pivot type");
                            quote!(<#pivot_ty as ::tideorm::model::ModelMeta>::table_name())
                        }
                    };
                    quote!(::tideorm::relations::HasManyThrough::new(
                        #foreign_key,
                        #related_key,
                        #local_key,
                        #related_local_key,
                        #pivot_table,
                    ))
                }
            };
            let relation_name = field.name();
            // A mistake in the shape is reported with the context's
            // attribute errors.
            let constructor = match relation_shape(field).ok().flatten() {
                Some(shape) => quote!(#constructor.__shaped(#shape)),
                None => constructor,
            };
            quote! {
                let relation = #constructor.with_parent_pk(
                    self.#local_key_ident.clone(),
                    <Self as ::tideorm::model::Model>::is_new(self),
                );
                ::tideorm::__if_entity_manager! {
                    let relation = relation
                        .with_metadata(#relation_name, <Self as ::tideorm::model::ModelMeta>::table_name());
                }
            }
        }
        RelationKind::BelongsTo => {
            let foreign_key = foreign_key.expect("validated relation foreign_key");
            let owner_key = field.owner_key.as_deref().unwrap_or("id");
            let foreign_key_ident = ctx.resolve_required_db_field_ident(foreign_key, ident)?;
            quote! {
                let relation = ::tideorm::relations::BelongsTo::new(#foreign_key, #owner_key)
                    .with_fk_value(self.#foreign_key_ident.clone());
            }
        }
        RelationKind::MorphOne | RelationKind::MorphMany => {
            let morph_name = field.morph_name.as_deref().expect("validated morph_name");
            let local = ctx.relation_local_field(field)?;
            let (local_key_ident, local_key) = (local.ident(), local.column_name());
            let wrapper = if kind == RelationKind::MorphOne {
                quote!(MorphOne)
            } else {
                quote!(MorphMany)
            };
            quote! {
                let relation = ::tideorm::relations::#wrapper::new(#morph_name, #local_key)
                    .with_parent(
                        self.#local_key_ident.clone(),
                        <Self as ::tideorm::model::ModelMeta>::table_name().to_string(),
                        <Self as ::tideorm::model::Model>::is_new(self),
                    );
            }
        }
        RelationKind::MorphTo => {
            let morph_name = field.morph_name.as_deref().expect("validated morph_name");
            let type_column = format!("{}_type", morph_name);
            let id_column = format!("{}_id", morph_name);
            let type_ident = ctx.resolve_derived_db_field_ident(&type_column, ident)?;
            let id_ident = ctx.resolve_derived_db_field_ident(&id_column, ident)?;
            quote! {
                let relation = ::tideorm::relations::MorphTo::new(#type_column, #id_column)
                    .__on::<Self>()
                    .with_values(self.#type_ident.clone(), self.#id_ident.clone());
            }
        }
        RelationKind::SelfRef => {
            let (foreign_key, foreign_key_ident) = match foreign_key {
                Some(foreign_key) => (
                    foreign_key,
                    ctx.resolve_required_db_field_ident(foreign_key, ident)?,
                ),
                None => (
                    "parent_id",
                    ctx.resolve_derived_db_field_ident("parent_id", ident)?,
                ),
            };
            // The parent is looked up by this column, so a typo is caught here
            // rather than as an unknown column at the first load.
            let local_key = ctx.relation_local_field(field)?.column_name();
            quote! {
                let relation = ::tideorm::relations::SelfRef::new(#foreign_key, #local_key)
                    .with_fk_value(self.#foreign_key_ident.clone());
            }
        }
        RelationKind::SelfRefMany => {
            let foreign_key = foreign_key.unwrap_or("parent_id");
            let local = ctx.relation_local_field(field)?;
            let (local_key_ident, local_key) = (local.ident(), local.column_name());
            quote! {
                let relation = ::tideorm::relations::SelfRefMany::new(#foreign_key, #local_key)
                    .with_parent_pk(
                        self.#local_key_ident.clone(),
                        <Self as ::tideorm::model::Model>::is_new(self),
                    );
            }
        }
    };

    Ok(quote! {
        #relation
        self.#ident = relation;
    })
}

/// The `RelationShape` a relation field's `latest`, `oldest` and `filter`
/// declare, or `None` when it declares none; an error for them on another
/// kind of relation, or for `latest` and `oldest` together.
pub(crate) fn relation_shape(field: &ModelField) -> syn::Result<Option<TokenStream2>> {
    let (latest, oldest, filter) = (&field.latest, &field.oldest, &field.filter);
    if latest.is_none() && oldest.is_none() && filter.is_none() {
        return Ok(None);
    }
    let error = |message: &str| syn::Error::new_spanned(field.ident(), message);
    if !matches!(
        field.relation_kind(),
        Some(RelationKind::HasOne | RelationKind::HasMany)
    ) {
        return Err(error(
            "`latest`, `oldest` and `filter` shape a `has_one` or `has_many` relation only",
        ));
    }
    let order = match (latest, oldest) {
        (Some(_), Some(_)) => {
            return Err(error(
                "a relation is ordered by `latest` or by `oldest`, not both",
            ));
        }
        (Some(column), None) => quote!(Some((#column, ::tideorm::query::Order::Desc))),
        (None, Some(column)) => quote!(Some((#column, ::tideorm::query::Order::Asc))),
        (None, None) => quote!(None),
    };
    let related = field
        .related_types()
        .into_iter()
        .next()
        .ok_or_else(|| error("the relation names no related model"))?;
    let filter = match filter {
        Some(path) => {
            let path: syn::Path = syn::parse_str(path).map_err(|_| {
                error("`filter` takes the path of a function, such as \"Post::published\"")
            })?;
            quote! {
                Some(#path as fn(::tideorm::query::QueryBuilder<#related>) -> ::tideorm::query::QueryBuilder<#related>)
            }
        }
        None => quote!(None),
    };
    Ok(Some(
        quote!(::tideorm::relations::RelationShape::<#related>::new(#order, #filter)),
    ))
}
