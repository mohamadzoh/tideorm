//! Translation payloads rendered by `to_json`.

use std::collections::HashMap;

use crate::fixtures::global_memory_database;
use tideorm::prelude::*;

#[tideorm::model(
    table = "translated_articles",
    translatable = "title,body",
    fallback_language = "en"
)]
struct Article {
    #[tideorm(primary_key)]
    id: i64,
    title: String,
    body: String,
    translations: Option<serde_json::Value>,
}

/// A payload another client wrote out of shape (no object, a field holding
/// `null` or a bare string) made `to_json` return `{}` for the whole model.
#[tokio::test]
async fn a_malformed_translations_payload_does_not_blank_to_json() {
    let db = global_memory_database(
        "CREATE TABLE translated_articles(id INTEGER PRIMARY KEY, title TEXT, body TEXT, translations TEXT)",
    )
    .await;
    db.exec_raw(
        r#"INSERT INTO translated_articles VALUES
            (1, 'Hello', 'Text', '[]'),
            (2, 'Hello', 'Text', '{"title": null, "body": {"fr": "Texte"}}'),
            (3, 'Hello', 'Text', '{"title": "Bonjour", "body": {"fr": "Texte"}}')"#,
    )
    .await
    .unwrap();

    let french = HashMap::from([("language".to_string(), "fr".to_string())]);
    let rendered: Vec<serde_json::Value> = Article::query()
        .order_asc(Article::columns.id)
        .get()
        .await
        .unwrap()
        .iter()
        .map(|article| article.to_json(Some(french.clone())))
        .collect();

    for (index, json) in rendered.iter().enumerate() {
        assert_eq!(json["id"], index as i64 + 1, "{json}");
        // The malformed field keeps the model's own value.
        assert_eq!(json["title"], "Hello", "{json}");
        assert!(json.get("translations").is_none(), "{json}");
    }
    assert_eq!(rendered[0]["body"], "Text");
    // A well-formed field beside a malformed one is still translated.
    assert_eq!(rendered[1]["body"], "Texte");
    assert_eq!(rendered[2]["body"], "Texte");
}

/// `to_json_in` renders one language without an options map, and the
/// collection forms take a borrowed slice.
#[tokio::test]
async fn to_json_in_renders_one_language() {
    let article = Article {
        id: 1,
        title: "Hello".into(),
        body: "Text".into(),
        translations: Some(serde_json::json!({"title": {"fr": "Bonjour"}})),
    };
    assert_eq!(article.to_json_in("fr")["title"], "Bonjour");
    assert_eq!(article.try_to_json_in("fr").unwrap()["body"], "Text");
    assert_eq!(article.to_json_in("en")["title"], "Hello");

    let articles = vec![article];
    let french = HashMap::from([("language".to_string(), "fr".to_string())]);
    let rendered = Article::collection_to_json(&articles, Some(french));
    assert_eq!(rendered[0]["title"], "Bonjour");
    let rendered = Article::try_collection_to_json(articles.as_slice(), None).unwrap();
    assert_eq!(rendered[0]["title"], "Hello");
}

#[tideorm::model(
    table = "translated_secrets",
    translatable = "title",
    hidden = "secret"
)]
struct Guarded {
    #[tideorm(primary_key)]
    id: i64,
    title: String,
    secret: String,
    translations: Option<serde_json::Value>,
}

impl HasTranslations for Guarded {
    fn translatable_fields() -> Vec<&'static str> {
        vec!["title"]
    }

    fn allowed_languages() -> Vec<String> {
        vec!["en".to_string()]
    }

    fn fallback_language() -> String {
        "en".to_string()
    }

    fn get_translations_data(&self) -> Result<TranslationsData, TranslationError> {
        Ok(self
            .translations
            .as_ref()
            .map_or_else(TranslationsData::new, TranslationsData::from_json))
    }

    fn set_translations_data(&mut self, data: TranslationsData) -> Result<(), TranslationError> {
        self.translations = Some(data.to_json());
        Ok(())
    }

    fn get_default_value(&self, _field: &str) -> Result<serde_json::Value, TranslationError> {
        Ok(serde_json::json!(self.title))
    }
}

#[test]
fn translated_json_leaves_hidden_fields_out() {
    let model = Guarded {
        id: 1,
        title: "Hello".into(),
        secret: "s3cret".into(),
        translations: None,
    };
    for json in [
        model.to_translated_json_in("en"),
        model.to_translated_json(None),
        model.to_json_with_all_translations(),
    ] {
        assert_eq!(json["title"], "Hello", "{json}");
        assert!(json.get("secret").is_none(), "{json}");
    }
}

#[tideorm::model(table = "typed_translations")]
struct TypedPost {
    #[tideorm(primary_key)]
    id: i64,
    title: tideorm::translations::Translated,
    summary: Option<tideorm::translations::Translated<String>>,
    views: i64,
}

#[tideorm::model(table = "json_twin")]
struct JsonTwin {
    #[tideorm(primary_key)]
    id: i64,
    title: serde_json::Value,
    summary: Option<serde_json::Value>,
}

#[tokio::test]
async fn a_translated_field_is_stored_in_its_own_column() {
    use tideorm::translations::Translated;

    let db = global_memory_database(
        "CREATE TABLE typed_translations(id INTEGER PRIMARY KEY, title JSON NOT NULL, summary JSON, views INTEGER NOT NULL)",
    )
    .await;
    let title = Translated::from([("en", "Shoes"), ("ar", "أحذية")]);
    TypedPost::create(TypedPost {
        id: 1,
        title: title.clone(),
        summary: None,
        views: 0,
    })
    .await
    .unwrap();

    let mut post = TypedPost::find(1).await.unwrap().unwrap();
    assert_eq!(post.title, title);
    assert_eq!(post.summary, None);

    // Only the changed column is written, so a concurrent write of another stays.
    db.exec_raw("UPDATE typed_translations SET views = 7")
        .await
        .unwrap();
    post.title.set("en", "Boots");
    post.update().await.unwrap();
    let stored = TypedPost::find(1).await.unwrap().unwrap();
    assert_eq!(stored.title.get("en").map(String::as_str), Some("Boots"));
    assert_eq!(stored.title.get("ar").map(String::as_str), Some("أحذية"));
    assert_eq!(stored.views, 7);

    let found = TypedPost::query()
        .where_json_contains(TypedPost::columns.title, serde_json::json!({"en": "Boots"}))
        .get()
        .await
        .unwrap();
    assert_eq!(found.len(), 1);

    for malformed in ["'\"Shoes\"'", "'{\"en\": 1}'", "'null'"] {
        db.exec_raw(&format!(
            "UPDATE typed_translations SET title = {malformed}"
        ))
        .await
        .unwrap();
        let error = TypedPost::find(1).await.unwrap_err().to_string();
        assert!(error.contains("title"), "{malformed}: {error}");
    }
}

#[test]
fn a_translated_field_syncs_as_a_json_field_does() {
    let types = |schema: tideorm::sync::ModelSchema| {
        schema
            .columns
            .iter()
            .filter(|column| column.name != "views")
            .map(|column| format!("{column:?}"))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        types(TypedPost::__get_sync_schema()),
        types(JsonTwin::__get_sync_schema())
    );
}
