//! `icontains`: literal text filters that ignore case.

use crate::fixtures::memory_database;
use tideorm::prelude::*;

#[tideorm::model(table = "searched_posts")]
struct Post {
    #[tideorm(primary_key)]
    id: i64,
    title: String,
    summary: Option<String>,
}

const SCHEMA: &str = "CREATE TABLE searched_posts(id INTEGER PRIMARY KEY, title TEXT NOT NULL, summary TEXT); \
     INSERT INTO searched_posts VALUES (1, 'Rust Guide', 'ÉCOLE'), (2, '100% RUST', NULL), (3, 'a_b\\c', 'plain')";

async fn ids(query: tideorm::query::QueryBuilder<Post>) -> Vec<i64> {
    query.order_asc("id").pluck(Post::ID).await.unwrap()
}

#[tokio::test]
async fn icontains_folds_case_and_keeps_the_value_literal() {
    let db = memory_database(SCHEMA).await;
    // `contains` follows this pragma; `icontains` does not.
    db.exec_raw("PRAGMA case_sensitive_like = ON")
        .await
        .unwrap();
    let posts = || Post::query_with(&db);

    assert_eq!(
        ids(posts().where_contains("title", "rust")).await,
        [0_i64; 0]
    );
    assert_eq!(ids(posts().where_icontains("title", "rUsT")).await, [1, 2]);
    assert_eq!(ids(posts().where_icontains(Post::TITLE, "0% r")).await, [2]);
    assert_eq!(ids(posts().where_icontains("title", "_B\\C")).await, [3]);
    assert_eq!(ids(posts().where_icontains("title", "%")).await, [2]);
    assert_eq!(
        ids(posts().where_col(Post::TITLE.icontains("GUIDE"))).await,
        [1]
    );
    assert_eq!(
        ids(posts().where_col(Post::SUMMARY.icontains("PLAIN"))).await,
        [3]
    );
    // A NULL column never matches, and SQLite folds ASCII letters only.
    assert_eq!(ids(posts().where_icontains("summary", "")).await, [1, 3]);
    assert_eq!(
        ids(posts().where_icontains("summary", "é")).await,
        [0_i64; 0]
    );
    assert_eq!(
        ids(posts()
            .or_where_icontains("title", "guide")
            .or_where_icontains("summary", "LAIN"))
        .await,
        [1, 3]
    );
}

#[tokio::test]
async fn an_empty_icontains_is_no_filter_for_a_delete_or_update() {
    let db = memory_database(SCHEMA).await;
    let posts = || Post::query_with(&db);

    assert!(posts().where_icontains("title", "").delete().await.is_err());
    assert!(
        posts()
            .where_icontains("title", "")
            .update_all()
            .set("summary", "x")
            .execute()
            .await
            .is_err()
    );
    assert_eq!(posts().count().await.unwrap(), 3);
    assert_eq!(
        posts()
            .where_icontains("title", "GUIDE")
            .delete()
            .await
            .unwrap(),
        1
    );
}
