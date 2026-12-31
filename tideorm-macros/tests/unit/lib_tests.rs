use super::*;
use darling::FromDeriveInput;
use proc_macro2::{Delimiter, Group};
use quote::quote;
use syn::{DeriveInput, Type, parse_quote};

use crate::case::{to_pascal_case, to_snake_case};
use crate::context::BuildContext;
use crate::meta_support::{detect_existing_derives, pluralize};
use crate::parse::{
    ModelField, ModelInput, RelationKind, is_optional_type, option_inner_type,
    parse_index_attributes,
};
use crate::serde_gen::generate_trait_impls;

fn normalize_tokens(tokens: &str) -> String {
    tokens.chars().filter(|ch| !ch.is_whitespace()).collect()
}

fn field_with_type(ty: Type) -> ModelField {
    ModelField {
        ident: Some(parse_quote!(field)),
        ty,
        attrs: vec![],
        primary_key: false,
        auto_increment: false,
        column: None,
        nullable: false,
        default: None,
        skip: false,
        has_one: None,
        has_many: None,
        belongs_to: None,
        has_many_through: None,
        foreign_key: None,
        owner_key: None,
        local_key: None,
        pivot: None,
        related_key: None,
        morph_name: None,
        latest: None,
        oldest: None,
        filter: None,
    }
}

fn build_context_for(input: &DeriveInput) -> syn::Result<BuildContext> {
    let mut indexes = parse_index_attributes(&input.attrs);
    indexes.extend(parse_field_index_attributes(&input.data));
    let existing_derives = detect_existing_derives(&input.attrs);
    let model_input = ModelInput::from_derive_input(input).expect("model input should parse");
    BuildContext::new(&model_input, indexes, &existing_derives)
}

/// The error the derive reports for `input`: from building the context, or
/// one it defers so the rest of the model still expands.
fn build_error_for(input: &DeriveInput) -> String {
    match build_context_for(input) {
        Ok(ctx) => ctx
            .attribute_errors
            .first()
            .map(ToString::to_string)
            .expect("the model should be rejected"),
        Err(error) => error.to_string(),
    }
}

/// Expand a model definition through the real derive and return its tokens with all
/// whitespace removed, which is how the assertions below match generated fragments.
fn expand_model_tokens(input: &DeriveInput) -> String {
    let existing_derives = detect_existing_derives(&input.attrs);
    let indexes = parse_index_attributes(&input.attrs);
    let model_input = ModelInput::from_derive_input(input).expect("model input should parse");

    normalize_tokens(&generate_model_impl(&model_input, indexes, &existing_derives).to_string())
}

/// The `ActiveModel { .. }` setters of one generated fn, sliced out of a normalized
/// expansion.
///
/// The insert and update paths emit setters that read identically, so a `contains`
/// over the whole expansion cannot tell which path it matched — which is exactly how
/// an `updated_at` that was right on INSERT and wrong on UPDATE slipped through.
fn active_model_setters<'a>(expanded: &'a str, fn_marker: &str) -> &'a str {
    let start = expanded
        .find(fn_marker)
        .unwrap_or_else(|| panic!("expansion should contain `{fn_marker}`"));
    let body = &expanded[start..];
    let literal = body
        .find("__tideorm_internal_")
        .and_then(|path| Some(path + body[path..].find("ActiveModel{")?))
        .unwrap_or_else(|| panic!("`{fn_marker}` should build an ActiveModel"));
    let setters = &body[literal + "ActiveModel{".len()..];
    // A setter may hold braces of its own (`if .. {..} else {..}`).
    let mut depth = 0usize;
    let end = setters
        .char_indices()
        .find(|&(_, c)| match c {
            '{' => {
                depth += 1;
                false
            }
            '}' if depth == 0 => true,
            '}' => {
                depth -= 1;
                false
            }
            _ => false,
        })
        .expect("the ActiveModel literal should close")
        .0;
    &setters[..end]
}

/// The INSERT path, `InternalModel::try_into_active_model`.
fn insert_setters(expanded: &str) -> &str {
    active_model_setters(expanded, "fntry_into_active_model(self)")
}

/// The UPDATE path, `__into_update_active_model`.
fn update_setters(expanded: &str) -> &str {
    active_model_setters(expanded, "fn__into_update_active_model(self)")
}

fn rendered_rules(ctx: &BuildContext, field: &str) -> String {
    let rules = ctx
        .validation_rules
        .iter()
        .find(|(ident, _)| ident == field)
        .map(|(_, rules)| rules)
        .expect("field should carry validation rules");

    let rendered: Vec<String> = rules.iter().map(ToString::to_string).collect();
    normalize_tokens(&rendered.join(" "))
}

#[test]
fn detect_existing_derives_matches_last_path_segments_only() {
    let item: syn::DeriveInput = parse_quote! {
        #[derive(core::fmt::Debug, std::clone::Clone, ::serde::Deserialize, serde::Serialize)]
        struct Example;
    };
    let existing = detect_existing_derives(&item.attrs);
    assert!(existing.has_debug);
    assert!(existing.has_clone);
    assert!(!existing.has_default);
    assert!(existing.has_serialize);
    assert!(existing.has_deserialize);

    let item: syn::DeriveInput = parse_quote! {
        #[derive(MyDebugHelper, Cloneable, Defaultish, SerializeWith, DeserializeSeed)]
        struct Example;
    };
    let existing = detect_existing_derives(&item.attrs);
    assert!(!existing.has_debug);
    assert!(!existing.has_clone);
    assert!(!existing.has_default);
    assert!(!existing.has_serialize);
    assert!(!existing.has_deserialize);
}

#[test]
fn pluralize_handles_irregular_nouns_and_suffixes() {
    assert_eq!(pluralize("person"), "people");
    assert_eq!(pluralize("child"), "children");
    assert_eq!(pluralize("mouse"), "mice");
    assert_eq!(pluralize("leaf"), "leaves");
    assert_eq!(pluralize("knife"), "knives");
    assert_eq!(pluralize("profile"), "profiles");
    assert_eq!(pluralize("roof"), "roofs");
    assert_eq!(pluralize("belief"), "beliefs");
    assert_eq!(pluralize("chef"), "chefs");
    assert_eq!(pluralize("cliff"), "cliffs");
    assert_eq!(pluralize("proof"), "proofs");
    assert_eq!(pluralize("staff"), "staffs");
    assert_eq!(pluralize("quiz"), "quizzes");
    assert_eq!(pluralize("fez"), "fezzes");
    assert_eq!(pluralize("bus"), "buses");
    assert_eq!(pluralize("status"), "statuses");
    assert_eq!(pluralize("topaz"), "topazes");
    assert_eq!(pluralize("index"), "indexes");
    assert_eq!(pluralize("category"), "categories");
    assert_eq!(pluralize("key"), "keys");
}

#[test]
fn case_conversion_keeps_the_names_existing_models_map_to() {
    // Derived table and column names come from these; changing a row renames a
    // table or column in every database an existing model already maps to.
    let cases = [
        ("UserProfile", "user_profile", "UserProfile"),
        ("HTTPRequest", "http_request", "HttpRequest"),
        ("MyXMLParser", "my_xml_parser", "MyXmlParser"),
        ("CustomerID", "customer_id", "CustomerId"),
        ("camelCase", "camel_case", "CamelCase"),
        ("created_at", "created_at", "CreatedAt"),
        ("sha256", "sha_256", "Sha256"),
        ("address_line1", "address_line_1", "AddressLine1"),
        ("S3Object", "s_3_object", "S3Object"),
        ("OAuth2Token", "o_auth_2_token", "OAuth2Token"),
        ("a1b2", "a_1_b_2", "A1B2"),
        ("_private", "_private", "Private"),
        ("field__double", "field__double", "FieldDouble"),
        ("Größe", "größe", "Größe"),
        // `ọ̀` is `ọ` plus a combining grave accent: one grapheme, one letter.
        ("Ọ̀rọ̀Ìwé", "ọ̀rọ̀_ìwé", "Ọ̀rọ̀Ìwé"),
    ];
    for (ident, snake, pascal) in cases {
        assert_eq!(to_snake_case(ident), snake, "snake_case of {ident}");
        assert_eq!(to_pascal_case(ident), pascal, "PascalCase of {ident}");
    }
}

#[test]
fn option_detection_is_structural_not_a_substring_test() {
    assert!(is_optional_type(&parse_quote!(Option<String>)));
    assert!(is_optional_type(&parse_quote!(std::option::Option<i64>)));
    assert!(option_inner_type(&parse_quote!(Option<i64>)).is_some());

    assert!(!is_optional_type(&parse_quote!(OptionalMode)));
    assert!(!is_optional_type(&parse_quote!(MyOptions)));
    assert!(!is_optional_type(&parse_quote!(Vec<Option<String>>)));
    assert!(option_inner_type(&parse_quote!(String)).is_none());

    // Macro-substituted types arrive wrapped in an invisible group.
    let grouped = Group::new(Delimiter::None, quote!(Option<String>));
    let ty: Type = syn::parse2(quote!(#grouped)).expect("grouped type should parse");
    assert!(matches!(ty, Type::Group(_)));
    assert!(is_optional_type(&ty));
}

#[test]
fn relation_kind_comes_from_the_wrapper_type() {
    for (ty, kind) in [
        (parse_quote!(HasOne<User>), RelationKind::HasOne),
        (
            parse_quote!(::tideorm::relations::HasMany<Post>),
            RelationKind::HasMany,
        ),
        (parse_quote!(BelongsTo<Account>), RelationKind::BelongsTo),
        (
            parse_quote!(HasManyThrough<Role, UserRole>),
            RelationKind::HasManyThrough,
        ),
        (parse_quote!(MorphTo<Commentable>), RelationKind::MorphTo),
        (parse_quote!(MorphOne<Image>), RelationKind::MorphOne),
        (parse_quote!(MorphMany<Tag>), RelationKind::MorphMany),
        (parse_quote!(SelfRef<Employee>), RelationKind::SelfRef),
        (
            parse_quote!(SelfRefMany<Employee>),
            RelationKind::SelfRefMany,
        ),
        (parse_quote!(Option<HasOne<User>>), RelationKind::HasOne),
        (
            parse_quote!(Box<::tideorm::MorphMany<Tag>>),
            RelationKind::MorphMany,
        ),
    ] {
        assert_eq!(field_with_type(ty).relation_kind(), Some(kind));
    }

    for ty in [
        parse_quote!(HasOneCount),
        parse_quote!(MyBelongsToMetadata),
        parse_quote!(Vec<HasManyLabel>),
        parse_quote!(String),
    ] {
        assert_eq!(field_with_type(ty).relation_kind(), None);
    }

    let through = field_with_type(parse_quote!(HasManyThrough<Role, UserRole>));
    let expected: Vec<Type> = vec![parse_quote!(Role), parse_quote!(UserRole)];
    assert_eq!(through.related_types(), expected);
}

/// A wrapper field used to need the matching `has_one = ".."` attribute to be wired
/// at all: without it the field silently got an inert `Default` and its
/// `foreign_key` was ignored.
#[test]
fn a_relation_without_a_kind_attribute_is_wired_from_its_wrapper_type() {
    let expanded = expand_model_tokens(&parse_quote! {
        struct Parent {
            #[tideorm(primary_key)]
            id: i64,
            #[tideorm(foreign_key = "parent_id")]
            child: HasOne<Child>,
        }
    });

    assert!(expanded.contains("::tideorm::relations::HasOne::new(\"parent_id\",\"id\")"));
    assert!(!expanded.contains("self.child=Default::default()"));
    assert!(expanded.contains("const_:()=assert!(<Child>::__has_column_name(\"parent_id\")"));
    assert!(!expanded.contains("hasnoeagerpathforHasOnerelations"));
}

/// `latest`/`oldest` and `filter` shape a `has_one`/`has_many` relation's
/// wrapper and its eager load alike, and are refused anywhere else.
#[test]
fn a_shaped_relation_passes_its_order_and_filter_to_every_read() {
    let expanded = expand_model_tokens(&parse_quote! {
        struct User {
            #[tideorm(primary_key)]
            id: i64,
            #[tideorm(has_many = "Post", foreign_key = "user_id", latest = "published_at", filter = "Post::published")]
            posts: HasMany<Post>,
        }
    });
    let shape = "::tideorm::relations::RelationShape::<Post>::new(Some((\"published_at\",::tideorm::query::Order::Desc)),Some(Post::publishedasfn(::tideorm::query::QueryBuilder<Post>)->::tideorm::query::QueryBuilder<Post>))";
    assert!(
        expanded.contains(&format!(".__shaped({shape})")),
        "the wrapper is shaped"
    );
    assert_eq!(
        expanded.matches(shape).count(),
        2,
        "the eager load is shaped too"
    );

    for (attributes, message) in [
        (
            quote!(
                belongs_to = "User",
                foreign_key = "user_id",
                latest = "created_at"
            ),
            "shape a `has_one` or `has_many` relation only",
        ),
        (
            quote!(
                has_one = "Post",
                foreign_key = "user_id",
                latest = "a",
                oldest = "b"
            ),
            "by `latest` or by `oldest`, not both",
        ),
        (
            quote!(
                has_one = "Post",
                foreign_key = "user_id",
                filter = "not a path"
            ),
            "`filter` takes the path of a function",
        ),
    ] {
        let wrapper = if message.contains("only") {
            quote!(BelongsTo<User>)
        } else {
            quote!(HasOne<Post>)
        };
        let error = build_error_for(&parse_quote! {
            struct Owner {
                #[tideorm(primary_key)]
                id: i64,
                user_id: i64,
                #[tideorm(#attributes)]
                related: #wrapper,
            }
        });
        assert!(error.contains(message), "missing `{message}` in {error}");
    }
    // A plain column cannot take them either.
    let error = build_error_for(&parse_quote! {
        struct Owner {
            #[tideorm(primary_key)]
            id: i64,
            #[tideorm(latest = "id")]
            user_id: i64,
        }
    });
    assert!(
        error.contains("shape a `has_one` or `has_many` relation only"),
        "{error}"
    );
}

/// A column's definition is its type's `ValueType::column_type()`, whatever
/// the spelling: the compiler resolves aliases, paths and newtypes. An
/// encrypted field's column holds its payload's text.
#[test]
fn column_definitions_come_from_the_value_type() {
    let encrypted_tokens = |ty: Type, encrypted: bool| {
        normalize_tokens(&field_with_type(ty).column_type_expr(encrypted).to_string())
    };
    let tokens = |ty: Type, nullable: bool| {
        let mut field = field_with_type(ty);
        field.nullable = nullable;
        normalize_tokens(&field.column_type_expr(false).to_string())
    };

    assert_eq!(
        tokens(parse_quote!(chrono::DateTime<chrono::FixedOffset>), false),
        "<chrono::DateTime<chrono::FixedOffset>as::tideorm::orm::sql_builder::ValueType>::column_type().def()"
    );
    assert_eq!(
        tokens(parse_quote!(Option<u32>), false),
        "<Option<u32>as::tideorm::orm::sql_builder::ValueType>::column_type().def().nullable()"
    );
    assert_eq!(
        tokens(parse_quote!(Status), true),
        "<Statusas::tideorm::orm::sql_builder::ValueType>::column_type().def().nullable()"
    );
    assert_eq!(
        encrypted_tokens(parse_quote!(u32), true),
        "<::std::string::Stringas::tideorm::orm::sql_builder::ValueType>::column_type().def()"
    );
    assert_eq!(
        encrypted_tokens(parse_quote!(Option<Address>), true),
        "<::std::string::Stringas::tideorm::orm::sql_builder::ValueType>::column_type().def().nullable()"
    );
}

#[test]
fn soft_delete_accepts_qualified_timestamp_spellings() {
    for ty in [
        quote!(Option<DateTime<Utc>>),
        quote!(std::option::Option<chrono::DateTime<chrono::Utc>>),
        quote!(Option<::chrono::DateTime<::chrono::Utc>>),
        quote!(::core::option::Option<tideorm::chrono::DateTime<tideorm::chrono::Utc>>),
    ] {
        let ty: Type = syn::parse2(ty).expect("type should parse");
        let ctx = build_context_for(&parse_quote! {
            #[tideorm(soft_delete)]
            struct Post {
                #[tideorm(primary_key, auto_increment)]
                id: i64,
                deleted_at: #ty,
            }
        })
        .unwrap_or_else(|error| panic!("`{}` should be accepted: {error}", quote!(#ty)));

        let (ident, column) = ctx.soft_delete.expect("soft delete should be resolved");
        assert_eq!(ident, "deleted_at");
        assert_eq!(column, "deleted_at");
    }

    let error = build_error_for(&parse_quote! {
        #[tideorm(soft_delete)]
        struct Post {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            deleted_at: Vec<DateTime<Utc>>,
        }
    });
    assert!(
        error.contains("soft_delete field must have type Option<chrono::DateTime<chrono::Utc>>")
    );
}

#[test]
fn deleted_at_column_is_reported_by_model_meta_only() {
    let expanded = expand_model_tokens(&parse_quote! {
        #[tideorm(soft_delete, deleted_at_column = "archived_on")]
        struct Post {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            archived_on: Option<chrono::DateTime<chrono::Utc>>,
        }
    });

    assert_eq!(expanded.matches("fndeleted_at_column()").count(), 1);
    assert!(expanded.contains("fndeleted_at_column()->&'staticstr{\"archived_on\"}"));
    assert!(expanded.contains("fnsoft_delete_enabled()->bool{true}"));
    assert!(expanded.contains("impl::tideorm::SoftDeleteforPost"));
}

#[test]
fn deleted_at_column_without_soft_delete_is_rejected() {
    let error = build_error_for(&parse_quote! {
        #[tideorm(deleted_at_column = "archived_at")]
        struct Post {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            archived_at: Option<chrono::DateTime<chrono::Utc>>,
        }
    });
    assert!(error.contains("has no effect without #[tideorm(soft_delete)]"));
}

#[test]
fn append_only_cannot_be_soft_deleted() {
    let error = build_error_for(&parse_quote! {
        #[tideorm(append_only, soft_delete)]
        struct Entry {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            deleted_at: Option<chrono::DateTime<chrono::Utc>>,
        }
    });
    assert!(error.contains("cannot be combined with #[tideorm(soft_delete)]"));
}

#[test]
fn read_only_refuses_the_narrower_write_options() {
    let inputs: [DeriveInput; 2] = [
        parse_quote! {
            #[tideorm(read_only, append_only)]
            struct Entry {
                #[tideorm(primary_key)]
                id: i64,
            }
        },
        parse_quote! {
            #[tideorm(read_only, transaction_only)]
            struct Entry {
                #[tideorm(primary_key)]
                id: i64,
            }
        },
    ];
    for input in &inputs {
        let error = build_error_for(input);
        assert!(error.contains("already refuses every write"), "{error}");
    }
}

#[test]
fn model_attribute_accepts_inline_table_options() {
    let input: DeriveInput = parse_quote! {
        pub struct User {
            pub id: i64,
        }
    };

    let expanded = expand_model(&quote!(table = "users", soft_delete), &input)
        .expect("inline model attribute should expand successfully")
        .to_string();
    let normalized = normalize_tokens(&expanded);

    assert!(normalized.contains("#[derive(::tideorm::Model)]"));
    assert!(normalized.contains("#[tideorm(table=\"users\",soft_delete)]"));
}

#[test]
fn model_attribute_preserves_stacked_tideorm_attribute() {
    let input: DeriveInput = parse_quote! {
        #[tideorm(table = "users")]
        pub struct User {
            pub id: i64,
        }
    };

    let expanded = expand_model(&TokenStream2::new(), &input)
        .expect("stacked tideorm syntax should still expand successfully")
        .to_string();
    let normalized = normalize_tokens(&expanded);

    assert!(normalized.contains("#[tideorm(table=\"users\")]"));
}

#[test]
fn model_attribute_preserves_user_derives() {
    let input: DeriveInput = parse_quote! {
        #[derive(PartialEq, Eq, Hash)]
        pub struct User {
            pub id: i64,
        }
    };

    let expanded = expand_model(&quote!(table = "users"), &input)
        .expect("user derives should be preserved")
        .to_string();
    let normalized = normalize_tokens(&expanded);

    assert!(normalized.contains("#[derive(::tideorm::Model)]"));
    assert!(normalized.contains("#[derive(PartialEq,Eq,Hash)]"));
}

#[test]
fn model_attribute_rejects_mixed_inline_and_stacked_options() {
    let input: DeriveInput = parse_quote! {
        #[tideorm(table = "users")]
        pub struct User {
            pub id: i64,
        }
    };

    let error = expand_model(&quote!(table = "users"), &input)
        .expect_err("mixed syntax should be rejected")
        .to_string();

    assert!(error.contains("use either #[tideorm::model(...)] or a separate #[tideorm(...)]"));
}

#[test]
fn model_attribute_keeps_generic_where_clause() {
    let input: DeriveInput = parse_quote! {
        pub struct Wrapper<T>
        where
            T: Clone,
        {
            pub id: i64,
            pub payload: T,
        }
    };

    let expanded = expand_model(&quote!(table = "wrappers"), &input)
        .expect("generic model should expand")
        .to_string();

    assert!(normalize_tokens(&expanded).contains("structWrapper<T>whereT:Clone"));
}

#[test]
fn model_attribute_keeps_tuple_and_unit_struct_shapes() {
    let tuple: DeriveInput = parse_quote! {
        pub struct Wrapper<T>(pub T) where T: Clone;
    };
    let expanded = expand_model(&TokenStream2::new(), &tuple)
        .expect("tuple struct should expand")
        .to_string();
    assert!(normalize_tokens(&expanded).contains("structWrapper<T>(pubT)whereT:Clone;"));

    let unit: DeriveInput = parse_quote! {
        pub struct Marker;
    };
    let expanded = expand_model(&TokenStream2::new(), &unit)
        .expect("unit struct should expand")
        .to_string();
    assert!(normalize_tokens(&expanded).contains("structMarker;"));
}

#[test]
fn field_level_timestamp_attribute_is_rejected() {
    let input: DeriveInput = parse_quote! {
        struct User {
            #[tideorm(timestamp)]
            created_at: chrono::NaiveDateTime,
        }
    };

    let error = ModelInput::from_derive_input(&input)
        .expect_err("field-level timestamp attribute should be rejected")
        .to_string();

    assert!(error.contains("timestamp"));
}

#[test]
fn encrypted_fields_accept_field_and_column_names_and_canonicalize_metadata() {
    let ctx = build_context_for(&parse_quote! {
        #[tideorm(encrypted = "customer_phone_number, backup_phone")]
        struct Customer {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            #[tideorm(column = "customer_phone_number")]
            phone_number: String,
            backup_phone: Option<String>,
        }
    })
    .expect("build context should be constructed");

    assert_eq!(ctx.encrypted_fields, vec!["phone_number", "backup_phone"]);
}

/// `ModelMeta::encrypted_fields` is one `(field, column)` list.
#[test]
fn encrypted_field_metadata_pairs_each_field_with_its_column() {
    let expanded = expand_model_tokens(&parse_quote! {
        #[tideorm(encrypted = "customer_phone_number, backup_phone")]
        struct Customer {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            #[tideorm(column = "customer_phone_number")]
            phone_number: String,
            backup_phone: Option<String>,
        }
    });

    assert!(expanded.contains(
        "&[(\"phone_number\",\"customer_phone_number\"),(\"backup_phone\",\"backup_phone\")]"
    ));
}

#[test]
fn encrypted_fields_accept_fully_qualified_optional_string_types() {
    build_context_for(&parse_quote! {
        #[tideorm(encrypted = "phone_number, backup_phone")]
        struct Customer {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            phone_number: ::std::string::String,
            backup_phone: std::option::Option<std::string::String>,
        }
    })
    .expect("fully qualified encrypted string fields should be accepted");
}

/// Any serde type can be encrypted: its column holds the payload's text.
#[test]
fn encrypted_fields_take_any_type_and_store_text() {
    let expanded = expand_model_tokens(&parse_quote! {
        #[tideorm(encrypted = "age, address")]
        struct Customer {
            #[tideorm(primary_key)]
            id: i64,
            age: i64,
            address: Address,
        }
    });

    for column in ["age", "address"] {
        assert!(
            expanded.contains(&format!(
                "::tideorm::sync::ColumnDef::new(\"{column}\",<::std::string::Stringas::tideorm::orm::sql_builder::ValueType>::column_type())"
            )),
            "{column}"
        );
    }
    // The column is text, so no integer bound applies to it.
    assert!(!expanded.contains("\"age\"=>Some(("));
}

/// An encrypted column crosses the boundary only through the cipher hooks: a
/// write encrypts the field, and the row decrypts as it decodes, so no load
/// step decrypts.
#[test]
fn encrypted_columns_only_cross_the_boundary_through_the_cipher_hooks() {
    let expanded = expand_model_tokens(&parse_quote! {
        #[tideorm(encrypted = "phone")]
        struct Customer {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            phone: String,
        }
    });

    assert!(insert_setters(&expanded).contains(
        "phone:ActiveValue::Set(::tideorm::model::__encrypt_model_field::<Self,_>(&self.phone,\"phone\",\"phone\",)?)"
    ));
    assert!(
        expanded.contains("letphone=::tideorm::orm::__read_model_field::<::std::string::String>(")
    );
    assert!(
        expanded.contains(
            "phone:::tideorm::model::__decrypt_model_field::<Self,String>(phone,\"phone\","
        )
    );
    assert!(expanded.contains("::tideorm::model::__encrypted_field_value(&self.phone)"));
    assert!(expanded.contains("self.phone=::tideorm::model::__encrypted_field_from_value(&v)?"));
    assert!(expanded.contains(
        "fnfinish_load(self,connection:&::tideorm::database::ConnectionRef)->Self{letmutmodel=self.with_relations();"
    ));

    let plain = expand_model_tokens(&parse_quote! {
        struct Tag {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            name: String,
        }
    });
    assert!(!plain.contains("__decrypt_model_field"));
    assert!(!plain.contains("__encrypt_model_field"));
}

/// `..Default::default()` holds what the column's plain `DEFAULT` would store;
/// one only the database can evaluate leaves the type's own default.
#[test]
fn default_impl_uses_the_plain_column_defaults() {
    let ctx = build_context_for(&parse_quote! {
        struct Offer {
            #[tideorm(primary_key, default = "7")]
            id: i64,
            #[tideorm(default = "TRUE")]
            active: bool,
            #[tideorm(default = "-3")]
            places: i32,
            #[tideorm(default = "1.5")]
            rate: Option<f64>,
            #[tideorm(default = "'it''s new'")]
            status: String,
            #[tideorm(default = "'a' || 'b'")]
            joined: String,
            #[tideorm(default = "300")]
            small: u8,
            #[tideorm(default = "CURRENT_TIMESTAMP")]
            placed_at: chrono::NaiveDateTime,
            #[tideorm(default = "'open'")]
            stage: Stage,
        }
    })
    .expect("build context should be constructed");
    let generated = normalize_tokens(&generate_trait_impls(&ctx).to_string());

    for field in [
        "id:Default::default()",
        "active:true",
        "places:-3i32",
        "rate:::std::option::Option::Some(1.5f64)",
        "status:::std::string::String::from(\"it'snew\")",
        "joined:Default::default()",
        "small:Default::default()",
        "placed_at:Default::default()",
        "stage:Default::default()",
    ] {
        assert!(generated.contains(field), "{field} in {generated}");
    }
}

#[test]
fn deserialize_impl_requires_missing_non_optional_fields() {
    let ctx = build_context_for(&parse_quote! {
        struct User {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            name: String,
            nickname: Option<String>,
        }
    })
    .expect("build context should be constructed");
    let normalized = normalize_tokens(&generate_trait_impls(&ctx).to_string());

    assert!(normalized.contains("id:__field_id.unwrap_or_default()"));
    assert!(normalized.contains("nickname:__field_nickname.unwrap_or_default()"));
    assert!(normalized.contains(
        "name:__field_name.ok_or_else(||::tideorm::serde::de::Error::missing_field(\"name\"))?"
    ));
    assert!(normalized.contains("let__field_id=seq.next_element()?.unwrap_or_default();"));
    assert!(normalized.contains("let__field_nickname=seq.next_element()?.unwrap_or_default();"));
    assert!(normalized.contains("let__field_name=seq.next_element()?.ok_or_else(||::tideorm::serde::de::Error::invalid_length(1usize,&self))?;"));
}

/// A request body never has to carry what TideORM fills in itself: the managed
/// timestamps and fields that are not columns.
#[test]
fn deserialize_impl_defaults_managed_timestamps_and_skipped_fields() {
    let ctx = build_context_for(&parse_quote! {
        struct Account {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            email: String,
            created_at: chrono::DateTime<chrono::Utc>,
            updated_at: chrono::NaiveDateTime,
            #[tideorm(skip)]
            badges: Vec<String>,
            archived_at: chrono::DateTime<chrono::Utc>,
        }
    })
    .expect("build context should be constructed");
    let normalized = normalize_tokens(&generate_trait_impls(&ctx).to_string());

    for field in ["created_at", "updated_at", "badges"] {
        assert!(
            normalized.contains(&format!("{field}:__field_{field}.unwrap_or_default()")),
            "{field}"
        );
    }
    // A timestamp TideORM does not manage is the caller's to send.
    assert!(normalized.contains("archived_at:__field_archived_at.ok_or_else"));
}

/// Auto-population is decided per column, and `has_timestamps()` reports the same
/// answer.
///
/// Gating on the `created_at`/`updated_at` *pair* left a lone `created_at` written
/// through verbatim, so a default-constructed model persisted `1970-01-01T00:00:00Z`
/// while `has_timestamps()` still claimed the model was managed.
#[test]
fn timestamp_population_and_has_timestamps_agree() {
    let now = "ActiveValue::Set(__tideorm_now)";

    // A lone `created_at` is still populated, and reported.
    let lone = expand_model_tokens(&parse_quote! {
        struct Signup {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            created_at: chrono::DateTime<chrono::Utc>,
        }
    });
    assert!(insert_setters(&lone).contains(&format!("created_at:{now}")));
    assert!(lone.contains("fnhas_timestamps()->bool{true}"));

    // Aliased columns count the same way: the column name is what matters.
    let aliased = expand_model_tokens(&parse_quote! {
        struct AuditLog {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            #[tideorm(column = "created_at")]
            inserted_on: chrono::DateTime<chrono::Utc>,
            #[tideorm(column = "updated_at")]
            modified_on: chrono::DateTime<chrono::Utc>,
        }
    });
    let insert = insert_setters(&aliased);
    assert!(insert.contains(&format!("inserted_on:{now}")));
    assert!(insert.contains(&format!("modified_on:{now}")));
    assert!(update_setters(&aliased).contains("inserted_on:ActiveValue::NotSet"));
    assert!(aliased.contains("fnhas_timestamps()->bool{true}"));

    // A timestamp column of an unmanageable type keeps the caller's value on both
    // paths, and a lone one is not reported as managed either.
    let untyped = expand_model_tokens(&parse_quote! {
        struct Event {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            created_at: i64,
        }
    });
    assert!(insert_setters(&untyped).contains("created_at:ActiveValue::Set(self.created_at)"));
    // `false` is the default, which the model leaves to the trait.
    assert!(!untyped.contains("fnhas_timestamps()"));

    let untyped = expand_model_tokens(&parse_quote! {
        struct Reading {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            updated_at: i64,
        }
    });
    assert!(update_setters(&untyped).contains(
        "updated_at:if__tideorm_update.writes(1usize){ActiveValue::Set(self.updated_at)}else{ActiveValue::NotSet}"
    ));

    let none = expand_model_tokens(&parse_quote! {
        struct Tag {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            name: String,
        }
    });
    assert!(!none.contains("fnhas_timestamps()"));
}

/// An `Option<DateTime<Utc>>` timestamp has to get `Some(..)` on *both* paths, and
/// an UPDATE leaves `created_at` alone.
#[test]
fn insert_and_update_agree_on_optional_timestamp_columns() {
    let expanded = expand_model_tokens(&parse_quote! {
        struct AuditEntry {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            created_at: Option<chrono::DateTime<chrono::Utc>>,
            updated_at: Option<chrono::DateTime<chrono::Utc>>,
        }
    });

    // Both columns of one write take one clock reading, bound once.
    let now = "ActiveValue::Set(Some(__tideorm_now))";
    let insert = insert_setters(&expanded);
    assert!(insert.contains(&format!("created_at:{now}")));
    assert!(insert.contains(&format!("updated_at:{now}")));
    assert!(expanded.contains("let__tideorm_now=::tideorm::chrono::Utc::now();"));
    // The auto-increment key is written when the model holds one.
    assert!(
        insert.contains("id:::tideorm::model::__auto_increment_key(__tideorm_key_is_new,self.id)")
    );
    assert!(
        expanded
            .contains("let__tideorm_key_is_new=<Selfas::tideorm::model::Model>::is_new(&self);")
    );

    // An UPDATE stamps `updated_at` only when it writes a changed column.
    let update = update_setters(&expanded);
    assert!(update.contains(&format!(
        "updated_at:if__tideorm_update.writes_any(){{{now}}}else{{ActiveValue::NotSet}}"
    )));
    assert!(expanded.contains("let__tideorm_update=::tideorm::model::__update_columns(&self);"));
    assert!(update.contains("created_at:ActiveValue::NotSet"));
    assert!(update.contains("id:ActiveValue::Unchanged(self.id)"));
}

/// `timestamps_naive()` columns are `NaiveDateTime` fields, and they are managed
/// too: left alone, a default-constructed model stored `1970-01-01 00:00:00`.
#[test]
fn naive_timestamp_columns_are_populated() {
    let expanded = expand_model_tokens(&parse_quote! {
        struct Note {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            created_at: chrono::NaiveDateTime,
            updated_at: Option<NaiveDateTime>,
        }
    });

    let now = "__tideorm_now.naive_utc()";
    let insert = insert_setters(&expanded);
    assert!(insert.contains(&format!("created_at:ActiveValue::Set({now})")));
    assert!(insert.contains(&format!("updated_at:ActiveValue::Set(Some({now}))")));

    let update = update_setters(&expanded);
    assert!(update.contains(&format!(
        "updated_at:if__tideorm_update.writes_any(){{ActiveValue::Set(Some({now}))}}else{{ActiveValue::NotSet}}"
    )));
    assert!(update.contains("created_at:ActiveValue::NotSet"));
    assert!(expanded.contains("fnhas_timestamps()->bool{true}"));
}

/// A composite key is unsaved when *any* component is still at its default.
/// The runtime counterpart is
/// `test_is_new_treats_defaulted_composite_primary_key_component_as_unsaved`.
#[test]
fn composite_primary_keys_are_new_when_any_component_is_default() {
    let expanded = expand_model_tokens(&parse_quote! {
        struct Membership {
            #[tideorm(primary_key)]
            user_id: i64,
            #[tideorm(primary_key)]
            role_id: i64,
        }
    });

    assert!(expanded.contains(
        "false||::tideorm::model::__is_default(pk_0)||::tideorm::model::__is_default(pk_1)"
    ));
}

#[test]
fn skipped_fields_are_defaulted_in_generated_constructors() {
    let expanded = expand_model_tokens(&parse_quote! {
        struct User {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            email: String,
            #[tideorm(skip)]
            cached_label: Option<String>,
        }
    });

    // A decoded row holds the field's default, and the field has no column.
    assert!(expanded.contains("cached_label:Default::default()"));
    assert!(!expanded.contains("Column::CachedLabel"));
}

/// Two relations to the same model both compile, each checking its own key:
/// `with(..)` and `load()` go by each field's own keys, and nothing is
/// generated per related model.
#[test]
fn two_relations_to_the_same_model_each_keep_their_keys() {
    let article = expand_model_tokens(&parse_quote! {
        struct Article {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            author_id: i64,
            editor_id: i64,
            #[tideorm(belongs_to = "User", foreign_key = "author_id")]
            author: BelongsTo<User>,
            #[tideorm(belongs_to = "User", foreign_key = "editor_id")]
            editor: BelongsTo<User>,
        }
    });

    assert!(!article.contains("compile_error!"));
    let checks_owner_key = "const_:()=assert!(<User>::__has_column_name(\"id\")";
    assert_eq!(article.matches(checks_owner_key).count(), 2);
    assert!(article.contains("::tideorm::relations::BelongsTo::new(\"author_id\",\"id\")"));
    assert!(article.contains("::tideorm::relations::BelongsTo::new(\"editor_id\",\"id\")"));

    // Distinct targets: one check each.
    let ok = expand_model_tokens(&parse_quote! {
        struct Post {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            user_id: i64,
            #[tideorm(belongs_to = "User", foreign_key = "user_id")]
            author: BelongsTo<User>,
            #[tideorm(has_many = "Comment", foreign_key = "post_id")]
            comments: HasMany<Comment>,
        }
    });

    assert!(!ok.contains("compile_error!"));
    assert_eq!(ok.matches(checks_owner_key).count(), 1);
    let checks_foreign_key = "const_:()=assert!(<Comment>::__has_column_name(\"post_id\")";
    assert_eq!(ok.matches(checks_foreign_key).count(), 1);
}

/// Each entity relation's keys are checked once, and the polymorphic and
/// self-referencing relations get no key check here. The engine entity knows
/// no relations.
#[test]
fn relation_keys_are_checked_once_per_entity_relation() {
    let expanded = expand_model_tokens(&parse_quote! {
        struct Post {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            user_id: i64,
            parent_id: Option<i64>,
            #[tideorm(belongs_to = "User", foreign_key = "user_id")]
            author: BelongsTo<User>,
            #[tideorm(has_many_through = "Tag", pivot = "post_tags", foreign_key = "post_id", related_key = "tag_id")]
            tags: HasManyThrough<Tag, PostTag>,
            #[tideorm(morph_name = "imageable")]
            images: MorphMany<Image>,
            #[tideorm(foreign_key = "parent_id")]
            children: SelfRefMany<Post>,
        }
    });

    assert!(!expanded.contains("enumRelation"));
    assert!(!expanded.contains("RelationDef"));
    assert!(!expanded.contains("orm::Related"));
    assert_eq!(
        expanded
            .matches("const_:()=assert!(<User>::__has_column_name(\"id\")")
            .count(),
        1
    );
    assert_eq!(
        expanded
            .matches("const_:()=assert!(<PostTag>::__has_column_name(\"post_id\")")
            .count(),
        1
    );
}

/// `MorphTo`'s target is chosen per row, so its type parameter is deliberately
/// unbounded; the derive must not force it through `InternalModel`/`ModelMeta`.
#[test]
fn morph_to_targets_are_never_treated_as_models() {
    let expanded = expand_model_tokens(&parse_quote! {
        struct Comment {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            commentable_type: String,
            commentable_id: i64,
            #[tideorm(morph_name = "commentable")]
            commentable: MorphTo<Commentable>,
        }
    });

    assert!(!expanded.contains("<Commentableas::tideorm::internal::InternalModel>"));
    assert!(!expanded.contains("<Commentableas::tideorm::model::ModelMeta>"));
    assert!(
        expanded.contains(
            "::tideorm::relations::MorphTo::new(\"commentable_type\",\"commentable_id\")"
        )
    );
    // `with()` cannot load it, so it has no typed relation, and the model none.
    assert!(!expanded.contains("pubconstrelations"));
}

/// A typed relation names its own model and the related one, `Self` written
/// as the model, since inside the relations struct it would be that struct.
#[test]
fn typed_relations_name_both_models() {
    let expanded = expand_model_tokens(&parse_quote! {
        struct Category {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            parent_id: i64,
            #[tideorm(belongs_to = "Category", foreign_key = "parent_id")]
            parent: BelongsTo<Self>,
            #[tideorm(has_many = "Product", foreign_key = "category_id")]
            products: HasMany<Product>,
        }
    });

    assert!(expanded.contains(
        "pubstructCategoryRelations{pubparent:::tideorm::relations::Relation<Category,Category>,\
         pubproducts:::tideorm::relations::Relation<Category,Product>}"
    ));
    assert!(expanded.contains(
        "pubconstrelations:CategoryRelations=CategoryRelations{\
         parent:::tideorm::relations::Relation::__field(\"parent\"),\
         products:::tideorm::relations::Relation::__field(\"products\")}"
    ));
}

/// Every field-list attribute names real fields, and names them as fields:
/// a typo in `translatable` used to compile and translate nothing.
#[test]
fn field_list_attributes_name_real_fields() {
    for attribute in ["translatable", "searchable"] {
        let key = syn::Ident::new(attribute, proc_macro2::Span::call_site());
        let error = build_context_for(&parse_quote! {
            #[tideorm(#key = "titel")]
            struct Article {
                #[tideorm(primary_key, auto_increment)]
                id: i64,
                title: String,
            }
        })
        .err()
        .unwrap_or_else(|| panic!("an unknown {attribute} field should be rejected"))
        .to_string();
        assert!(
            error.contains(&format!(
                "#[tideorm({attribute} = ...)] references unknown field or column 'titel'"
            )),
            "{error}"
        );
    }

    let error = build_context_for(&parse_quote! {
        #[tideorm(searchable = "title,")]
        struct Article {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            title: String,
        }
    })
    .err()
    .expect("an empty searchable entry should be rejected")
    .to_string();
    assert!(error.contains("lists an empty name"), "{error}");

    let ctx = build_context_for(&parse_quote! {
        #[tideorm(searchable = "heading", translatable = "heading")]
        struct Article {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            #[tideorm(column = "heading")]
            title: String,
        }
    })
    .expect("a column name resolves to its field");
    assert_eq!(ctx.searchable_fields, vec!["title"]);
    assert_eq!(ctx.translatable_fields, vec!["title"]);
}

/// `local_key = "id"` names the primary key whatever it is called, in the
/// wrapper as in the field the key is read from.
#[test]
fn an_id_local_key_names_the_primary_key_column() {
    let expanded = expand_model_tokens(&parse_quote! {
        struct Account {
            #[tideorm(primary_key, auto_increment)]
            account_no: i64,
            #[tideorm(has_many = "Order", foreign_key = "account_no", local_key = "id")]
            orders: HasMany<Order>,
        }
    });

    assert!(
        expanded.contains("::tideorm::relations::HasMany::new(\"account_no\",\"account_no\")"),
        "{expanded}"
    );
    assert!(!expanded.contains("HasMany::new(\"account_no\",\"id\")"));
}

#[test]
fn language_overrides_are_emitted_only_when_declared() {
    let configured = expand_model_tokens(&parse_quote! {
        #[tideorm(translatable = "title")]
        struct Article {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            title: String,
        }
    });
    assert!(!configured.contains("fnallowed_languages()"));
    assert!(!configured.contains("fnfallback_language()"));

    let custom = expand_model_tokens(&parse_quote! {
        #[tideorm(translatable = "title", languages = "en,fr", fallback_language = "fr")]
        struct Article {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            title: String,
        }
    });
    assert!(custom.contains(
        "fnallowed_languages()->Vec<String>{vec![\"en\".to_string(),\"fr\".to_string()]}"
    ));
    assert!(custom.contains("fnfallback_language()->String{\"fr\".to_string()}"));
}

/// `tokenization_enabled` is gone from both traits, so a tokenized model emits the
/// `Tokenizable` impl without it and no inherent shims.
#[test]
fn tokenized_models_emit_only_the_tokenizable_impl() {
    let tokenized = expand_model_tokens(&parse_quote! {
        #[tideorm(tokenize)]
        struct Session {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
        }
    });
    assert!(tokenized.contains("impl::tideorm::tokenization::TokenizableforSession"));
    assert!(!tokenized.contains("tokenization_enabled"));
    assert!(!tokenized.contains("Tokenizable>::token_encoder()"));

    let plain = expand_model_tokens(&parse_quote! {
        struct Plain {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
        }
    });
    assert!(!plain.contains("Tokenizable"));
}

#[test]
fn relation_column_assertion_accessor_is_reachable_across_crates() {
    let expanded = expand_model_tokens(&parse_quote! {
        struct User {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            #[tideorm(column = "mail")]
            email: String,
        }
    });

    assert!(expanded.contains("pubconstfn__has_column_name(name:&str)->bool{::tideorm::model::__str_eq(name,\"id\")||::tideorm::model::__str_eq(name,\"email\")||::tideorm::model::__str_eq(name,\"mail\")}"));
}

#[test]
fn name_lookups_do_not_repeat_identical_patterns() {
    let expanded = expand_model_tokens(&parse_quote! {
        struct Customer {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            #[tideorm(column = "customer_phone")]
            phone: String,
        }
    });

    assert!(!expanded.contains("\"id\"|\"id\""));
    assert!(expanded.contains("\"phone\"|\"customer_phone\"=>"));
}

#[test]
fn entity_manager_pk_key_falls_back_instead_of_panicking() {
    let expanded = expand_model_tokens(&parse_quote! {
        struct User {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
        }
    });

    // The runtime's `model_identity_key` keys an entity, falling back to the
    // key's own rendering; the derive emits no key code that could panic.
    assert!(!expanded.contains("identity_key"));
    assert!(!expanded.contains("entitymanagerprimarykeyshouldserialize"));
}

/// A `cfg(feature = "entity-manager")` in generated code is evaluated against the
/// model's crate: it warned in every crate without that feature and dropped the
/// items in one that enabled `tideorm/entity-manager` without declaring it.
#[test]
fn entity_manager_items_follow_tideorms_own_feature() {
    let expanded = expand_model_tokens(&parse_quote! {
        struct User {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            #[tideorm(has_many = "Post", foreign_key = "user_id")]
            posts: HasMany<Post>,
        }
    });

    assert!(!expanded.contains("feature=\"entity-manager\""));
    assert!(expanded.contains("::tideorm::__if_entity_manager!{impl::tideorm::entity_manager::TideEntityManagerMergePersistedforUser"));
    assert!(
        expanded.contains("::tideorm::__if_entity_manager!{letrelation=relation.with_metadata(")
    );
}

#[test]
fn relations_without_an_eager_path_name_the_limitation() {
    let expanded = expand_model_tokens(&parse_quote! {
        struct Node {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            parent_id: i64,
            children: SelfRefMany<Node>,
        }
    });

    assert!(expanded.contains("hasnoeagerpathforSelfRefManyrelations"));
}

/// A rule that cannot apply, or cannot be read, is reported rather than
/// dropped.
#[test]
fn invalid_validation_rules_are_reported() {
    let cases: [(TokenStream2, TokenStream2, &[&str]); 5] = [
        (
            quote!(#[validate(decimal_places = 2)]),
            quote!(f64),
            &[
                "validation rule 'decimal_places' is incompatible",
                "expected a Decimal or string field",
            ],
        ),
        (
            quote!(#[validate(email)]),
            quote!(i64),
            &[
                "validation rule 'email' is incompatible",
                "field 'age'",
                "type 'i64'",
            ],
        ),
        (
            quote!(#[validate(min_length = 3)]),
            quote!(i64),
            &[
                "validation rule 'min_length' is incompatible",
                "field 'age'",
            ],
        ),
        (
            quote!(#[validate(minlength = 3)]),
            quote!(String),
            &["unknown validation rule 'minlength'"],
        ),
        (
            quote!(#[validate(min_length = "three")]),
            quote!(String),
            &["validation rule 'min_length' expects a non-negative integer"],
        ),
    ];
    for (rule, ty, expected) in cases {
        let error = build_error_for(&parse_quote! {
            struct User {
                #[tideorm(primary_key)]
                id: i64,
                #rule
                age: #ty,
            }
        });
        for fragment in expected {
            assert!(error.contains(fragment), "{rule}: {error}");
        }
    }
}

#[test]
fn validation_allows_string_rules_on_optional_string_fields() {
    for ty in [
        quote!(Option<String>),
        quote!(std::option::Option<std::string::String>),
    ] {
        let ty: Type = syn::parse2(ty).expect("type should parse");
        let ctx = build_context_for(&parse_quote! {
            struct User {
                #[tideorm(primary_key)]
                id: i64,
                #[validate(email, max_length = 255)]
                email: #ty,
            }
        })
        .expect("optional string validation rules should be accepted");

        assert_eq!(ctx.validation_rules.len(), 1);
    }
}

#[test]
fn validation_values_are_not_split_on_embedded_commas() {
    let ctx = build_context_for(&parse_quote! {
        struct User {
            #[tideorm(primary_key)]
            id: i64,
            #[validate(regex = "^[a-z]{3,5}$", max_length = 5)]
            code: String,
        }
    })
    .expect("validation attributes should parse");
    let rendered = rendered_rules(&ctx, "code");

    assert!(rendered.contains("Regex(\"^[a-z]{3,5}$\".to_string())"));
    assert!(rendered.contains("MaxLength("), "{rendered}");
}

#[test]
fn validation_accepts_assignment_function_and_range_forms() {
    let ctx = build_context_for(&parse_quote! {
        struct Reading {
            #[tideorm(primary_key)]
            id: i64,
            #[validate(min_length(3), range = "1..10")]
            label: String,
        }
    })
    .expect("both rule spellings should parse");
    let rendered = rendered_rules(&ctx, "label");

    assert!(rendered.contains("MinLength(3usize)"));
    assert!(rendered.contains("RangeExact(\"1\".to_string(),\"10\".to_string())"));
}

/// A raw-identifier field is named without its `r#` everywhere a name is a string —
/// columns, `ModelMeta::field_names`, serde, lookups, validation messages — and keeps
/// it wherever it is code, so a validated `r#type` no longer expands to `self.type`.
#[test]
fn raw_identifier_fields_use_one_unraw_name() {
    let input: DeriveInput = parse_quote! {
        #[tideorm(table = "docs", encrypted = "type")]
        struct Doc {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            #[validate(min_length = 1)]
            r#type: String,
        }
    };

    let ctx = build_context_for(&input).expect("raw identifier fields should be supported");
    assert_eq!(ctx.field_names, vec!["id", "type"]);
    assert_eq!(ctx.column_names, vec!["id", "type"]);
    assert!(ctx.column_variants.iter().any(|variant| variant == "Type"));
    assert_eq!(ctx.encrypted_fields, vec!["type"]);

    let expanded = expand_model_tokens(&input);
    assert!(expanded.contains("fnfield_names()->&'static[&'staticstr]{&[\"id\",\"type\"]}"));
    assert!(!expanded.contains("\"r#type\""));
    assert!(!expanded.contains("R#type"));
    assert!(expanded.contains("errors.check(\"type\",&self.r#type,"));
    assert!(!expanded.contains("self.type"));
    assert!(expanded.contains("\"type\"=>::tideorm::serde_json::to_value(&self.r#type)"));
    assert!(insert_setters(&expanded).contains(
        "r#type:ActiveValue::Set(::tideorm::model::__encrypt_model_field::<Self,_>(&self.r#type,\"type\",\"type\",)?)"
    ));
}

#[test]
fn internal_entity_module_name_is_snake_cased() {
    let ctx = build_context_for(&parse_quote! {
        struct ApiKey {
            #[tideorm(primary_key)]
            id: i64,
        }
    })
    .expect("build context should be constructed");

    assert_eq!(
        ctx.internal_entity_mod.to_string(),
        "__tideorm_internal_api_key"
    );
}

#[test]
fn index_columns_are_parsed_from_string_literals_containing_option_names() {
    let input: DeriveInput = parse_quote! {
        #[index("name,columns")]
        struct Report {
            #[tideorm(primary_key)]
            id: i64,
            name: String,
            columns: String,
        }
    };

    let indexes = parse_index_attributes(&input.attrs);

    assert_eq!(indexes.len(), 1);
    assert!(!indexes[0].unique);
    assert_eq!(indexes[0].columns, vec!["name", "columns"]);
    assert!(indexes[0].name.is_none());

    build_context_for(&input).expect("index over declared columns should be accepted");
}

#[test]
fn named_index_attributes_still_parse() {
    let input: DeriveInput = parse_quote! {
        #[index(name = "idx_reports_owner", columns = "owner_id, name")]
        #[unique_index("name")]
        struct Report {
            #[tideorm(primary_key)]
            id: i64,
            owner_id: i64,
            name: String,
        }
    };

    let indexes = parse_index_attributes(&input.attrs);

    assert_eq!(indexes.len(), 2);
    assert_eq!(indexes[0].name.as_deref(), Some("idx_reports_owner"));
    assert_eq!(indexes[0].columns, vec!["owner_id", "name"]);
    assert!(!indexes[0].unique);
    assert!(indexes[1].unique);

    build_context_for(&input).expect("named index definitions should be accepted");
}

#[test]
fn malformed_index_attributes_are_reported() {
    let error = build_error_for(&parse_quote! {
        #[index(name = "idx_reports_owner")]
        struct Report {
            #[tideorm(primary_key)]
            id: i64,
            owner_id: i64,
        }
    });

    assert!(error.contains("requires a 'columns' option"));
}

#[test]
fn index_attributes_reject_unknown_columns() {
    let error = build_error_for(&parse_quote! {
        #[unique_index("nickname")]
        struct Report {
            #[tideorm(primary_key)]
            id: i64,
            name: String,
        }
    });

    assert!(error.contains("#[unique_index(..)] references unknown field or column 'nickname'"));
}

/// The sync schema takes each column's type from its field type's `ValueType`,
/// the mapping the model's `Column::def()` uses.
#[test]
fn sync_schema_takes_column_types_from_the_value_type() {
    let expanded = expand_model_tokens(&parse_quote! {
        struct Event {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            happened_at: Option<chrono::DateTime<chrono::Utc>>,
        }
    });

    assert!(expanded.contains(
        "::tideorm::sync::ColumnDef::new(\"happened_at\",<Option<chrono::DateTime<chrono::Utc>>as::tideorm::orm::sql_builder::ValueType>::column_type())"
    ));
    assert!(expanded.contains(
        "::tideorm::sync::ColumnDef::new(\"id\",<i64as::tideorm::orm::sql_builder::ValueType>::column_type()).primary_key().auto_increment().not_null()"
    ));
    assert!(!expanded.contains("normalize_rust_type"));
    assert!(!expanded.contains("__register_for_sync"));
}

/// A `Uuid` key the caller left nil is keyed on insert, on every insert path;
/// the upsert keys the model itself, since it looks the row up by it afterwards.
#[test]
fn a_nil_uuid_key_is_keyed_on_insert() {
    let expanded = expand_model_tokens(&parse_quote! {
        struct Account {
            #[tideorm(primary_key)]
            id: uuid::Uuid,
            name: String,
        }
    });
    assert!(
        insert_setters(&expanded)
            .contains("id:ActiveValue::Set(::tideorm::model::__uuid_key(self.id))"),
        "{expanded}"
    );
    assert!(expanded.contains(
        "letmutmodel=model;model.id=::tideorm::model::__uuid_key(model.id);::tideorm::model::__upsert::<Self>(model,builder,"
    ));

    // Other keys are left as given, and their upsert needs no rebinding.
    let expanded = expand_model_tokens(&parse_quote! {
        struct Setting {
            #[tideorm(primary_key)]
            key: String,
        }
    });
    assert!(!expanded.contains("__uuid_key"));
    assert!(expanded.contains("{::tideorm::model::__upsert::<Self>(model,builder,"));
}

#[test]
fn serde_rename_rules_match_serdes_field_rules() {
    use crate::serde_names::RenameRule;

    for (rule, key) in [
        (RenameRule::Camel, "displayName"),
        (RenameRule::Pascal, "DisplayName"),
        (RenameRule::Kebab, "display-name"),
        (RenameRule::ScreamingSnake, "DISPLAY_NAME"),
        (RenameRule::ScreamingKebab, "DISPLAY-NAME"),
        (RenameRule::Upper, "DISPLAY_NAME"),
        (RenameRule::Lower, "display_name"),
        (RenameRule::Snake, "display_name"),
    ] {
        assert_eq!(rule.apply("display_name"), key);
    }
}

/// A model that derives `Serialize` itself tells TideORM where serde writes
/// each field, so hidden attributes and relation payloads are found by key.
#[test]
fn a_user_serialize_derive_maps_fields_to_their_serde_keys() {
    let expanded = expand_model_tokens(&parse_quote! {
        #[derive(serde::Serialize, serde::Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        #[tideorm(hidden = "password_hash")]
        struct Author {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            display_name: String,
            #[serde(rename(serialize = "pw", deserialize = "password"))]
            password_hash: String,
            #[serde(skip_serializing, default)]
            internal_note: String,
            #[tideorm(has_many = "Book", foreign_key = "author_id")]
            book_list: HasMany<Book>,
        }
    });

    assert!(
        expanded.contains(
            "fnserialized_name(field:&str)->&str{matchfield{\"display_name\"=>\"displayName\",\"password_hash\"=>\"pw\",\"book_list\"=>\"bookList\",other=>other,}}"
        ),
        "{expanded}"
    );
    assert!(
        expanded
            .contains("(\"bookList\",<Bookas::tideorm::model::ModelMeta>::__strip_hidden_payload")
    );
    assert!(expanded.contains("fnset_field_json(&mutself,field:&str"));

    // TideORM's own serializer writes every field under its name.
    let expanded = expand_model_tokens(&parse_quote! {
        struct Plain {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            display_name: String,
        }
    });
    assert!(!expanded.contains("fnserialized_name"));
}

/// An index the model does not name is named by the runtime, as a migration
/// names it; a named one keeps its name.
#[test]
fn unnamed_indexes_are_named_by_the_runtime_like_a_migration() {
    let expanded = expand_model_tokens(&parse_quote! {
        #[tideorm(table = "organization_membership_invitations")]
        #[unique_index("organization_id,invited_email")]
        #[index(name = "invitations_by_email", columns = "email")]
        struct Invitation {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            organization_id: i64,
            invited_email: String,
            email: String,
        }
    });

    assert!(
        expanded.contains("::tideorm::model::IndexDefinition::__generated(\"organization_membership_invitations\",vec![\"organization_id\".to_string(),\"invited_email\".to_string()],true)"),
        "{expanded}"
    );
    assert!(
        expanded.contains("::tideorm::model::IndexDefinition::new(\"invitations_by_email\","),
        "{expanded}"
    );
}

/// The `pub` methods with a receiver that TideORM's source under `src`
/// defines on `QueryBuilder`: in its inherent impls, and through
/// `condition_methods!` and `conditional_methods!`.
fn query_builder_methods_in(src: &std::path::Path) -> std::collections::BTreeSet<String> {
    use proc_macro2::{TokenStream, TokenTree};
    use std::collections::{BTreeSet, HashMap};

    fn rust_files(dir: &std::path::Path, files: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                rust_files(&path, files);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                files.push(path);
            }
        }
    }

    /// Every token of `tokens`, groups opened.
    fn flatten(tokens: TokenStream, out: &mut Vec<TokenTree>) {
        for token in tokens {
            if let TokenTree::Group(group) = &token {
                flatten(group.stream(), out);
            }
            out.push(token);
        }
    }

    fn ident(token: Option<&TokenTree>) -> Option<String> {
        match token {
            Some(TokenTree::Ident(ident)) => Some(ident.to_string()),
            _ => None,
        }
    }

    /// `Target` in a macro invocation that starts `impl[..] Target`.
    fn impl_target(tokens: &TokenStream) -> Option<String> {
        let tokens: Vec<TokenTree> = tokens.clone().into_iter().collect();
        (ident(tokens.first()).as_deref() == Some("impl")).then(|| ident(tokens.get(2)))?
    }

    fn is_query_builder(ty: &Type) -> bool {
        matches!(ty, Type::Path(path)
            if path.path.segments.last().is_some_and(|segment| segment.ident == "QueryBuilder"))
    }

    fn collect(
        items: &[syn::Item],
        methods: &mut BTreeSet<String>,
        invocations: &mut Vec<(String, TokenStream)>,
        definitions: &mut HashMap<String, TokenStream>,
    ) {
        for item in items {
            match item {
                syn::Item::Impl(item)
                    if item.trait_.is_none() && is_query_builder(&item.self_ty) =>
                {
                    for item in &item.items {
                        if let syn::ImplItem::Fn(method) = item
                            && matches!(method.vis, syn::Visibility::Public(_))
                            && method.sig.receiver().is_some()
                        {
                            methods.insert(method.sig.ident.to_string());
                        }
                    }
                }
                syn::Item::Macro(item) if item.mac.path.is_ident("macro_rules") => {
                    let name = item.ident.as_ref().expect("a macro_rules! name");
                    definitions.insert(name.to_string(), item.mac.tokens.clone());
                }
                syn::Item::Macro(item)
                    if impl_target(&item.mac.tokens).as_deref() == Some("QueryBuilder") =>
                {
                    let name = &item.mac.path.segments.last().unwrap().ident;
                    invocations.push((name.to_string(), item.mac.tokens.clone()));
                }
                syn::Item::Mod(module) => {
                    if let Some((_, items)) = &module.content {
                        collect(items, methods, invocations, definitions);
                    }
                }
                _ => {}
            }
        }
    }

    let mut files = Vec::new();
    rust_files(src, &mut files);
    let mut methods = BTreeSet::new();
    let mut invocations = Vec::new();
    let mut definitions = HashMap::new();
    for file in files {
        let source = std::fs::read_to_string(&file).unwrap();
        let parsed = syn::parse_file(&source)
            .unwrap_or_else(|error| panic!("{} does not parse: {error}", file.display()));
        collect(
            &parsed.items,
            &mut methods,
            &mut invocations,
            &mut definitions,
        );
    }

    for (name, invocation) in invocations {
        let mut definition = Vec::new();
        let tokens = definitions.get(&name);
        flatten(
            tokens
                .unwrap_or_else(|| panic!("no definition of {name}!"))
                .clone(),
            &mut definition,
        );
        match name.as_str() {
            // Its methods are spelled out: `pub fn when(..)`.
            "conditional_methods" => {
                for window in definition.windows(3) {
                    if ident(window.first()).as_deref() == Some("pub")
                        && ident(window.get(1)).as_deref() == Some("fn")
                        && let Some(method) = ident(window.get(2))
                    {
                        methods.insert(method);
                    }
                }
            }
            // Its methods come from one table, for each family the invocation
            // names: `where + raw => push_condition, "..";`.
            "condition_methods" => {
                let Some(TokenTree::Group(body)) = invocation.into_iter().last() else {
                    panic!("condition_methods! takes a braced body");
                };
                let tokens: Vec<TokenTree> = body.stream().into_iter().collect();
                let entries = tokens.split(
                    |token| matches!(token, TokenTree::Punct(punct) if punct.as_char() == ';'),
                );
                for entry in entries {
                    let Some(family) = ident(entry.first()) else {
                        continue;
                    };
                    let with_raw = ident(entry.get(2)).as_deref() == Some("raw");
                    let raw = [format!("{family}_raw"), format!("{family}_raw_with")];
                    for method in definition.iter().filter_map(|token| ident(Some(token))) {
                        if method.starts_with(&format!("{family}_"))
                            && (with_raw || !raw.contains(&method))
                        {
                            methods.insert(method);
                        }
                    }
                }
            }
            other => panic!("{other}! emits QueryBuilder methods this test cannot read"),
        }
    }
    methods
}

#[test]
fn reserved_scope_names_are_query_builders_own_methods() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../src");
    // A published `tideorm-macros` ships without TideORM's source.
    if !src.join("query").is_dir() {
        return;
    }
    let methods = query_builder_methods_in(&src);
    for method in [
        "latest",
        "limit",
        "where_eq",
        "or_where_raw_with",
        "when_some",
    ] {
        assert!(methods.contains(method), "{method} was not found");
    }

    let listed = scope_gen::QUERY_BUILDER_METHODS.to_vec();
    let mut sorted = listed.clone();
    sorted.sort_unstable();
    assert_eq!(listed, sorted, "QUERY_BUILDER_METHODS must stay sorted");
    let actual: Vec<&str> = methods.iter().map(String::as_str).collect();
    assert_eq!(
        listed, actual,
        "QUERY_BUILDER_METHODS must list exactly QueryBuilder's own methods"
    );
}

#[test]
fn scopes_cannot_take_a_query_builder_method_name() {
    for name in [
        "latest",
        "limit",
        "distinct",
        "where_eq",
        "or_where_raw",
        "when",
    ] {
        let method = syn::Ident::new(name, proc_macro2::Span::call_site());
        let item: syn::ItemImpl = parse_quote! {
            impl Post {
                fn #method(query: QueryBuilder<Self>) -> QueryBuilder<Self> {
                    query
                }
            }
        };
        let error = generate_query_scope_support(&item).unwrap_err().to_string();
        assert!(
            error.contains(&format!("a scope cannot be named `{name}`")),
            "{error}"
        );
    }

    let item: syn::ItemImpl = parse_quote! {
        impl Post {
            fn published(query: QueryBuilder<Self>) -> QueryBuilder<Self> {
                query
            }
        }
    };
    assert!(generate_query_scope_support(&item).is_ok());
}

/// A model maps one struct to one table. Parameters used to surface as a
/// page of E0107s inside the generated impls, which name the bare struct.
#[test]
fn generic_models_are_refused_with_one_error() {
    let inputs: [DeriveInput; 3] = [
        parse_quote! {
            struct Boxed<T> {
                #[tideorm(primary_key, auto_increment)]
                id: i64,
                #[tideorm(skip)]
                marker: std::marker::PhantomData<T>,
            }
        },
        parse_quote! {
            struct Borrowed<'a> {
                #[tideorm(primary_key, auto_increment)]
                id: i64,
                name: &'a str,
            }
        },
        parse_quote! {
            struct Fixed<const N: usize> {
                #[tideorm(primary_key, auto_increment)]
                id: i64,
            }
        },
    ];
    for input in inputs {
        let error = build_error_for(&input);
        assert!(
            error.contains("a TideORM model cannot be generic"),
            "{error}"
        );
        let expanded = expand_model_tokens(&input);
        assert_eq!(expanded.matches("compile_error!").count(), 1, "{expanded}");
    }
}

/// Every write stores a fresh ciphertext, so an index over an encrypted
/// column enforces and finds nothing: two equal emails both inserted under
/// a unique index.
#[test]
fn indexes_and_full_text_columns_cannot_cover_encrypted_fields() {
    let error = build_error_for(&parse_quote! {
        #[tideorm(encrypted = "email")]
        struct Member {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            #[unique_index]
            email: String,
        }
    });
    assert!(
        error.contains("#[unique_index(..)] cannot cover encrypted field `email`"),
        "{error}"
    );

    // Named by its column, in a composite index.
    let error = build_error_for(&parse_quote! {
        #[tideorm(encrypted = "email")]
        #[index("tenant_id", "mail")]
        struct Member {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            tenant_id: i64,
            #[tideorm(column = "mail")]
            email: String,
        }
    });
    assert!(
        error.contains("#[index(..)] cannot cover encrypted field `email`"),
        "{error}"
    );

    let error = build_error_for(&parse_quote! {
        #[tideorm(encrypted = "notes", searchable = "title,notes")]
        struct Member {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            title: String,
            notes: String,
        }
    });
    assert!(
        error.contains("#[tideorm(searchable = ...)] cannot name encrypted field `notes`"),
        "{error}"
    );

    let ctx = build_context_for(&parse_quote! {
        #[tideorm(encrypted = "notes", searchable = "title")]
        #[index("title")]
        struct Member {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            title: String,
            notes: String,
        }
    })
    .expect("indexes over plaintext columns stay legal beside encrypted ones");
    assert_eq!(ctx.searchable_fields, vec!["title"]);
}

/// `email` is one field's name and the other's column. Resolved by
/// declaration order, `encrypted = "email"` could encrypt the other field
/// and store this one in plaintext.
#[test]
fn a_name_that_is_one_fields_name_and_anothers_column_is_refused() {
    let attributes = [
        quote!(#[tideorm(encrypted = "email")]),
        quote!(#[tideorm(translatable = "email")]),
        quote!(#[unique_index("email")]),
    ];
    for attribute in attributes {
        let error = build_error_for(&parse_quote! {
            #attribute
            struct Account {
                #[tideorm(primary_key, auto_increment)]
                id: i64,
                #[tideorm(column = "email_plain")]
                email: String,
                #[tideorm(column = "email")]
                email_enc: String,
            }
        });
        assert!(
            error.contains(
                "'email' is both the name of field `email` and the column of field `email_enc`"
            ),
            "{attribute}: {error}"
        );
    }

    let error = build_error_for(&parse_quote! {
        struct Membership {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            #[tideorm(column = "org_ref")]
            org: i64,
            #[tideorm(column = "org")]
            org_id: i64,
            #[tideorm(belongs_to = "Organization", foreign_key = "org")]
            organization: BelongsTo<Organization>,
        }
    });
    assert!(
        error.contains("relation key: 'org' is both the name of field `org`"),
        "{error}"
    );

    // The other name of either field is unambiguous.
    for (name, field) in [("email_enc", "email_enc"), ("email_plain", "email")] {
        let ctx = build_context_for(&parse_quote! {
            #[tideorm(encrypted = #name)]
            struct Account {
                #[tideorm(primary_key, auto_increment)]
                id: i64,
                #[tideorm(column = "email_plain")]
                email: String,
                #[tideorm(column = "email")]
                email_enc: String,
            }
        })
        .expect("an unambiguous name resolves");
        assert_eq!(ctx.encrypted_fields, vec![field]);
    }
}

/// A name no attribute gave, an index on the field it means, and `hidden`,
/// where hiding both fields cannot show what was meant to be hidden, are not
/// ambiguous: these models compiled before the ambiguity check and still do.
#[test]
fn names_that_cannot_pick_the_wrong_field_are_not_refused() {
    let tokens = |items: &[TokenStream2]| {
        normalize_tokens(&items.iter().map(ToString::to_string).collect::<String>())
    };

    // An index on a field covers that field's column, in either order.
    for model in [
        quote! {
            struct Account {
                #[tideorm(primary_key, auto_increment)]
                id: i64,
                #[unique_index]
                #[tideorm(column = "email_address")]
                email: String,
                #[tideorm(column = "email")]
                legacy_email: Option<String>,
            }
        },
        quote! {
            struct Account {
                #[tideorm(primary_key, auto_increment)]
                id: i64,
                #[tideorm(column = "email")]
                legacy_email: Option<String>,
                #[unique_index]
                #[tideorm(column = "email_address")]
                email: String,
            }
        },
    ] {
        let ctx = build_context_for(&syn::parse2(model).unwrap())
            .unwrap_or_else(|error| panic!("an index on a field names that field: {error}"));
        let indexes = tokens(&ctx.unique_index_impls);
        assert!(
            indexes.contains("vec![\"email_address\".to_string()]"),
            "{indexes}"
        );
    }

    // `hidden` naming a skip field that is another field's column hides both.
    for hidden in ["password", "password, password_hash"] {
        let ctx = build_context_for(&parse_quote! {
            #[tideorm(hidden = #hidden)]
            struct User {
                #[tideorm(primary_key, auto_increment)]
                id: i64,
                #[tideorm(skip)]
                password: Option<String>,
                #[tideorm(column = "password")]
                password_hash: String,
            }
        })
        .unwrap_or_else(|error| panic!("{hidden}: {error}"));
        assert_eq!(
            ctx.hidden_attrs,
            vec!["password", "password_hash"],
            "{hidden}"
        );
    }

    // A relation naming no local key keys by the primary key itself.
    let ctx = build_context_for(&parse_quote! {
        struct Author {
            #[tideorm(primary_key, auto_increment, column = "user_id")]
            id: i64,
            #[tideorm(column = "creator")]
            user_id: i64,
            #[tideorm(has_many = "Book", foreign_key = "author_id")]
            books: HasMany<Book>,
        }
    })
    .unwrap_or_else(|error| panic!("the default local key is the primary key: {error}"));
    let wiring = tokens(&ctx.relation_wiring);
    assert!(
        wiring.contains("with_parent_pk(self.id.clone(),"),
        "{wiring}"
    );
    assert!(!wiring.contains("self.user_id"), "{wiring}");

    // The default soft-delete column and a morph's columns are columns.
    let ctx = build_context_for(&parse_quote! {
        #[tideorm(soft_delete)]
        struct Post {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            #[tideorm(column = "removed_at")]
            deleted_at: Option<DateTime<Utc>>,
            #[tideorm(column = "deleted_at")]
            archived_at: Option<DateTime<Utc>>,
        }
    })
    .unwrap_or_else(|error| panic!("the default soft-delete column: {error}"));
    let (ident, column) = ctx.soft_delete.expect("soft delete should be resolved");
    assert_eq!(
        (ident.to_string(), column.as_str()),
        ("archived_at".into(), "deleted_at")
    );

    let ctx = build_context_for(&parse_quote! {
        struct Comment {
            #[tideorm(primary_key, auto_increment)]
            id: i64,
            #[tideorm(column = "legacy_ref")]
            commentable_id: i64,
            #[tideorm(column = "commentable_id")]
            target_id: i64,
            commentable_type: String,
            #[tideorm(morph_name = "commentable")]
            commentable: MorphTo<Commentable>,
        }
    })
    .unwrap_or_else(|error| panic!("a morph's derived columns: {error}"));
    let wiring = tokens(&ctx.relation_wiring);
    assert!(
        wiring.contains("with_values(self.commentable_type.clone(),self.target_id.clone())"),
        "{wiring}"
    );
}

/// `#[derive(Fill)]` refuses an input whose fields write one model field
/// twice, or a `skip` field that names a target, and reads a field named
/// `model` off the input, not the model it writes.
#[test]
fn fill_refuses_double_writes_and_reads_every_field_off_the_input() {
    let refusal = |input: DeriveInput| crate::fill::expand(&input).unwrap_err().to_string();
    let twice = refusal(parse_quote! {
        #[fill(model = User)]
        struct Body { name: String, #[fill(to = name)] display: String }
    });
    assert!(
        twice.contains("two fields of this input write the model's `name`"),
        "{twice}"
    );
    let skipped = refusal(parse_quote! {
        #[fill(model = User)]
        struct Body { #[fill(skip, to = name)] name: String }
    });
    assert!(
        skipped.contains("a `skip` field writes nothing"),
        "{skipped}"
    );
    let missing = refusal(parse_quote! {
        struct Body { name: String }
    });
    assert!(missing.contains("model"), "{missing}");

    let expanded = crate::fill::expand(&parse_quote! {
        #[fill(model = Car)]
        struct Body { model: String }
    })
    .unwrap()
    .to_string();
    assert!(
        normalize_tokens(&expanded).contains("model.model=::core::convert::Into::into(self.model)"),
        "{expanded}"
    );
}
