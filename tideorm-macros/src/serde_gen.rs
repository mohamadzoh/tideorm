use proc_macro2::TokenStream as TokenStream2;
use quote::{format_ident, quote};
use syn::Type;

use crate::context::BuildContext;
use crate::meta_support::auto_timestamp_value;
use crate::parse::{ModelField, RelationKind, is_optional_type, option_inner_type, terminal_ident};

pub(crate) fn generate_trait_impls(ctx: &BuildContext) -> TokenStream2 {
    let default_impl = generate_default_impl(ctx);
    let debug_impl = generate_debug_impl(ctx);
    let clone_impl = generate_clone_impl(ctx);
    let serialize_impl = generate_serialize_impl(ctx);
    let deserialize_impl = generate_deserialize_impl(ctx);
    quote! {
        #default_impl
        #debug_impl
        #clone_impl
        #serialize_impl
        #deserialize_impl
    }
}

fn generate_default_impl(ctx: &BuildContext) -> TokenStream2 {
    if !ctx.should_gen_default {
        return quote! {};
    }
    let struct_name = &ctx.struct_name;
    let fields = ctx.fields.iter().map(|field| {
        let ident = field.ident();
        // A key at its type's default is an unsaved one, and an encrypted
        // column's default is not the field's text.
        let value = field
            .default
            .as_deref()
            .filter(|_| !field.primary_key && !field.skip && !ctx.is_encrypted(field))
            .and_then(|sql| column_default_value(sql, &field.ty))
            .unwrap_or_else(|| quote!(Default::default()));
        quote!(#ident: #value)
    });
    // The lint takes a column default such as `3.14` for a mistyped constant.
    quote! {
        #[allow(clippy::approx_constant)]
        impl ::std::default::Default for #struct_name {
            fn default() -> Self {
                Self { #(#fields),* }.with_relations()
            }
        }
    }
}

/// The Rust value of `sql`, a column's `DEFAULT`, for a field of type `ty`:
/// a plain `true`, number or `'text'` for a field that holds one. `None` for
/// anything else, such as `CURRENT_TIMESTAMP` or an enum's text, which only
/// the database can evaluate.
fn column_default_value(sql: &str, ty: &Type) -> Option<TokenStream2> {
    if let Some(inner) = option_inner_type(ty) {
        let value = column_default_value(sql, inner)?;
        return Some(quote!(::std::option::Option::Some(#value)));
    }
    let sql = sql.trim();
    macro_rules! number {
        ($number:ty) => {
            sql.parse::<$number>().ok().map(|value| quote!(#value))
        };
    }
    match terminal_ident(ty)?.as_str() {
        "bool" => match sql.to_ascii_lowercase().as_str() {
            "true" | "1" => Some(quote!(true)),
            "false" | "0" => Some(quote!(false)),
            _ => None,
        },
        "i8" => number!(i8),
        "i16" => number!(i16),
        "i32" => number!(i32),
        "i64" => number!(i64),
        "u8" => number!(u8),
        "u16" => number!(u16),
        "u32" => number!(u32),
        "u64" => number!(u64),
        "f32" => sql
            .parse::<f32>()
            .ok()
            .filter(|value| value.is_finite())
            .map(|value| quote!(#value)),
        "f64" => sql
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
            .map(|value| quote!(#value)),
        "String" => {
            let text = sql.strip_prefix('\'')?.strip_suffix('\'')?;
            // MySQL and MariaDB read a backslash as an escape.
            if text.contains('\\') || text.replace("''", "").contains('\'') {
                return None;
            }
            let text = text.replace("''", "'");
            Some(quote!(::std::string::String::from(#text)))
        }
        _ => None,
    }
}

fn generate_debug_impl(ctx: &BuildContext) -> TokenStream2 {
    let struct_name_str = &ctx.struct_name_str;
    if !ctx.should_gen_debug {
        return quote! {};
    }
    let struct_name = &ctx.struct_name;
    // An encrypted or hidden field holds a secret in plain text, which `{:?}`
    // would carry into logs; the soft-delete column is hidden by default only.
    let soft_delete = ctx.soft_delete.as_ref().map(|(field, _)| field);
    // The `files` field holds every attachment, so a hidden one hides it all.
    let hides_attachment = ctx
        .hidden_attrs
        .iter()
        .any(|name| ctx.has_one_files.contains(name) || ctx.has_many_files.contains(name));
    let fields = ctx.fields.iter().map(|field| {
        let name = field.name();
        let ident = field.ident();
        if ctx.is_encrypted(field)
            || (ctx.hidden_attrs.contains(&name) && soft_delete != Some(ident))
            || (hides_attachment && name == "files")
        {
            quote!(.field(#name, &::std::format_args!("<redacted>")))
        } else {
            quote!(.field(#name, &self.#ident))
        }
    });
    quote! {
        impl ::std::fmt::Debug for #struct_name {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                f.debug_struct(#struct_name_str)
                    #(#fields)*
                    .finish()
            }
        }
    }
}

fn generate_clone_impl(ctx: &BuildContext) -> TokenStream2 {
    if !ctx.should_gen_clone {
        return quote! {};
    }
    let struct_name = &ctx.struct_name;
    let field_idents: Vec<_> = ctx.fields.iter().map(ModelField::ident).collect();
    quote! {
        impl ::std::clone::Clone for #struct_name {
            fn clone(&self) -> Self {
                Self { #(#field_idents: self.#field_idents.clone()),* }
            }
        }
    }
}

fn generate_serialize_impl(ctx: &BuildContext) -> TokenStream2 {
    let struct_name_str = &ctx.struct_name_str;
    if !ctx.should_gen_serialize {
        return quote! {};
    }
    let struct_name = &ctx.struct_name;
    // Relation wrappers are serialized only once something is cached in them;
    // `MorphTo` keeps no cache, so it is never serialized. A format that is
    // not self-describing (bincode, postcard) reads fields by position, so
    // there every other relation is written, as `None` when nothing is cached,
    // in the order `visit_seq` reads them back.
    let (relation_fields, other_fields) = serialized_fields(ctx);
    let relation_idents: Vec<_> = relation_fields.iter().map(|field| field.ident()).collect();
    let relation_names = relation_fields.iter().map(|field| field.name());
    let other_idents = other_fields.iter().map(|field| field.ident());
    let other_names = other_fields.iter().map(|field| field.name());
    let base_field_count = other_fields.len();
    let relation_count = relation_fields.len();
    quote! {
        impl ::tideorm::serde::Serialize for #struct_name {
            fn serialize<__S>(&self, serializer: __S) -> ::std::result::Result<__S::Ok, __S::Error>
            where
                __S: ::tideorm::serde::Serializer,
            {
                use ::tideorm::serde::ser::SerializeStruct;
                let positional = !serializer.is_human_readable();
                let relation_field_count = if positional {
                    #relation_count
                } else {
                    0usize #( + usize::from(self.#relation_idents.get_cached().is_some()))*
                };
                let mut state = serializer.serialize_struct(
                    #struct_name_str,
                    #base_field_count + relation_field_count,
                )?;
                #(state.serialize_field(#other_names, &self.#other_idents)?;)*
                #(if positional || self.#relation_idents.get_cached().is_some() {
                    state.serialize_field(#relation_names, &self.#relation_idents)?;
                })*
                state.end()
            }
        }
    }
}

/// The relation fields `Serialize` can write, every one but `MorphTo`, and
/// the other fields, each in declaration order.
fn serialized_fields(ctx: &BuildContext) -> (Vec<&ModelField>, Vec<&ModelField>) {
    ctx.fields
        .iter()
        .filter(|field| field.relation_kind() != Some(RelationKind::MorphTo))
        .partition(|field| field.relation_kind().is_some())
}

fn generate_deserialize_impl(ctx: &BuildContext) -> TokenStream2 {
    let struct_name_str = &ctx.struct_name_str;
    if !ctx.should_gen_deserialize {
        return quote! {};
    }
    let struct_name = &ctx.struct_name;
    let field_idents: Vec<_> = ctx.fields.iter().map(ModelField::ident).collect();
    let field_names: Vec<_> = ctx.fields.iter().map(ModelField::name).collect();
    let temp_idents: Vec<_> = field_idents
        .iter()
        .map(|ident| format_ident!("__field_{}", ident))
        .collect();
    // Optional fields, relation wrappers, skipped fields, an auto-increment key
    // and the managed timestamps may be left out of the input; everything else
    // is required.
    let field_defaults: Vec<bool> = ctx
        .fields
        .iter()
        .map(|field| {
            is_optional_type(&field.ty)
                || field.relation_kind().is_some()
                || field.skip
                || (ctx.pk_auto_increment && ctx.pk_idents.contains(field.ident()))
                || auto_timestamp_value(field).is_some()
        })
        .collect();
    let field_resolutions = field_idents
        .iter()
        .zip(&field_names)
        .zip(&temp_idents)
        .zip(&field_defaults)
        .map(|(((field_ident, field_name), temp_ident), use_default)| {
            if *use_default {
                quote!(#field_ident: #temp_ident.unwrap_or_default())
            } else {
                quote!(
                    #field_ident: #temp_ident.ok_or_else(|| ::tideorm::serde::de::Error::missing_field(#field_name))?
                )
            }
        });
    // A sequence holds the fields in the order `Serialize` writes them: the
    // non-relation fields, then the relations but `MorphTo`, which is never
    // written and starts empty.
    let (relation_fields, other_fields) = serialized_fields(ctx);
    let position_of = |wanted: &ModelField| {
        ctx.fields
            .iter()
            .position(|field| field.ident() == wanted.ident())
            .expect("a serialized field is a field of the model")
    };
    let seq_order: Vec<usize> = other_fields
        .iter()
        .chain(&relation_fields)
        .map(|field| position_of(field))
        .collect();
    let seq_field_resolutions = seq_order.iter().enumerate().map(|(position, &index)| {
        let temp_ident = &temp_idents[index];
        if field_defaults[index] {
            quote!(let #temp_ident = seq.next_element()?.unwrap_or_default();)
        } else {
            quote!(
                let #temp_ident = seq
                    .next_element()?
                    .ok_or_else(|| ::tideorm::serde::de::Error::invalid_length(#position, &self))?;
            )
        }
    });
    let unwritten_defaults = (0..ctx.fields.len())
        .filter(|index| !seq_order.contains(index))
        .map(|index| {
            let temp_ident = &temp_idents[index];
            quote!(let #temp_ident = ::std::default::Default::default();)
        });

    // The temporaries carry the field's name and span, so a `_private` or
    // `camelCase` field would make them warn in the model's own crate.
    quote! {
        #[allow(non_snake_case)]
        impl<'de> ::tideorm::serde::Deserialize<'de> for #struct_name {
            fn deserialize<__D>(deserializer: __D) -> ::std::result::Result<Self, __D::Error>
            where
                __D: ::tideorm::serde::Deserializer<'de>,
            {
                #[allow(non_camel_case_types)]
                enum __Field { #(#temp_idents,)* __ignore }

                struct __FieldVisitor;
                impl<'de> ::tideorm::serde::de::Visitor<'de> for __FieldVisitor {
                    type Value = __Field;
                    fn expecting(&self, formatter: &mut ::std::fmt::Formatter) -> ::std::fmt::Result {
                        formatter.write_str("field identifier")
                    }
                    fn visit_str<__E>(self, value: &str) -> ::std::result::Result<__Field, __E>
                    where
                        __E: ::tideorm::serde::de::Error,
                    {
                        match value {
                            #(#field_names => Ok(__Field::#temp_idents),)*
                            _ => Ok(__Field::__ignore),
                        }
                    }
                }

                impl<'de> ::tideorm::serde::Deserialize<'de> for __Field {
                    fn deserialize<__D>(deserializer: __D) -> ::std::result::Result<__Field, __D::Error>
                    where
                        __D: ::tideorm::serde::Deserializer<'de>,
                    {
                        deserializer.deserialize_identifier(__FieldVisitor)
                    }
                }

                struct __Visitor;
                impl<'de> ::tideorm::serde::de::Visitor<'de> for __Visitor {
                    type Value = #struct_name;
                    fn expecting(&self, formatter: &mut ::std::fmt::Formatter) -> ::std::fmt::Result {
                        formatter.write_str(concat!("struct ", #struct_name_str))
                    }
                    fn visit_map<__A>(self, mut map: __A) -> ::std::result::Result<#struct_name, __A::Error>
                    where
                        __A: ::tideorm::serde::de::MapAccess<'de>,
                    {
                        #(let mut #temp_idents: Option<_> = None;)*
                        while let Some(key) = map.next_key()? {
                            match key {
                                #(__Field::#temp_idents => {
                                    if #temp_idents.is_some() {
                                        return Err(::tideorm::serde::de::Error::duplicate_field(#field_names));
                                    }
                                    #temp_idents = Some(map.next_value()?);
                                })*
                                __Field::__ignore => {
                                    let _ = map.next_value::<::tideorm::serde::de::IgnoredAny>()?;
                                }
                            }
                        }
                        let model = #struct_name {
                            #(#field_resolutions,)*
                        };
                        Ok(model.with_relations())
                    }
                    fn visit_seq<__A>(self, mut seq: __A) -> ::std::result::Result<#struct_name, __A::Error>
                    where
                        __A: ::tideorm::serde::de::SeqAccess<'de>,
                    {
                        #(#seq_field_resolutions)*
                        #(#unwritten_defaults)*
                        let model = #struct_name {
                            #(#field_idents: #temp_idents,)*
                        };
                        Ok(model.with_relations())
                    }
                }

                const FIELDS: &'static [&'static str] = &[#(#field_names),*];
                deserializer.deserialize_struct(#struct_name_str, FIELDS, __Visitor)
            }
        }
    }
}
