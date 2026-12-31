//! Find-or-create with NULL filters, and a PostgreSQL array in a raw template.

use tideorm::migration::Schema;
use tideorm::prelude::*;

use super::super::backend;

#[tideorm::model(table = "feature_null_drafts")]
struct Draft {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    title: String,
    parent_id: Option<i32>,
}

#[tokio::test]
async fn a_null_filter_finds_the_row_it_created() {
    if !backend::connect().await {
        return;
    }
    let mut schema = Schema::new(backend::DATABASE_TYPE);
    schema
        .drop_table_if_exists("feature_null_drafts")
        .await
        .unwrap();
    schema
        .create_table("feature_null_drafts", |t| {
            t.id();
            t.string("title").not_null();
            t.integer("parent_id");
        })
        .await
        .unwrap();

    let root = || {
        Draft::query()
            .where_eq(Draft::TITLE, "a")
            .where_null(Draft::PARENT_ID)
    };
    let created = root().first_or_create(Draft::default()).await.unwrap();
    let found = root().first_or_create(Draft::default()).await.unwrap();
    assert!(created.was_created() && !found.was_created());
    assert_eq!(found.model().parent_id, None);

    if backend::DATABASE_TYPE == DatabaseType::Postgres {
        let matched = Draft::query()
            .where_raw_with("title = ANY(ARRAY[?::text])", ["a".into()])
            .count()
            .await
            .unwrap();
        assert_eq!(matched, 1);
    }
}
