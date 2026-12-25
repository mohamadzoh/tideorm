//! `transaction_only` models: their rows are written only inside a transaction.

use crate::fixtures::{Post, global_memory_database, memory_database};
use tideorm::prelude::*;

#[tideorm::model(table = "wallet_entries", transaction_only)]
struct WalletEntry {
    #[tideorm(primary_key)]
    id: i64,
    amount: i64,
}

const SCHEMA: &str = "CREATE TABLE wallet_entries(id INTEGER PRIMARY KEY, amount INTEGER NOT NULL); \
     INSERT INTO wallet_entries VALUES(1,100)";

fn entry(id: i64, amount: i64) -> WalletEntry {
    WalletEntry { id, amount }
}

fn assert_refused<T: std::fmt::Debug>(what: &str, outcome: tideorm::Result<T>) {
    let message = outcome.expect_err(what).to_string();
    assert!(
        message.contains("wallet_entries is transaction_only"),
        "{what}: {message}"
    );
}

/// The one row is still the one inserted.
async fn assert_untouched(db: &Database) {
    let rows = WalletEntry::query_with(db).get().await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].amount, 100);
}

/// Every kind of write of the model's rows, on the ambient connection.
async fn every_write() -> Vec<(&'static str, tideorm::Result<u64>)> {
    let stored = WalletEntry::find(1).await.unwrap().unwrap();
    let mut edited = stored.clone();
    edited.amount = 70;
    vec![
        ("create", WalletEntry::create(entry(2, 5)).await.map(|_| 1)),
        (
            "insert_all",
            WalletEntry::insert_all(vec![entry(3, 5), entry(4, 5)])
                .await
                .map(|rows| rows.len() as u64),
        ),
        (
            "first_or_create",
            WalletEntry::query()
                .where_eq("id", 5)
                .first_or_create(entry(5, 5))
                .await
                .map(|_| 1),
        ),
        (
            "upsert",
            WalletEntry::on_conflict("id")
                .update_columns("amount")
                .insert(entry(1, 90))
                .await
                .map(|_| 1),
        ),
        ("update", edited.update().await.map(|_| 1)),
        ("increment", stored.increment("amount", 1).await.map(|_| 1)),
        (
            "update_all",
            WalletEntry::update_all()
                .set("amount", 0)
                .where_eq("id", 1)
                .execute()
                .await,
        ),
        (
            "query delete",
            WalletEntry::query().where_eq("id", 1).delete().await,
        ),
        ("delete", stored.delete().await),
    ]
}

#[tokio::test]
async fn every_write_of_a_transaction_only_row_outside_a_transaction_is_refused() {
    let db = memory_database(SCHEMA).await;
    db.scope(async {
        for (what, outcome) in every_write().await {
            assert_refused(what, outcome);
        }
        // An update with nothing changed writes nothing, so it runs.
        let stored = WalletEntry::find(1).await?.unwrap();
        assert_eq!(stored.update().await?.amount, 100);
        Ok(())
    })
    .await
    .unwrap();
    assert_untouched(&db).await;
}

#[tokio::test]
async fn every_write_of_a_transaction_only_row_runs_inside_a_transaction() {
    let db = memory_database(SCHEMA).await;
    db.transaction(async |_| {
        for (what, outcome) in every_write().await {
            outcome.unwrap_or_else(|error| panic!("{what}: {error}"));
        }
        Ok(())
    })
    .await
    .unwrap();
    // Rows 2 to 5 were inserted, and row 1 deleted.
    assert_eq!(WalletEntry::query_with(&db).count().await.unwrap(), 4);
}

/// A task spawned inside a transaction writes on the global database,
/// outside the transaction, and a handle on another database's pool writes
/// outside it too: both are refused instead of committing on their own.
#[tokio::test]
async fn a_write_running_beside_the_enclosing_transaction_is_refused() {
    let db = global_memory_database(SCHEMA).await;
    let other = memory_database(SCHEMA).await;
    let outcome = db
        .transaction(async |_| {
            let spawned = tokio::spawn(async { WalletEntry::create(entry(2, 5)).await });
            assert_refused("spawned create", spawned.await.unwrap());
            assert_refused(
                "create on another database",
                other.scope(WalletEntry::create(entry(2, 5))).await,
            );
            WalletEntry::create(entry(3, 5)).await
        })
        .await;
    assert_eq!(outcome.unwrap().id, 3);
    assert_eq!(WalletEntry::query_with(&db).count().await.unwrap(), 2);
    assert_untouched(&other).await;
    Database::reset_global();
}

#[tideorm::model(table = "wallet_links", transaction_only)]
struct WalletLink {
    #[tideorm(primary_key)]
    id: i64,
    owner_id: i64,
    related_id: i64,
}

/// Attaching and syncing write pivot rows, so a `transaction_only` pivot
/// needs a transaction there too, though `attach_many` and `sync` open one
/// of their own.
#[tokio::test]
async fn pivot_writes_of_a_transaction_only_pivot_need_a_transaction() {
    let db = memory_database(
        "CREATE TABLE wallet_links(id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, \
         related_id INTEGER NOT NULL, UNIQUE(owner_id, related_id))",
    )
    .await;
    let relation = HasManyThrough::<Post, WalletLink>::new(
        "owner_id",
        "related_id",
        "id",
        "id",
        "wallet_links",
    )
    .with_parent_pk(1, false);
    db.scope(async {
        for (what, outcome) in [
            ("attach", relation.attach(10).await),
            ("attach_many", relation.attach_many([11, 12]).await),
            ("sync", relation.sync([13]).await),
        ] {
            let message = outcome.expect_err(what).to_string();
            assert!(
                message.contains("wallet_links is transaction_only"),
                "{what}: {message}"
            );
        }
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(WalletLink::query_with(&db).count().await.unwrap(), 0);

    db.transaction(async |_| {
        relation.attach(10).await?;
        relation.attach_many([11, 12]).await?;
        relation.sync([12, 13]).await
    })
    .await
    .unwrap();
    let mut linked: Vec<i64> = WalletLink::query_with(&db)
        .pluck("related_id")
        .await
        .unwrap();
    linked.sort();
    assert_eq!(linked, [12, 13]);
}
