//! An update writes an encrypted column only when its plaintext changed.

use crate::fixtures::{close_global, global_memory_database};
use tideorm::prelude::*;

#[tideorm::model(table = "sealed_notes", encrypted = "body")]
struct SealedNote {
    #[tideorm(primary_key)]
    id: i64,
    title: String,
    body: String,
}

async fn ciphertext(db: &Database) -> String {
    let rows = db
        .query_raw_json("SELECT body FROM sealed_notes")
        .await
        .unwrap();
    rows[0]["body"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn an_unchanged_encrypted_field_keeps_its_ciphertext() {
    TokenConfig::set_encryption_key("partial-update-key");
    let db = global_memory_database(
        "CREATE TABLE sealed_notes(id INTEGER PRIMARY KEY, title TEXT NOT NULL, body TEXT NOT NULL)",
    )
    .await;
    let mut note = SealedNote::create(SealedNote {
        id: 1,
        title: "first".into(),
        body: "secret".into(),
    })
    .await
    .unwrap();
    let sealed = ciphertext(&db).await;

    note.title = "second".into();
    let mut note = note.update().await.unwrap();
    assert_eq!(ciphertext(&db).await, sealed);

    note.body = "another secret".into();
    note.update().await.unwrap();
    assert_ne!(ciphertext(&db).await, sealed);
    let stored = SealedNote::find(1).await.unwrap().unwrap();
    assert_eq!(
        (stored.title.as_str(), stored.body.as_str()),
        ("second", "another secret")
    );
    close_global(&db).await;
}
