//! `append_only` models: their rows are inserted, never updated or deleted.

use crate::fixtures::memory_database;
use tideorm::model::NestedSaveBuilder;
use tideorm::prelude::*;

#[tideorm::model(table = "ledger_entries", append_only)]
struct LedgerEntry {
    #[tideorm(primary_key)]
    id: i64,
    amount: i64,
}

#[tokio::test]
async fn every_update_and_delete_of_an_append_only_row_is_refused() {
    let db = memory_database(
        "CREATE TABLE ledger_entries(id INTEGER PRIMARY KEY, amount INTEGER NOT NULL)",
    )
    .await;
    db.scope(async {
        let entry = LedgerEntry::create(LedgerEntry { id: 1, amount: 100 })
            .await
            .unwrap();
        let refused = |what: &str, outcome: tideorm::Result<u64>| {
            let message = outcome.expect_err(what).to_string();
            assert!(
                message.contains("ledger_entries is append_only"),
                "{what}: {message}"
            );
        };

        let mut edited = entry.clone();
        edited.amount = 70;
        refused("update", edited.update().await.map(|_| 0));
        refused("delete", entry.clone().delete().await);
        refused("increment", entry.increment("amount", 1).await.map(|_| 0));
        refused(
            "query delete",
            LedgerEntry::query().where_eq("id", 1).delete().await,
        );
        refused(
            "update_all",
            LedgerEntry::update_all()
                .set("amount", 0)
                .where_eq("id", 1)
                .execute()
                .await,
        );
        refused(
            "updating upsert",
            LedgerEntry::on_conflict("id")
                .update_columns("amount")
                .insert(LedgerEntry { id: 1, amount: 5 })
                .await
                .map(|_| 0),
        );

        // An upsert that keeps the stored row changes nothing, so it runs.
        let kept = LedgerEntry::on_conflict("id")
            .do_nothing()
            .insert(LedgerEntry { id: 1, amount: 5 })
            .await
            .unwrap();
        assert_eq!(kept.amount, 100);
        // An update with nothing changed writes nothing either.
        assert_eq!(entry.clone().update().await.unwrap().amount, 100);
        assert_eq!(LedgerEntry::count().await.unwrap(), 1);
        Ok(())
    })
    .await
    .unwrap();
}

const SCHEMA: &str = "CREATE TABLE ledger_entries(id INTEGER PRIMARY KEY, amount INTEGER NOT NULL); \
     INSERT INTO ledger_entries VALUES(1,100)";

/// The error an append-only refusal carries.
fn assert_refused<T: std::fmt::Debug>(outcome: tideorm::Result<T>) {
    let message = outcome.unwrap_err().to_string();
    assert!(
        message.contains("ledger_entries is append_only"),
        "{message}"
    );
}

/// The one row is still the one inserted.
async fn assert_untouched(db: &Database) {
    let rows = LedgerEntry::query_with(db).get().await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].amount, 100);
}

/// A flush neither updates nor deletes an append-only row.
#[cfg(feature = "entity-manager")]
#[tokio::test]
async fn an_entity_manager_flush_refuses_to_change_an_append_only_row() {
    use std::sync::Arc;
    use tideorm::entity_manager::EntityManager;

    let db = memory_database(SCHEMA).await;
    for remove in [false, true] {
        let manager = EntityManager::new(Arc::new(db.clone()));
        let entry = manager
            .find_managed::<LedgerEntry>(1)
            .await
            .unwrap()
            .unwrap();
        if remove {
            manager.remove(&entry);
        } else {
            entry.edit(|entry| entry.amount = 70);
        }
        assert_refused(manager.flush().await);
        assert_untouched(&db).await;
    }
}

#[tideorm::model(table = "ledger_books")]
struct Book {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    name: String,
}

#[tideorm::model(table = "ledger_lines", append_only)]
struct Line {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    book_id: i64,
    amount: i64,
}

/// A nested save refuses an edited append-only child and rolls its parent back.
#[tokio::test]
async fn a_nested_save_refuses_to_update_an_append_only_row() {
    let db = memory_database(
        "CREATE TABLE ledger_books(id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL); \
         CREATE TABLE ledger_lines(id INTEGER PRIMARY KEY, book_id INTEGER NOT NULL, \
         amount INTEGER NOT NULL); \
         INSERT INTO ledger_lines VALUES(1,0,100)",
    )
    .await;
    db.scope(async {
        let mut line = Line::find(1).await?.unwrap();
        line.amount = 70;
        let book = Book {
            id: 0,
            name: "rolled back".into(),
        };
        let message = NestedSaveBuilder::new(book)
            .with_one(line, "book_id")
            .save()
            .await
            .unwrap_err()
            .to_string();
        assert!(message.contains("ledger_lines is append_only"), "{message}");
        assert_eq!(Book::count().await?, 0);
        assert_eq!(Line::find(1).await?.unwrap().amount, 100);
        Ok(())
    })
    .await
    .unwrap();
}

/// `execute_returning()` is refused like `execute()`.
#[tokio::test]
async fn update_all_returning_is_refused_on_an_append_only_model() {
    let db = memory_database(SCHEMA).await;
    db.scope(async {
        assert_refused(
            LedgerEntry::update_all()
                .set("amount", 0)
                .where_eq("id", 1)
                .execute_returning()
                .await,
        );
        Ok(())
    })
    .await
    .unwrap();
    assert_untouched(&db).await;
}

/// Inserting paths, `insert_all` and `first_or_create`, still work.
#[tokio::test]
async fn an_append_only_model_still_takes_new_rows() {
    let db = memory_database(SCHEMA).await;
    db.scope(async {
        let entry = |id| LedgerEntry { id, amount: 5 };
        LedgerEntry::insert_all(vec![entry(2), entry(3)]).await?;
        for created in [true, false] {
            let outcome = LedgerEntry::query()
                .where_eq("id", 4)
                .first_or_create(entry(4))
                .await?;
            assert_eq!(outcome.was_created(), created);
        }
        assert_eq!(LedgerEntry::count().await?, 4);
        Ok(())
    })
    .await
    .unwrap();
}

/// `save()` of a new row whose key the model sets inserts it.
#[tokio::test]
async fn save_inserts_a_new_append_only_row_with_a_key_of_its_own() {
    let db = memory_database(SCHEMA).await;
    db.scope(async {
        LedgerEntry { id: 2, amount: 5 }.save().await?;
        assert_eq!(LedgerEntry::count().await?, 2);
        Ok(())
    })
    .await
    .unwrap();
}

#[tideorm::model(table = "ledger_entries", append_only)]
struct HookedEntry {
    #[tideorm(primary_key)]
    id: i64,
    amount: i64,
}

static BEFORE_DELETE_RAN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

impl Callbacks for HookedEntry {
    fn before_delete(&self) -> tideorm::Result<()> {
        BEFORE_DELETE_RAN.store(true, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }
}

/// A refused delete runs no `before_delete`: a hook that removes a file
/// would act on a delete that never happens.
#[tokio::test]
async fn a_refused_delete_runs_no_before_delete_hook() {
    let db = memory_database(SCHEMA).await;
    let entry = HookedEntry { id: 1, amount: 100 };
    let refused = db.scope(entry.delete()).await.unwrap_err();
    assert!(refused.to_string().contains("is append_only"), "{refused}");
    assert!(!BEFORE_DELETE_RAN.load(std::sync::atomic::Ordering::SeqCst));
}

/// `do_nothing()` sends no `UPDATE`, so a table whose trigger refuses every
/// update still takes it, and the kept row comes back.
#[tokio::test]
async fn do_nothing_runs_on_a_table_that_refuses_updates() {
    let db = memory_database(&format!(
        "{SCHEMA}; CREATE TRIGGER no_updates BEFORE UPDATE ON ledger_entries \
         BEGIN SELECT RAISE(ABORT, 'ledger rows are never updated'); END"
    ))
    .await;
    let kept = db
        .scope(
            LedgerEntry::on_conflict("id")
                .do_nothing()
                .insert(LedgerEntry { id: 1, amount: 5 }),
        )
        .await
        .unwrap();
    assert_eq!(kept.amount, 100);
    let added = db
        .scope(
            LedgerEntry::on_conflict("id")
                .do_nothing()
                .insert(LedgerEntry { id: 2, amount: 5 }),
        )
        .await
        .unwrap();
    assert_eq!(added.amount, 5);
}
