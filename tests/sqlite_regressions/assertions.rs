//! The database assertions of `tideorm::testing`: they pass when the rows
//! are there, and panic with the table, the query and what they found when
//! they are not.

use crate::fixtures::memory_database;
use futures_util::FutureExt;
use std::panic::AssertUnwindSafe;
use tideorm::prelude::*;
use tideorm::testing::{
    assert_database_count, assert_database_has, assert_database_missing, assert_model_exists,
    assert_model_missing, assert_soft_deleted,
};

#[tideorm::model(table = "asserted_notes", soft_delete)]
struct Note {
    #[tideorm(primary_key)]
    id: i64,
    body: String,
    deleted_at: Option<DateTime<Utc>>,
}

#[tideorm::model(table = "asserted_tags")]
struct Tag {
    #[tideorm(primary_key)]
    id: i64,
}

async fn notes() -> Database {
    memory_database(
        "CREATE TABLE asserted_notes(id INTEGER PRIMARY KEY, body TEXT NOT NULL, deleted_at TEXT);
         INSERT INTO asserted_notes VALUES (1, 'kept', NULL), (2, 'trashed', '2024-01-01T00:00:00+00:00');
         CREATE TABLE asserted_tags(id INTEGER PRIMARY KEY);
         INSERT INTO asserted_tags VALUES (1)",
    )
    .await
}

/// The message `assertion` panics with.
async fn panic_message(assertion: impl Future<Output = ()>) -> String {
    let payload = AssertUnwindSafe(assertion)
        .catch_unwind()
        .await
        .expect_err("the assertion should fail");
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|text| text.to_string()))
        .unwrap_or_default()
}

#[tokio::test]
async fn assertions_pass_when_the_rows_are_there() {
    let db = notes().await;
    db.scope(async {
        assert_database_has(Note::query().where_eq(Note::BODY, "kept")).await;
        assert_database_missing(Note::query().where_eq(Note::BODY, "trashed")).await;
        assert_database_count(Note::query().with_trashed(), 2).await;
        let kept = Note::find(1).await?.unwrap();
        assert_model_exists(&kept).await;
        let trashed = Note::query().only_trashed().first().await?.unwrap();
        assert_model_missing(&trashed).await;
        assert_soft_deleted(&trashed).await;
        assert_model_missing(&Note {
            id: 99,
            ..Default::default()
        })
        .await;

        // Inside a transaction they see its uncommitted rows.
        db.transaction(async |_| {
            Note::create(Note {
                id: 3,
                body: "draft".into(),
                deleted_at: None,
            })
            .await?;
            assert_database_has(Note::query().where_eq(Note::ID, 3)).await;
            Err::<(), _>(Error::query("roll back"))
        })
        .await
        .unwrap_err();
        assert_database_missing(Note::query().where_eq(Note::ID, 3)).await;
        Ok(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn a_failed_assertion_names_the_table_and_the_query() {
    let db = notes().await;
    let missing = panic_message(
        db.scope(async {
            assert_database_has(Note::query().where_eq(Note::BODY, "absent")).await;
            Ok(())
        })
        .map(|result: tideorm::Result<()>| result.unwrap()),
    )
    .await;
    assert!(
        missing.contains("assert_database_has")
            && missing.contains("asserted_notes")
            && missing.contains("absent")
            && missing.contains("found none"),
        "{missing}"
    );

    let counted = panic_message(
        db.scope(async {
            assert_database_count(Note::query(), 5).await;
            Ok(())
        })
        .map(|result: tideorm::Result<()>| result.unwrap()),
    )
    .await;
    assert!(
        counted.contains("expected 5 rows") && counted.contains("found 1"),
        "{counted}"
    );

    let tag = db.scope(Tag::find(1)).await.unwrap().unwrap();
    let not_soft = panic_message(
        db.scope(async move {
            assert_soft_deleted(&tag).await;
            Ok(())
        })
        .map(|result: tideorm::Result<()>| result.unwrap()),
    )
    .await;
    assert!(not_soft.contains("has no soft delete"), "{not_soft}");

    let broken = panic_message(
        db.scope(async {
            assert_database_has(Note::query().where_raw("no_such_column = 1")).await;
            Ok(())
        })
        .map(|result: tideorm::Result<()>| result.unwrap()),
    )
    .await;
    assert!(
        broken.contains("failed"),
        "a read that fails panics with its error: {broken}"
    );
}

/// Run `assertion` on `db`, which must fail with a message holding `what`.
async fn fails(db: &Database, what: &str, assertion: impl Future<Output = ()>) {
    let message = panic_message(
        db.scope(async {
            assertion.await;
            Ok(())
        })
        .map(|result: tideorm::Result<()>| result.unwrap()),
    )
    .await;
    assert!(message.contains(what), "{what}: {message}");
}

/// Each assertion fails when its rows say otherwise: none of them passes
/// whatever it is given.
#[tokio::test]
async fn every_assertion_fails_when_the_rows_say_otherwise() {
    let db = notes().await;
    let kept = db.scope(Note::find(1)).await.unwrap().unwrap();
    let trashed = db
        .scope(Note::query().only_trashed().first())
        .await
        .unwrap()
        .unwrap();
    let kept_body = || Note::query().where_eq(Note::BODY, "kept");
    fails(
        &db,
        "assert_database_missing",
        assert_database_missing(kept_body()),
    )
    .await;
    fails(&db, "assert_model_exists", assert_model_exists(&trashed)).await;
    fails(&db, "assert_model_missing", assert_model_missing(&kept)).await;
    fails(&db, "in the trash", assert_soft_deleted(&kept)).await;
}
