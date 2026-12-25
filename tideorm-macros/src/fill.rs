//! `#[derive(Fill)]`: an input struct that writes its fields into a model's
//! same-named fields, and no others.

use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::{Data, DeriveInput, Fields, Ident, Type, spanned::Spanned};

/// What one field of the input writes.
struct FillField {
    /// The input's field.
    source: Ident,
    /// The model field it writes.
    target: Ident,
    /// Whether the field is a `Sometimes`, which writes only when it was set.
    sometimes: bool,
}

/// Expand `#[derive(Fill)]` on `input`.
pub(crate) fn expand(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let models = fill_models(input)?;
    let Data::Struct(data) = &input.data else {
        return Err(syn::Error::new(
            input.ident.span(),
            "Fill derives only on a struct with named fields",
        ));
    };
    let Fields::Named(named) = &data.fields else {
        return Err(syn::Error::new(
            data.fields.span(),
            "Fill derives only on a struct with named fields",
        ));
    };

    let mut fields: Vec<FillField> = Vec::new();
    for field in &named.named {
        let source = field.ident.clone().expect("named field");
        if let FieldOption::Target(target) = field_options(&field.attrs)? {
            let target = target.unwrap_or_else(|| source.clone());
            if fields.iter().any(|other| other.target == target) {
                return Err(syn::Error::new(
                    source.span(),
                    format!("two fields of this input write the model's `{target}`"),
                ));
            }
            fields.push(FillField {
                sometimes: is_sometimes(&field.ty),
                target,
                source,
            });
        }
    }

    let name = &input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();
    // Read each field as `self.<field>`, so an input field named `model`
    // cannot shadow the model the impl writes.
    let writes = fields.iter().map(|field| {
        let FillField {
            source,
            target,
            sometimes,
        } = field;
        if *sometimes {
            quote!(::tideorm::Sometimes::apply_into(self.#source, &mut model.#target);)
        } else {
            quote!(model.#target = ::core::convert::Into::into(self.#source);)
        }
    });
    let writes: Vec<_> = writes.collect();

    let impls = models.iter().map(|model| {
        quote! {
            impl #impl_generics ::tideorm::Fill<#model> for #name #ty_generics #where_clause {
                #[allow(unused_variables)]
                fn fill(self, model: &mut #model) {
                    #(#writes)*
                }
            }
        }
    });
    Ok(quote!(#(#impls)*))
}

/// The models `#[fill(model = ..)]` names, at least one.
fn fill_models(input: &DeriveInput) -> syn::Result<Vec<syn::Path>> {
    let mut models = Vec::new();
    for attr in input
        .attrs
        .iter()
        .filter(|attr| attr.path().is_ident("fill"))
    {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("model") {
                models.push(meta.value()?.parse::<syn::Path>()?);
                Ok(())
            } else {
                Err(meta.error("expected `model = SomeModel`"))
            }
        })?;
    }
    if models.is_empty() {
        return Err(syn::Error::new(
            input.ident.span(),
            "Fill needs the model it fills: add `#[fill(model = SomeModel)]`",
        ));
    }
    Ok(models)
}

/// What a field's `#[fill(..)]` says.
enum FieldOption {
    /// `#[fill(skip)]`: the field writes nothing.
    Skip,
    /// The model field it writes: its own name, or `#[fill(to = name)]`.
    Target(Option<Ident>),
}

fn field_options(attrs: &[syn::Attribute]) -> syn::Result<FieldOption> {
    let mut skip = false;
    let mut target = None;
    for attr in attrs.iter().filter(|attr| attr.path().is_ident("fill")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("skip") {
                skip = true;
                Ok(())
            } else if meta.path.is_ident("to") {
                target = Some(meta.value()?.parse::<Ident>()?);
                Ok(())
            } else {
                Err(meta.error("expected `skip` or `to = model_field`"))
            }
        })?;
    }
    match (skip, target) {
        (true, Some(target)) => Err(syn::Error::new(
            target.span(),
            "a `skip` field writes nothing: drop `to` or `skip`",
        )),
        (true, None) => Ok(FieldOption::Skip),
        (false, target) => Ok(FieldOption::Target(target)),
    }
}

/// Whether `ty` is a `Sometimes<..>`, by its last path segment.
fn is_sometimes(ty: &Type) -> bool {
    match ty {
        Type::Path(path) if path.qself.is_none() => path
            .path
            .segments
            .last()
            .is_some_and(|segment| segment.ident == "Sometimes"),
        Type::Group(group) => is_sometimes(&group.elem),
        Type::Paren(paren) => is_sometimes(&paren.elem),
        _ => false,
    }
}
