use super::*;

use quote::format_ident;
use syn::Ident;

use crate::parse::{ModelField, RelationKind};

pub(super) fn generate_eager_loader_impl(ctx: &BuildContext) -> TokenStream2 {
    let struct_name = &ctx.struct_name;
    let struct_name_str = &ctx.struct_name_str;
    let valid_relations = if ctx.relation_fields.is_empty() {
        "(none)".to_string()
    } else {
        ctx.relation_fields
            .iter()
            .map(ModelField::name)
            .collect::<Vec<_>>()
            .join(", ")
    };
    let relation_arms = ctx
        .relation_fields
        .iter()
        .map(|field| build_relation_arm(ctx, field));

    let loaded_arms = ctx.relation_fields.iter().filter_map(|field| {
        eager_lookup(ctx, field)?;
        let name = field.name();
        let ident = field.ident();
        Some(quote! { #name => Some(self.#ident.is_loaded()), })
    });

    let validation_arms = ctx.relation_fields.iter().map(|field| {
        let name = field.name();
        if let Some(
            kind @ (RelationKind::MorphTo | RelationKind::SelfRef | RelationKind::SelfRefMany),
        ) = field.relation_kind()
        {
            return unsupported_relation_arm(struct_name, &name, kind);
        }
        let types = field.related_types();
        let nested = types.first().map(|ty| {
            quote! {
                if let Some(nested) = relation_tree.get_nested(#name) {
                    <#ty as ::tideorm::relations::EagerLoadModel>::__validate_relations(nested)?;
                }
            }
        });
        quote! { #name => { #nested } }
    });

    quote! {
        #[::tideorm::async_trait::async_trait]
        impl ::tideorm::relations::EagerLoadModel for #struct_name {
            fn __validate_relations(relation_tree: &::tideorm::relations::RelationTree) -> ::tideorm::Result<()> {
                for name in relation_tree.roots() {
                    match name.as_str() {
                        #(#validation_arms)*
                        _ => return Err(::tideorm::Error::query(format!(
                            "Unknown relation '{}' on {}; valid relations: {}",
                            name, #struct_name_str, #valid_relations
                        ))),
                    }
                }
                Ok(())
            }

            fn __relation_is_loaded(&self, name: &str) -> Option<bool> {
                match name {
                    #(#loaded_arms)*
                    _ => None,
                }
            }

            async fn __eager_load(
                models: &mut [Self],
                relation_tree: &::tideorm::relations::RelationTree,
            ) -> ::tideorm::Result<()> {
                <Self as ::tideorm::relations::EagerLoadModel>::__validate_relations(relation_tree)?;
                if models.is_empty() || relation_tree.is_empty() {
                    return Ok(());
                }

                for relation_name in relation_tree.roots() {
                    match relation_name.as_str() {
                        #(#relation_arms)*
                        _ => {
                            return Err(::tideorm::Error::query(format!(
                                "Unknown relation '{}' on {}; valid relations: {}",
                                relation_name,
                                #struct_name_str,
                                #valid_relations
                            )));
                        }
                    }
                }

                Ok(())
            }
        }
    }
}

/// The `with(..)` arm for one relation field.
///
/// Every declared relation gets an arm, so the "Unknown relation" catch-all is
/// only ever reached by a genuinely unknown name.
fn build_relation_arm(ctx: &BuildContext, field: &ModelField) -> TokenStream2 {
    let relation_name = field.name();
    let kind = field
        .relation_kind()
        .expect("relation fields have a relation wrapper type");
    let Some((_, related)) = eager_lookup(ctx, field) else {
        return unsupported_relation_arm(&ctx.struct_name, &relation_name, kind);
    };
    let is_many = matches!(
        kind,
        RelationKind::HasManyThrough | RelationKind::HasMany | RelationKind::MorphMany
    );

    let resolve_nested = if is_many {
        quote!(::tideorm::relations::__eager_load_nested_many)
    } else {
        quote!(::tideorm::relations::__eager_load_nested_one)
    };
    let ident = field.ident();

    quote! {
        #relation_name => {
            let related = #resolve_nested(#related, relation_tree.get_nested(#relation_name)).await?;
            for (model, related) in models.iter_mut().zip(related) {
                model.#ident.__set_loaded(related);
            }
        }
    }
}

/// The related type of `field` and the lookup that resolves the related rows
/// of every parent in one query, as `Vec<Vec<R>>` for a to-many relation or
/// `Vec<Option<R>>` for a to-one one; `None` for a relation `with(..)` has no
/// eager path for.
fn eager_lookup(ctx: &BuildContext, field: &ModelField) -> Option<(syn::Type, TokenStream2)> {
    let kind = field.relation_kind()?;
    let related_ty = field.related_types().into_iter().next()?;
    let lookup = match kind {
        RelationKind::HasManyThrough => through_lookup(ctx, field, &related_ty),
        RelationKind::HasMany
        | RelationKind::HasOne
        | RelationKind::BelongsTo
        | RelationKind::MorphOne
        | RelationKind::MorphMany => keyed_lookup(ctx, field, &related_ty, kind),
        // `MorphTo` resolves a different target type per row, and a self-referencing
        // relation nests to any depth, which no fixed set of batched queries covers.
        RelationKind::MorphTo | RelationKind::SelfRef | RelationKind::SelfRefMany => None,
    }?;
    Some((related_ty, lookup))
}

/// `Model::relations`: a typed `tideorm::relations::Relation` per relation
/// `with(..)` loads, in a struct an anonymous block holds, so its name meets
/// no other item.
pub(super) fn generate_typed_relations(ctx: &BuildContext) -> TokenStream2 {
    let struct_name = &ctx.struct_name;
    let (fields, relations): (Vec<_>, Vec<_>) = ctx
        .relation_fields
        .iter()
        .filter_map(|field| {
            let (related_ty, _) = eager_lookup(ctx, field)?;
            // Inside the struct below, `Self` would be that struct.
            let related_ty = match &related_ty {
                syn::Type::Path(path) if path.qself.is_none() && path.path.is_ident("Self") => {
                    quote!(#struct_name)
                }
                _ => quote!(#related_ty),
            };
            let ident = field.ident();
            let name = field.name();
            Some((
                quote!(pub #ident: ::tideorm::relations::Relation<#struct_name, #related_ty>),
                quote!(#ident: ::tideorm::relations::Relation::__field(#name)),
            ))
        })
        .unzip();
    if fields.is_empty() {
        return quote! {};
    }
    let relations_struct = format_ident!("{}Relations", struct_name);
    let doc = format!(
        "The relations `with()` loads on `{}`, typed: one field per relation \
         field, of the same name, so `{}::relations.<field>` names it checked \
         as it compiles.",
        ctx.struct_name_str, ctx.struct_name_str
    );
    quote! {
        const _: () = {
            // Its fields are the model's, which may be `camelCase`.
            #[allow(non_snake_case)]
            pub struct #relations_struct {
                #(#fields),*
            }

            impl #struct_name {
                #[doc = #doc]
                #[allow(non_upper_case_globals)]
                pub const relations: #relations_struct = #relations_struct {
                    #(#relations),*
                };
            }
        };
    }
}

/// Every parent's key, as JSON, in the order of `models`.
fn parent_keys(parent_key_ident: &Ident) -> TokenStream2 {
    quote! {
        &models
            .iter()
            .map(|model| ::tideorm::prelude::json!(model.#parent_key_ident))
            .collect::<Vec<_>>()
    }
}

/// The related rows of a relation keyed by one column on each side, which
/// `relations::__eager_keyed_many`/`__eager_keyed_one` read: matched by value,
/// with a `MorphOne`/`MorphMany`'s type discriminator.
fn keyed_lookup(
    ctx: &BuildContext,
    field: &ModelField,
    related_ty: &syn::Type,
    kind: RelationKind,
) -> Option<TokenStream2> {
    let (parent_key_ident, related_key, morph_type) = match kind {
        RelationKind::MorphOne | RelationKind::MorphMany => {
            let morph_name = field.morph_name.as_deref()?;
            let type_column = format!("{}_type", morph_name);
            (
                ctx.relation_local_ident(field).ok()?,
                format!("{}_id", morph_name),
                quote!(Some((#type_column, <Self as ::tideorm::model::ModelMeta>::table_name()))),
            )
        }
        RelationKind::BelongsTo => (
            ctx.resolve_required_db_field_ident(field.foreign_key.as_deref()?, field.ident())
                .ok()?,
            field.owner_key.as_deref().unwrap_or("id").to_string(),
            quote!(None),
        ),
        _ => (
            ctx.relation_local_ident(field).ok()?,
            field.foreign_key.clone()?,
            quote!(None),
        ),
    };
    let lookup = if matches!(kind, RelationKind::HasMany | RelationKind::MorphMany) {
        quote!(__eager_keyed_many)
    } else {
        quote!(__eager_keyed_one)
    };
    let parent_keys = parent_keys(&parent_key_ident);

    // A shape the derive refuses is reported where the relation is wired.
    let shape = crate::relation_gen::relation_shape(field)
        .ok()
        .flatten()
        .unwrap_or_else(|| quote!(::tideorm::relations::RelationShape::default()));

    Some(quote! {
        ::tideorm::relations::#lookup::<#related_ty>(#parent_keys, #related_key, #morph_type, #shape).await?
    })
}

/// The related rows of a `HasManyThrough`, which `relations::__eager_through`
/// reads through the pivot.
fn through_lookup(
    ctx: &BuildContext,
    field: &ModelField,
    related_ty: &syn::Type,
) -> Option<TokenStream2> {
    let pivot_ty = field.related_types().get(1)?.clone();
    let parent_key_ident = ctx.relation_local_ident(field).ok()?;
    let foreign_key = field.foreign_key.as_deref()?;
    let related_key = field.related_key.as_deref()?;
    let related_local_key = field.owner_key.as_deref().unwrap_or("id");
    let parent_keys = parent_keys(&parent_key_ident);

    Some(quote! {
        ::tideorm::relations::__eager_through::<#related_ty, #pivot_ty>(
            #parent_keys,
            #foreign_key,
            #related_key,
            #related_local_key,
        )
        .await?
    })
}

/// Arm for a relation `with(..)` cannot resolve.
///
/// These relations are declared, wired and lazily loadable, so falling into the
/// generic "Unknown relation" catch-all reads like a typo. Name the limitation
/// and point at the lazy path instead.
fn unsupported_relation_arm(
    struct_name: &Ident,
    relation_name: &str,
    kind: RelationKind,
) -> TokenStream2 {
    let message = format!(
        "Relation '{}' on {} cannot be eager loaded: `with(..)` has no eager path for {} relations; load it lazily with `model.{}.load().await`",
        relation_name,
        struct_name,
        kind.wrapper(),
        relation_name
    );

    quote! {
        #relation_name => {
            return Err(::tideorm::Error::query(#message));
        }
    }
}
