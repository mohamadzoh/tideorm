use darling::{FromDeriveInput, FromField, ast::Data};
use proc_macro2::TokenStream as TokenStream2;
use quote::{ToTokens, format_ident, quote, quote_spanned};
use syn::ext::IdentExt;
use syn::spanned::Spanned;
use syn::{GenericArgument, Ident, PathArguments, PathSegment, Type};

use crate::case::{to_pascal_case, to_snake_case};

mod indexes;
mod validation;

pub(crate) use indexes::{IndexDef, parse_field_index_attributes, parse_index_attributes};
pub(crate) use validation::parse_validation_attributes;

/// Returns the text of `ident` with any `r#` raw-identifier prefix removed.
///
/// Raw identifiers such as `r#type` stringify as `"r#type"`, which is neither a
/// legal column name nor a legal input to case conversion or `Ident::new`, so
/// every derived name must be built from the unraw form.
pub(crate) fn unraw_ident(ident: &Ident) -> String {
    ident.unraw().to_string()
}

/// Builds the PascalCase enum variant identifier (`Column`, `PrimaryKey`) for
/// a model field.
///
/// Handles raw identifiers, so a `r#type` field yields the `Type` variant
/// instead of panicking on the invalid identifier `R#type`.
pub(crate) fn variant_ident(ident: &Ident) -> Ident {
    match to_pascal_case(&unraw_ident(ident)).as_str() {
        // The one keyword PascalCase can produce, from a field named `self_`.
        "Self" => format_ident!("Self_"),
        name => format_ident!("{}", name),
    }
}

/// The relation wrapper types a model field can be declared with.
///
/// The wrapper type is what decides the relation kind; the `has_one = ".."`
/// style attributes only have to agree with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RelationKind {
    HasOne,
    HasMany,
    BelongsTo,
    HasManyThrough,
    MorphOne,
    MorphMany,
    MorphTo,
    SelfRef,
    SelfRefMany,
}

impl RelationKind {
    const ALL: [Self; 9] = [
        Self::HasOne,
        Self::HasMany,
        Self::BelongsTo,
        Self::HasManyThrough,
        Self::MorphOne,
        Self::MorphMany,
        Self::MorphTo,
        Self::SelfRef,
        Self::SelfRefMany,
    ];

    /// The wrapper type's name.
    pub(crate) fn wrapper(self) -> &'static str {
        match self {
            Self::HasOne => "HasOne",
            Self::HasMany => "HasMany",
            Self::BelongsTo => "BelongsTo",
            Self::HasManyThrough => "HasManyThrough",
            Self::MorphOne => "MorphOne",
            Self::MorphMany => "MorphMany",
            Self::MorphTo => "MorphTo",
            Self::SelfRef => "SelfRef",
            Self::SelfRefMany => "SelfRefMany",
        }
    }

    /// The `#[tideorm(..)]` key that may name this kind explicitly.
    ///
    /// Only the key-based kinds have one; the polymorphic and self-referencing
    /// kinds are declared by their wrapper type alone.
    pub(crate) fn attribute(self) -> Option<&'static str> {
        match self {
            Self::HasOne => Some("has_one"),
            Self::HasMany => Some("has_many"),
            Self::BelongsTo => Some("belongs_to"),
            Self::HasManyThrough => Some("has_many_through"),
            _ => None,
        }
    }

    /// The keys the relation reads, its main one first. The derive refuses any
    /// other that asks for a join the relation does not make.
    pub(crate) fn keys(self) -> &'static [&'static str] {
        match self {
            Self::HasOne | Self::HasMany | Self::SelfRef | Self::SelfRefMany => {
                &["foreign_key", "local_key"]
            }
            Self::BelongsTo => &["foreign_key", "owner_key"],
            Self::HasManyThrough => &["foreign_key", "related_key", "local_key", "owner_key"],
            Self::MorphOne | Self::MorphMany => &["morph_name", "local_key"],
            Self::MorphTo => &["morph_name"],
        }
    }

    /// Whether the derive checks the relation's key columns at compile time
    /// (`entity_gen/relations.rs::build_relation_checks`); the polymorphic and
    /// self-referencing kinds are not checked.
    pub(crate) fn is_entity_relation(self) -> bool {
        self.attribute().is_some()
    }

    fn from_wrapper(ident: &Ident) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| ident == kind.wrapper())
    }
}

#[derive(Debug, Clone, FromField)]
#[darling(attributes(tideorm), forward_attrs(validate, serde))]
pub(crate) struct ModelField {
    pub(crate) ident: Option<Ident>,
    pub(crate) ty: Type,
    pub(crate) attrs: Vec<syn::Attribute>,
    #[darling(default)]
    pub(crate) primary_key: bool,
    #[darling(default)]
    pub(crate) auto_increment: bool,
    #[darling(default)]
    pub(crate) column: Option<String>,
    #[darling(default)]
    pub(crate) nullable: bool,
    #[darling(default)]
    pub(crate) default: Option<String>,
    #[darling(default)]
    pub(crate) skip: bool,
    #[darling(default)]
    pub(crate) has_one: Option<String>,
    #[darling(default)]
    pub(crate) has_many: Option<String>,
    #[darling(default)]
    pub(crate) belongs_to: Option<String>,
    #[darling(default)]
    pub(crate) has_many_through: Option<String>,
    #[darling(default)]
    pub(crate) foreign_key: Option<String>,
    #[darling(default)]
    pub(crate) owner_key: Option<String>,
    #[darling(default)]
    pub(crate) local_key: Option<String>,
    #[darling(default)]
    pub(crate) pivot: Option<String>,
    #[darling(default)]
    pub(crate) related_key: Option<String>,
    #[darling(default)]
    pub(crate) morph_name: Option<String>,
    /// `has_one`/`has_many`: order the related rows by this column, newest
    /// first, so a `has_one` reads the latest.
    #[darling(default)]
    pub(crate) latest: Option<String>,
    /// `has_one`/`has_many`: order the related rows by this column, oldest
    /// first.
    #[darling(default)]
    pub(crate) oldest: Option<String>,
    /// `has_one`/`has_many`: the path of a `fn(QueryBuilder<R>) ->
    /// QueryBuilder<R>` that narrows every read of the relation.
    #[darling(default)]
    pub(crate) filter: Option<String>,
}

impl ModelField {
    /// The field's identifier. Models are structs with named fields
    /// (`supports(struct_named)`), so every field has one.
    pub(crate) fn ident(&self) -> &Ident {
        self.ident
            .as_ref()
            .expect("model fields are named struct fields")
    }

    /// The field name as serde, `ModelMeta::field_names` and every name lookup
    /// spell it: without a raw identifier's `r#`.
    pub(crate) fn name(&self) -> String {
        unraw_ident(self.ident())
    }

    /// The database column: `#[tideorm(column = "..")]`, else the snake-cased
    /// field name.
    pub(crate) fn column_name(&self) -> String {
        self.column
            .clone()
            .unwrap_or_else(|| to_snake_case(&self.name()))
    }

    /// Whether `name` is this field's name or its column name.
    pub(crate) fn is_named(&self, name: &str) -> bool {
        self.name() == name || self.column_name() == name
    }

    /// The relation this field declares, taken from its wrapper type.
    pub(crate) fn relation_kind(&self) -> Option<RelationKind> {
        relation_wrapper(&self.ty).map(|(kind, _)| kind)
    }

    /// The relation kinds the field's `has_one = ".."` style attributes name.
    pub(crate) fn declared_relation_kinds(&self) -> impl Iterator<Item = RelationKind> + '_ {
        [
            (RelationKind::HasOne, &self.has_one),
            (RelationKind::HasMany, &self.has_many),
            (RelationKind::BelongsTo, &self.belongs_to),
            (RelationKind::HasManyThrough, &self.has_many_through),
        ]
        .into_iter()
        .filter(|(_, declared)| declared.is_some())
        .map(|(kind, _)| kind)
    }

    /// Whether the field holds its relation wrapper inside an `Option`, `Box`,
    /// `Rc` or `Arc`, which the generated code cannot assign or call through.
    pub(crate) fn wraps_relation(&self) -> bool {
        path_segment(&self.ty).is_some_and(|segment| {
            matches!(
                segment.ident.to_string().as_str(),
                "Option" | "Box" | "Rc" | "Arc"
            )
        }) && relation_wrapper(&self.ty).is_some()
    }

    /// The relation wrapper's type arguments: the related model, then the
    /// pivot model for `HasManyThrough`.
    pub(crate) fn related_types(&self) -> Vec<Type> {
        relation_wrapper(&self.ty)
            .map(|(_, segment)| type_arguments(segment).cloned().collect())
            .unwrap_or_default()
    }

    /// Whether the field is a `Uuid` (not an `Option` of one), in any qualified
    /// spelling.
    pub(crate) fn is_uuid(&self) -> bool {
        option_inner_type(&self.ty).is_none()
            && canonical_schema_type(&type_string(&self.ty)) == "Uuid"
    }

    /// Whether the field is a persisted column: neither skipped nor a relation.
    pub(crate) fn is_column(&self) -> bool {
        !self.skip && self.relation_kind().is_none()
    }

    /// The field's type with any `Option` removed: what validation rules and
    /// encryption apply to.
    pub(crate) fn validation_base_type(&self) -> &Type {
        option_inner_type(&self.ty).unwrap_or(&self.ty)
    }

    /// Whether the last segment of the field's type, `Option` removed, is one
    /// of `names`.
    fn base_type_is(&self, names: &[&str]) -> bool {
        terminal_ident(self.validation_base_type()).is_some_and(|name| names.contains(&&*name))
    }

    pub(crate) fn supports_string_validations(&self) -> bool {
        self.base_type_is(&["String", "str", "Text"])
    }

    /// Whether the field is a Rust integer, the only kind of key a database
    /// counter can fill.
    pub(crate) fn is_integer(&self) -> bool {
        self.base_type_is(&[
            "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize",
        ])
    }

    /// Integers, floats, decimals, and text, which the numeric rules read as
    /// a length.
    pub(crate) fn supports_numeric_validations(&self) -> bool {
        self.is_integer()
            || self.base_type_is(&["f32", "f64", "Decimal"])
            || self.supports_string_validations()
    }

    /// The type the field's column holds: an encrypted field's is text, the
    /// payload sealing the field's JSON, whatever the field's own type.
    pub(crate) fn stored_type(&self, encrypted: bool) -> TokenStream2 {
        if encrypted {
            quote!(::std::string::String)
        } else {
            self.ty.to_token_stream()
        }
    }

    /// The field's column definition: its [stored type](Self::stored_type)'s
    /// `ValueType::column_type()`, the one Rust-to-column mapping, nullable for
    /// an `Option` or a `nullable` field. A type with no `ValueType` fails to
    /// compile here, at the field.
    pub(crate) fn column_type_expr(&self, encrypted: bool) -> TokenStream2 {
        let ty = self.stored_type(encrypted);
        let def = quote_spanned! {self.ty.span()=>
            <#ty as ::tideorm::orm::sql_builder::ValueType>::column_type().def()
        };
        if is_optional_type(&self.ty) || self.nullable {
            quote!(#def.nullable())
        } else {
            def
        }
    }
}

/// The field `name` refers to, by field name or column name.
pub(crate) fn find_db_field<'a>(fields: &'a [ModelField], name: &str) -> Option<&'a ModelField> {
    fields.iter().find(|field| field.is_named(name))
}

/// [`find_db_field`] for a name an attribute gives, or an error message when
/// the name is one field's name and another field's column: found by
/// declaration order, it could silently pick the other field, and a field
/// listed as `encrypted` would then be stored in plaintext.
pub(crate) fn resolve_db_field<'a>(
    fields: &'a [ModelField],
    name: &str,
) -> Result<Option<&'a ModelField>, String> {
    let (named, column) = db_field_candidates(fields, name);
    if let (Some(named), Some(column)) = (named, column) {
        return Err(format!(
            "'{name}' is both the name of field `{}` and the column of field `{}`; refer to `{}` \
             by its column '{}' or to `{}` by its name '{}', or rename one of them",
            named.name(),
            column.name(),
            named.name(),
            named.column_name(),
            column.name(),
            column.name(),
        ));
    }
    Ok(named.or(column))
}

/// The field `found` holds, or the error an attribute `subject` naming `name`
/// reports: the name is one field's name and another's column, or no field's.
pub(crate) fn required_field<'a>(
    found: Result<Option<&'a ModelField>, String>,
    subject: &str,
    name: &str,
) -> Result<&'a ModelField, String> {
    found
        .map_err(|ambiguity| format!("{subject}: {ambiguity}"))?
        .ok_or_else(|| format!("{subject} references unknown field or column '{name}'"))
}

/// The field named `name`, and another field whose column is `name`.
pub(crate) fn db_field_candidates<'a>(
    fields: &'a [ModelField],
    name: &str,
) -> (Option<&'a ModelField>, Option<&'a ModelField>) {
    let named = fields.iter().find(|field| field.name() == name);
    let column = fields.iter().find(|field| {
        field.is_column()
            && field.column_name() == name
            && named.is_none_or(|named| named.ident() != field.ident())
    });
    (named, column)
}

/// The field a name TideORM derives itself refers to (`deleted_at`,
/// `{morph}_id`, `parent_id`): no attribute gave it, so nothing in it can be
/// ambiguous, and as the column the runtime queries by, a field with that
/// column wins over a field of that name.
pub(crate) fn find_derived_db_field<'a>(
    fields: &'a [ModelField],
    name: &str,
) -> Option<&'a ModelField> {
    fields
        .iter()
        .find(|field| field.is_column() && field.column_name() == name)
        .or_else(|| fields.iter().find(|field| field.name() == name))
}

/// Strip module paths recursively, including paths inside generic arguments.
fn canonical_schema_type(ty: &str) -> String {
    if let Some(open) = ty.find('<')
        && ty.ends_with('>')
    {
        let head = ty[..open].rsplit("::").next().unwrap_or(&ty[..open]);
        let inner = &ty[open + 1..ty.len() - 1];
        let mut depth = 0usize;
        let mut start = 0;
        let mut args = Vec::new();
        for (index, ch) in inner.char_indices() {
            match ch {
                '<' => depth += 1,
                '>' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => {
                    args.push(canonical_schema_type(&inner[start..index]));
                    start = index + 1;
                }
                _ => {}
            }
        }
        args.push(canonical_schema_type(&inner[start..]));
        format!("{head}<{}>", args.join(","))
    } else {
        ty.rsplit("::").next().unwrap_or(ty).to_string()
    }
}

/// `ty` as compact source text, without the spaces `quote!` puts between
/// tokens: `Option<chrono::DateTime<chrono::Utc>>`.
pub(crate) fn type_string(ty: &Type) -> String {
    quote!(#ty)
        .to_string()
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect()
}

/// The last path segment `ty` names, seen through references, parentheses and
/// the invisible groups macro substitution wraps types in.
pub(crate) fn path_segment(ty: &Type) -> Option<&PathSegment> {
    match ty {
        Type::Group(group) => path_segment(&group.elem),
        Type::Paren(paren) => path_segment(&paren.elem),
        Type::Reference(reference) => path_segment(&reference.elem),
        Type::Path(type_path) => type_path.path.segments.last(),
        _ => None,
    }
}

/// The type arguments of one path segment: `T` in `Option<T>`.
fn type_arguments(segment: &PathSegment) -> impl Iterator<Item = &Type> {
    let arguments = match &segment.arguments {
        PathArguments::AngleBracketed(arguments) => Some(&arguments.args),
        _ => None,
    };

    arguments
        .into_iter()
        .flatten()
        .filter_map(|argument| match argument {
            GenericArgument::Type(ty) => Some(ty),
            _ => None,
        })
}

/// The name of the last path segment of `ty`.
pub(crate) fn terminal_ident(ty: &Type) -> Option<String> {
    path_segment(ty).map(|segment| segment.ident.to_string())
}

/// Returns the `T` of an `Option<T>` type, for any spelling of `Option`
/// (`std::option::Option<T>`, a macro-substituted type, ...).
///
/// This is the only supported nullability test: a textual `contains("Option")`
/// check misfires on names such as `OptionalMode` or `Vec<Option<String>>`.
pub(crate) fn option_inner_type(ty: &Type) -> Option<&Type> {
    let segment = path_segment(ty)?;
    if segment.ident != "Option" {
        return None;
    }

    type_arguments(segment).next()
}

/// Whether `ty` is an `Option<..>` and therefore maps to a nullable column.
pub(crate) fn is_optional_type(ty: &Type) -> bool {
    option_inner_type(ty).is_some()
}

/// Whether `ty` spells `chrono::NaiveDateTime` in any qualified form.
pub(crate) fn is_naive_datetime_type(ty: &Type) -> bool {
    path_segment(ty).is_some_and(|segment| segment.ident == "NaiveDateTime")
}

/// Whether `ty` spells `chrono::DateTime<chrono::Utc>` in any qualified form.
pub(crate) fn is_utc_datetime_type(ty: &Type) -> bool {
    path_segment(ty).is_some_and(|segment| {
        segment.ident == "DateTime"
            && type_arguments(segment)
                .any(|argument| terminal_ident(argument).as_deref() == Some("Utc"))
    })
}

/// The relation wrapper `ty` names, seen through `Option`, `Box`, `Rc` and
/// `Arc`, together with the wrapper's own path segment.
fn relation_wrapper(ty: &Type) -> Option<(RelationKind, &PathSegment)> {
    let segment = path_segment(ty)?;
    if matches!(
        segment.ident.to_string().as_str(),
        "Option" | "Box" | "Rc" | "Arc"
    ) {
        return type_arguments(segment).find_map(relation_wrapper);
    }

    RelationKind::from_wrapper(&segment.ident).map(|kind| (kind, segment))
}

#[derive(Debug, FromDeriveInput)]
#[darling(attributes(tideorm), supports(struct_named), forward_attrs(serde))]
pub(crate) struct ModelInput {
    pub(crate) ident: Ident,
    pub(crate) vis: syn::Visibility,
    /// Read only to refuse them: a model maps one table to one struct.
    pub(crate) generics: syn::Generics,
    /// The struct's `#[serde(..)]` attributes.
    pub(crate) attrs: Vec<syn::Attribute>,
    pub(crate) data: Data<(), ModelField>,
    #[darling(default)]
    pub(crate) table: Option<String>,
    #[darling(default)]
    pub(crate) schema: Option<String>,
    #[darling(default)]
    pub(crate) soft_delete: bool,
    #[darling(default)]
    pub(crate) read_only: bool,
    #[darling(default)]
    pub(crate) append_only: bool,
    #[darling(default)]
    pub(crate) transaction_only: bool,
    #[darling(default)]
    pub(crate) deleted_at_column: Option<String>,
    #[darling(default)]
    pub(crate) timestamps: bool,
    #[darling(default)]
    pub(crate) hidden: Option<String>,
    #[darling(default)]
    pub(crate) translatable: Option<String>,
    #[darling(default)]
    pub(crate) languages: Option<String>,
    #[darling(default)]
    pub(crate) fallback_language: Option<String>,
    #[darling(default)]
    pub(crate) has_one_files: Option<String>,
    #[darling(default)]
    pub(crate) has_many_files: Option<String>,
    #[darling(default)]
    pub(crate) searchable: Option<String>,
    #[darling(default)]
    pub(crate) encrypted: Option<String>,
    #[darling(default)]
    pub(crate) skip_debug: bool,
    #[darling(default)]
    pub(crate) skip_clone: bool,
    #[darling(default)]
    pub(crate) skip_default: bool,
    #[darling(default)]
    pub(crate) skip_serialize: bool,
    #[darling(default)]
    pub(crate) skip_deserialize: bool,
    #[darling(default)]
    pub(crate) skip_derives: bool,
    #[darling(default)]
    pub(crate) tokenize: bool,
}
