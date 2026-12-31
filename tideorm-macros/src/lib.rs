//! TideORM Procedural Macros
//!
//! This crate provides derive macros for TideORM models.
//!
//! It also carries the entity derives and attributes that TideORM
//! re-exports from `tideorm::orm`. They read `#[orm(...)]` attributes and
//! their expansions name absolute `::tideorm::orm::` paths, like the `Model`
//! derive's.

mod case;
mod context;
mod crate_name;
mod entity_gen;
mod fill;
mod meta_support;
mod model_trait;
mod orm;
mod parse;
mod relation_gen;
mod rules;
mod scope_gen;
mod serde_gen;
mod serde_names;
mod tokenization_gen;
mod type_paths;
mod validation_gen;

use darling::FromDeriveInput;
use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::{DeriveInput, parse_macro_input};

use context::BuildContext;
use entity_gen::generate_entity_support;
use meta_support::{ExistingDerives, detect_existing_derives};
use model_trait::generate_model_support;
use parse::{ModelInput, parse_field_index_attributes, parse_index_attributes};
use scope_gen::generate_query_scope_support;
use serde_gen::generate_trait_impls;
use tokenization_gen::generate_tokenizable_impl;
use validation_gen::generate_validation_impl;

#[proc_macro_derive(Model, attributes(tideorm, index, unique_index, validate))]
pub fn derive_model(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    let existing_derives = detect_existing_derives(&input.attrs);
    let mut indexes = parse_index_attributes(&input.attrs);
    indexes.extend(parse_field_index_attributes(&input.data));

    let model_input = match ModelInput::from_derive_input(&input) {
        Ok(value) => value,
        Err(error) => return error.write_errors().into(),
    };

    crate_name::resolve(generate_model_impl(
        &model_input,
        indexes,
        &existing_derives,
    ))
    .into()
}

fn generate_model_impl(
    input: &ModelInput,
    indexes: Vec<parse::IndexDef>,
    existing_derives: &ExistingDerives,
) -> TokenStream2 {
    match BuildContext::new(input, indexes, existing_derives) {
        Ok(ctx) => {
            let entity_support = match generate_entity_support(&ctx) {
                Ok(tokens) => tokens,
                Err(error) => return error.to_compile_error(),
            };
            let model_support = generate_model_support(&ctx);
            let validation_impl = generate_validation_impl(&ctx);
            let trait_impls = generate_trait_impls(&ctx);
            let tokenizable_impl = generate_tokenizable_impl(&ctx);
            let attribute_errors = ctx
                .attribute_errors
                .iter()
                .map(syn::Error::to_compile_error);

            quote! {
                #(#attribute_errors)*
                #entity_support
                #model_support
                #validation_impl
                #trait_impls
                #tokenizable_impl
            }
        }
        Err(error) => error.to_compile_error(),
    }
}

#[proc_macro_attribute]
pub fn model(attr: TokenStream, item: TokenStream) -> TokenStream {
    let model_attr = TokenStream2::from(attr);
    let input = parse_macro_input!(item as DeriveInput);

    crate_name::resolve(
        expand_model(&model_attr, &input).unwrap_or_else(|error| error.to_compile_error()),
    )
    .into()
}

#[proc_macro_attribute]
pub fn scopes(_attr: TokenStream, item: TokenStream) -> TokenStream {
    let input = parse_macro_input!(item as syn::ItemImpl);

    crate_name::resolve(
        generate_query_scope_support(&input).unwrap_or_else(|error| error.to_compile_error()),
    )
    .into()
}

fn expand_model(model_attr: &TokenStream2, input: &DeriveInput) -> syn::Result<TokenStream2> {
    let name = &input.ident;
    let vis = &input.vis;
    let attrs = &input.attrs;
    let generics = &input.generics;

    let fields = match &input.data {
        syn::Data::Struct(data) => &data.fields,
        _ => {
            return Err(syn::Error::new_spanned(
                input,
                "#[tideorm::model] can only be applied to structs",
            ));
        }
    };

    let has_inline_model_options = !model_attr.is_empty();
    let has_explicit_tide_attr = attrs.iter().any(|attr| attr.path().is_ident("tideorm"));

    if has_inline_model_options && has_explicit_tide_attr {
        return Err(syn::Error::new_spanned(
            input,
            "use either #[tideorm::model(...)] or a separate #[tideorm(...)] attribute, not both",
        ));
    }

    if let Some(derive) = attrs.iter().find(|attr| derives_model(attr)) {
        return Err(syn::Error::new_spanned(
            derive,
            "#[tideorm::model] already derives Model; remove `Model` from this #[derive(..)]",
        ));
    }

    let inline_tide_attr = if has_inline_model_options {
        Some(quote! { #[tideorm(#model_attr)] })
    } else {
        None
    };
    let struct_body = struct_body_tokens(generics, fields);

    Ok(quote! {
        #[derive(::tideorm::Model)]
        #inline_tide_attr
        #(#attrs)*
        #vis struct #name #struct_body
    })
}

/// Whether `attr` is a `#[derive(..)]` naming `Model` or `tideorm::Model`,
/// by whatever name the crate gives the dependency.
fn derives_model(attr: &syn::Attribute) -> bool {
    attr.path().is_ident("derive")
        && attr
            .parse_args_with(
                syn::punctuated::Punctuated::<syn::Path, syn::Token![,]>::parse_terminated,
            )
            .is_ok_and(|paths| {
                paths.iter().any(|path| {
                    let names: Vec<String> = path
                        .segments
                        .iter()
                        .map(|segment| segment.ident.to_string())
                        .collect();
                    match names.as_slice() {
                        [model] => model == "Model",
                        [krate, model] => crate_name::names_tideorm(krate) && model == "Model",
                        _ => false,
                    }
                })
            })
}

/// Re-emit everything after the struct name: generics, fields, `where` clause
/// and — for tuple and unit structs — the trailing `;`.
///
/// `ToTokens for syn::Generics` deliberately prints only the parameter list, so
/// interpolating `#generics` alone silently drops a `where` clause and turns a
/// bounded generic model into one whose bounds no longer hold. The clause also
/// sits in a different place per struct shape: after the fields for a tuple
/// struct, before them for a braced one.
fn struct_body_tokens(generics: &syn::Generics, fields: &syn::Fields) -> TokenStream2 {
    let where_clause = &generics.where_clause;

    match fields {
        syn::Fields::Named(_) => quote! { #generics #where_clause #fields },
        syn::Fields::Unnamed(_) => quote! { #generics #fields #where_clause ; },
        syn::Fields::Unit => quote! { #generics #where_clause ; },
    }
}

// Entry points of the `tideorm::orm` derives.

#[doc = include_str!("../docs/derive_active_enum.md")]
#[proc_macro_derive(DeriveActiveEnum, attributes(orm))]
pub fn derive_active_enum(input: TokenStream) -> TokenStream {
    let input = syn::parse_macro_input!(input as DeriveInput);

    crate_name::resolve(
        orm::derives::expand_derive_active_enum(input)
            .unwrap_or_else(syn::Error::into_compile_error),
    )
    .into()
}

/// Implements `Iterable` for an enum of unit variants: `ALL` lists them in
/// declaration order.
#[proc_macro_derive(EnumIter)]
pub fn enum_iter(input: TokenStream) -> TokenStream {
    let ast = syn::parse_macro_input!(input as DeriveInput);

    crate_name::resolve(orm::enum_iter::expand(&ast).unwrap_or_else(syn::Error::into_compile_error))
        .into()
}

/// Reads a struct from a raw result row, each named field from the column of
/// its name, for `Database::raw_as`. An `Option` field reads SQL `NULL` as
/// `None`; a column the row does not have, or a name two result columns
/// share, fails the row.
#[proc_macro_derive(FromQueryResult)]
pub fn derive_from_query_result(input: TokenStream) -> TokenStream {
    let ast = syn::parse_macro_input!(input as DeriveInput);

    crate_name::resolve(
        orm::from_query_result::expand(&ast).unwrap_or_else(syn::Error::into_compile_error),
    )
    .into()
}

/// Writes an input struct into a model: each field into the model field of its
/// name, so the model fields an input can set are the ones it declares.
///
/// Name the model with `#[fill(model = User)]` (repeat it for several). A
/// `Sometimes` field writes only when it was sent; any other field writes
/// through `Into`. A field takes `#[fill(skip)]` to write nothing, or
/// `#[fill(to = model_field)]` to write another field. See `tideorm::Fill`.
#[proc_macro_derive(Fill, attributes(fill))]
pub fn derive_fill(input: TokenStream) -> TokenStream {
    let ast = parse_macro_input!(input as DeriveInput);
    crate_name::resolve(fill::expand(&ast).unwrap_or_else(syn::Error::into_compile_error)).into()
}

#[doc = include_str!("../docs/derive_value_type.md")]
#[proc_macro_derive(DeriveValueType, attributes(orm))]
pub fn derive_value_type(input: TokenStream) -> TokenStream {
    let derive_input = syn::parse_macro_input!(input as DeriveInput);
    crate_name::resolve(
        orm::derives::expand_derive_value_type(derive_input)
            .unwrap_or_else(syn::Error::into_compile_error),
    )
    .into()
}

#[cfg(test)]
#[path = "../tests/unit/lib_tests.rs"]
mod tests;
