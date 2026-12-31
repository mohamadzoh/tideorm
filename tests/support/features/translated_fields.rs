//! A `Translated` model field on every backend.

use serde_json::json;
use tideorm::migration::Schema;
use tideorm::prelude::*;
use tideorm::translations::Translated;

use super::super::backend;

#[tideorm::model(table = "translated_field_posts")]
struct Post {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    title: Translated,
    summary: Option<Translated>,
}

#[tokio::test]
async fn translated_fields_round_trip_and_filter() {
    if !backend::connect().await {
        return;
    }
    let mut schema = Schema::new(backend::DATABASE_TYPE);
    schema
        .drop_table_if_exists("translated_field_posts")
        .await
        .unwrap();
    schema
        .create_table("translated_field_posts", |t| {
            t.id();
            t.jsonb("title").not_null();
            t.jsonb("summary");
        })
        .await
        .unwrap();

    let title = Translated::from([("en", "Shoes"), ("ar", "أحذية")]);
    let created = Post::create(Post {
        id: 0,
        title: title.clone(),
        summary: None,
    })
    .await
    .unwrap();

    let mut post = Post::find(created.id).await.unwrap().unwrap();
    assert_eq!(post.title, title);
    assert_eq!(post.summary, None);

    post.title.set("en", "Boots");
    post.summary = Some(Translated::from([("en", "Warm")]));
    let post = post.update().await.unwrap();

    let found = Post::query()
        .where_json_contains(Post::columns.title, json!({"en": "Boots"}))
        .get()
        .await
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].title.get("ar").map(String::as_str), Some("أحذية"));
    assert_eq!(found[0].summary, post.summary);
}
