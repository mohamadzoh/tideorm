//! `insert_if_absent()`: the row is inserted, or the stored one is left alone.

use crate::fixtures::memory_database;
use tideorm::prelude::*;

#[tideorm::model(table = "absent_tags")]
struct Tag {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    slug: Option<String>,
    label: String,
}

#[tideorm::model(table = "absent_memberships", append_only)]
struct Membership {
    #[tideorm(primary_key, auto_increment = false)]
    user_id: i64,
    #[tideorm(primary_key, auto_increment = false)]
    group_id: i64,
}

fn tag(id: i64, slug: Option<&str>, label: &str) -> Tag {
    Tag {
        id,
        slug: slug.map(str::to_string),
        label: label.into(),
    }
}

async fn database() -> Database {
    memory_database(
        "CREATE TABLE absent_tags(id INTEGER PRIMARY KEY AUTOINCREMENT, slug TEXT UNIQUE, \
         label TEXT NOT NULL UNIQUE); \
         CREATE TABLE absent_memberships(user_id INTEGER, group_id INTEGER, \
         PRIMARY KEY(user_id, group_id))",
    )
    .await
}

#[tokio::test]
async fn only_a_new_row_comes_back_and_a_stored_one_is_untouched() {
    database()
        .await
        .scope(async {
            let insert = |row: Tag| Tag::on_conflict([Tag::columns.slug]).insert_if_absent(row);
            let new = insert(tag(0, Some("a"), "A")).await?.expect("a new row");
            assert!(new.id > 0);
            assert!(insert(tag(0, Some("a"), "changed")).await?.is_none());
            assert_eq!(Tag::find(new.id).await?.expect("stored").label, "A");

            let error = insert(tag(0, Some("b"), "A")).await.unwrap_err();
            assert!(error.is_unique_violation(), "{error}");

            // NULL conflicts with no row.
            assert!(insert(tag(0, None, "n1")).await?.is_some());
            assert!(insert(tag(0, None, "n2")).await?.is_some());

            // Keyed by the auto-increment key: unnumbered, held and taken.
            let by_id = |row: Tag| Tag::on_conflict([Tag::columns.id]).insert_if_absent(row);
            assert!(by_id(tag(0, Some("c"), "C")).await?.is_some());
            let held = by_id(tag(100, Some("d"), "D")).await?.expect("a free key");
            assert_eq!(held.id, 100);
            assert!(by_id(tag(100, Some("e"), "E")).await?.is_none());

            // The key is the conflict target, on an append-only model.
            let member = || Membership {
                user_id: 1,
                group_id: 2,
            };
            for expected in [true, false] {
                let written = Membership::on_conflict(["user_id", "group_id"])
                    .do_nothing()
                    .insert_if_absent(member())
                    .await?;
                assert_eq!(written.is_some(), expected);
            }
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn naming_columns_to_update_is_refused_before_a_write() {
    database()
        .await
        .scope(async {
            let on_slug = || Tag::on_conflict([Tag::columns.slug]);
            for builder in [
                on_slug().update_columns([Tag::columns.label]),
                on_slug().update_all_except([Tag::columns.label]),
            ] {
                let error = builder
                    .insert_if_absent(tag(0, Some("a"), "A"))
                    .await
                    .unwrap_err();
                assert!(matches!(error, tideorm::Error::Query { .. }), "{error:?}");
                assert!(error.to_string().contains("updates nothing"), "{error}");
            }
            assert_eq!(Tag::count().await?, 0);
            Ok(())
        })
        .await
        .unwrap();
}
