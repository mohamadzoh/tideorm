//! The code the derive emits for a model, compiled under `deny(warnings)`:
//! the model's field names reach generated items, which must not warn for
//! them in the model's own crate.
#![deny(warnings)]

use crate::fixtures::global_memory_database;
use tideorm::prelude::*;

/// A legacy schema's names: a `_`-prefixed field and a camelCase one. The
/// struct allows its own names; the generated deserializer and columns
/// struct used to warn `non_snake_case` regardless.
#[tideorm::model(table = "legacy_accounts")]
#[allow(non_snake_case)]
struct LegacyAccount {
    #[tideorm(primary_key)]
    id: i64,
    #[tideorm(column = "private_note")]
    _private: String,
    displayName: String,
}

#[tokio::test]
async fn underscored_and_camel_case_fields_compile_quietly_and_round_trip() {
    let db = global_memory_database(
        "CREATE TABLE legacy_accounts(id INTEGER PRIMARY KEY, private_note TEXT, display_name TEXT)",
    )
    .await;
    LegacyAccount::create(LegacyAccount {
        id: 1,
        _private: "note".to_string(),
        displayName: "Ada".to_string(),
    })
    .await
    .unwrap();

    let loaded = LegacyAccount::query_with(&db)
        .where_eq(LegacyAccount::columns.displayName, "Ada".to_string())
        .first()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(loaded._private, "note");

    let json = serde_json::to_value(&loaded).unwrap();
    assert_eq!(json["displayName"], "Ada");
    let back: LegacyAccount = serde_json::from_value(json).unwrap();
    assert_eq!(
        (back._private, back.displayName),
        ("note".into(), "Ada".into())
    );
}

/// A model in a module that imports `tideorm::Result`, whose one parameter
/// would not fit a `Result<_, DbErr>` the generated code wrote unqualified.
mod with_tideorm_result_in_scope {
    #[allow(unused_imports)]
    use tideorm::Result;

    #[tideorm::model(table = "scoped_results")]
    pub struct ScopedResult {
        #[tideorm(primary_key, auto_increment)]
        pub id: i64,
        pub name: String,
    }
}

/// Models named like the generic parameters of the generated serde impls:
/// `A` failed with E0574 and `D` with E0401 when those impls used them.
mod with_one_letter_names {
    #[tideorm::model(table = "a_rows")]
    pub struct A {
        #[tideorm(primary_key)]
        pub id: i64,
    }

    #[tideorm::model(table = "d_rows")]
    pub struct D {
        #[tideorm(primary_key)]
        pub id: i64,
        pub e: Option<i64>,
    }

    #[test]
    fn round_trip_through_serde() {
        let a: A = serde_json::from_value(serde_json::json!({"id": 1})).unwrap();
        let d: D = serde_json::from_value(serde_json::json!({"id": 2, "e": 3})).unwrap();
        assert_eq!((a.id, d.id, d.e), (1, 2, Some(3)));
        assert_eq!(serde_json::to_value(&d).unwrap()["e"], 3);
    }
}

/// `{:?}` leaves out what a log must not hold: a hidden field's value and an
/// encrypted one's. The soft-delete column, hidden only by default, stays.
mod redacted_debug {
    use tideorm::prelude::*;

    #[tideorm::model(table = "debug_logins", hidden = "password_hash", soft_delete)]
    pub struct Login {
        #[tideorm(primary_key)]
        pub id: i64,
        pub password_hash: String,
        pub deleted_at: Option<DateTime<Utc>>,
    }

    #[cfg(feature = "encrypted-fields")]
    #[tideorm::model(table = "debug_documents", encrypted = "number")]
    pub struct Document {
        #[tideorm(primary_key)]
        pub id: i64,
        pub number: String,
    }

    #[cfg(feature = "attachments")]
    #[tideorm::model(table = "debug_scans", has_one_files = "scan", hidden = "scan")]
    pub struct Scan {
        #[tideorm(primary_key)]
        pub id: i64,
        pub files: Option<serde_json::Value>,
    }

    #[test]
    fn secrets_are_redacted() {
        let login = Login {
            id: 1,
            password_hash: "argon2-secret".into(),
            deleted_at: None,
        };
        assert_eq!(
            format!("{login:?}"),
            "Login { id: 1, password_hash: <redacted>, deleted_at: None }"
        );
        #[cfg(feature = "encrypted-fields")]
        assert_eq!(
            format!(
                "{:?}",
                Document {
                    id: 2,
                    number: "AB-123".into()
                }
            ),
            "Document { id: 2, number: <redacted> }"
        );
        #[cfg(feature = "attachments")]
        assert_eq!(
            format!(
                "{:?}",
                Scan {
                    id: 3,
                    files: Some(serde_json::json!({ "scan": { "key": "id-card.png" } })),
                }
            ),
            "Scan { id: 3, files: <redacted> }",
            "a hidden attachment hides the field that holds it"
        );
    }
}

/// Field types written from where the model stands: paths through `super`,
/// alone and inside other types, and `Self`. The generated entity is one
/// module below the model, where both name something else.
mod paths_from_the_model {
    use crate::fixtures::memory_database;
    use tideorm::prelude::Model;

    #[derive(
        Clone,
        Debug,
        Default,
        PartialEq,
        tideorm::orm::DeriveValueType,
        serde::Serialize,
        serde::Deserialize,
    )]
    pub struct Score(i64);

    mod post {
        use tideorm::prelude::*;

        #[tideorm::model(table = "path_posts")]
        pub struct Post {
            #[tideorm(primary_key)]
            pub id: i64,
            pub author_id: i64,
            pub reply_to: Option<i64>,
            pub score: super::Score,
            pub best_score: Option<super::super::paths_from_the_model::Score>,
            #[tideorm(belongs_to = "Author", foreign_key = "author_id")]
            pub author: BelongsTo<super::author::Author>,
            #[tideorm(belongs_to = "Post", foreign_key = "reply_to")]
            pub parent: BelongsTo<Self>,
            #[tideorm(has_many = "Post", foreign_key = "reply_to")]
            pub replies: HasMany<Self>,
        }
    }

    mod author {
        use tideorm::prelude::*;

        #[tideorm::model(table = "path_authors")]
        pub struct Author {
            #[tideorm(primary_key)]
            pub id: i64,
            #[tideorm(has_many = "Post", foreign_key = "author_id")]
            pub posts: HasMany<super::post::Post>,
        }
    }

    #[tokio::test]
    async fn models_load_through_them() {
        let db = memory_database(
            "CREATE TABLE path_authors(id INTEGER PRIMARY KEY); \
             CREATE TABLE path_posts(id INTEGER PRIMARY KEY, author_id INTEGER NOT NULL, \
             reply_to INTEGER, score INTEGER NOT NULL, best_score INTEGER); \
             INSERT INTO path_authors VALUES(1); \
             INSERT INTO path_posts VALUES(1,1,NULL,5,7),(2,1,1,6,NULL)",
        )
        .await;

        let author = author::Author::query_with(&db)
            .with("posts.replies")
            .with("posts.parent")
            .find_or_fail(1)
            .await
            .unwrap();
        let posts = author.posts.get_cached().unwrap();
        assert_eq!(
            (&posts[0].score, &posts[0].best_score),
            (&Score(5), &Some(Score(7)))
        );
        assert_eq!(posts[0].replies.get_cached().unwrap()[0].id, 2);
        assert_eq!(posts[1].parent.get_cached().unwrap().id, 1);

        let post = post::Post::query_with(&db)
            .with("author")
            .find_or_fail(2)
            .await
            .unwrap();
        assert_eq!(post.author.get_cached().unwrap().id, 1);
    }
}
