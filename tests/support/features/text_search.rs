//! `icontains` on every backend.

use super::super::backend;
use tideorm::migration::Schema;
use tideorm::prelude::*;

#[tideorm::model(table = "text_search_posts")]
struct Post {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    title: String,
    summary: Option<String>,
}

async fn ids(query: tideorm::query::QueryBuilder<Post>) -> Vec<i64> {
    query.order_asc("id").pluck(Post::ID).await.expect("search")
}

#[tokio::test]
async fn icontains_ignores_case_and_reads_the_value_literally() {
    if !backend::connect().await {
        return;
    }
    let mut schema = Schema::new(backend::DATABASE_TYPE);
    schema
        .drop_table_if_exists("text_search_posts")
        .await
        .expect("drop");
    schema
        .create_table("text_search_posts", |t| {
            t.id();
            t.string("title").not_null();
            t.string("summary");
        })
        .await
        .expect("create");

    let mut stored = Vec::new();
    for (title, summary) in [
        ("Rust Guide", Some("first")),
        ("100% RUST", None),
        (r"a_b\c", Some("PLAIN")),
        ("axbyc", Some("other")),
    ] {
        let post = Post {
            id: 0,
            title: title.into(),
            summary: summary.map(Into::into),
        };
        stored.push(Post::create(post).await.expect("insert").id);
    }
    let [guide, percent, marks, _] = stored[..] else {
        panic!("four rows: {stored:?}");
    };

    let search = |text: &str| ids(Post::query().where_icontains("title", text));
    assert_eq!(search("rust").await, [guide, percent]);
    assert_eq!(search("RUST G").await, [guide]);
    assert_eq!(search("%").await, [percent]);
    assert_eq!(search("_").await, [marks]);
    assert_eq!(search(r"_B\C").await, [marks]);
    assert_eq!(
        ids(Post::query().where_col(Post::SUMMARY.icontains("plain"))).await,
        [marks]
    );
    assert_eq!(
        ids(Post::query().where_icontains(Post::SUMMARY, "FIRST")).await,
        [guide]
    );
    // The NULL summary never matches.
    let every = ids(Post::query().where_icontains("summary", "")).await;
    assert!(!every.contains(&percent) && every.len() == 3, "{every:?}");
    assert_eq!(
        ids(Post::query()
            .or_where_icontains("title", "GUIDE")
            .or_where_icontains("summary", "plain"))
        .await,
        [guide, marks]
    );

    assert!(
        Post::query()
            .where_icontains("title", "")
            .delete()
            .await
            .is_err()
    );
    let updated = Post::update_all()
        .where_icontains("title", "guide")
        .set("summary", "found")
        .execute()
        .await
        .expect("update");
    assert_eq!(updated, 1);
}
