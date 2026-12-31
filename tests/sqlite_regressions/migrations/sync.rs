//! What additive schema sync adds to an existing SQLite table.

use tideorm::prelude::*;
use tideorm::sync::{ColumnDef, ModelSchema, SyncMode, SyncRegistry, sync_database_with};

/// SQLite adds a `NOT NULL` column without a default, or one whose default is
/// the current time, only to an empty table. Sync keeps both there, where it
/// added the first as nullable and the second without its default; to a table
/// with rows it still adds the nullable column without that default.
#[tokio::test]
async fn sqlite_sync_keeps_what_an_empty_table_can_take() {
    let db = crate::fixtures::memory_database(
        "CREATE TABLE sync_empty (id INTEGER PRIMARY KEY); \
         CREATE TABLE sync_filled (id INTEGER PRIMARY KEY); \
         INSERT INTO sync_filled (id) VALUES (1)",
    )
    .await;
    let schema = |table: &str| {
        ModelSchema::new(table)
            .column(ColumnDef::new("id", ColumnType::BigInteger).primary_key())
            .column(ColumnDef::new("stamped", ColumnType::Text).default("CURRENT_TIMESTAMP"))
    };
    SyncRegistry::clear();
    SyncRegistry::register_schema(
        schema("sync_empty").column(ColumnDef::new("code", ColumnType::Text).not_null()),
    );
    SyncRegistry::register_schema(schema("sync_filled"));
    let result = sync_database_with(&db, SyncMode::Additive).await;
    SyncRegistry::clear();
    result.unwrap();

    let column = async |table: &str, name: &str| {
        let columns = db.catalog().columns(table).await.unwrap();
        columns
            .into_iter()
            .find(|column| column.name == name)
            .unwrap()
    };
    assert!(!column("sync_empty", "code").await.nullable);
    assert!(column("sync_empty", "stamped").await.default.is_some());
    assert!(column("sync_filled", "stamped").await.default.is_none());
}

/// `Recreate` drops with SQLite's foreign keys off, so a table sync was not
/// given keeps the rows pointing at a recreated one, which `ON DELETE CASCADE`
/// deleted. A private database has no second connection, so its one does, and
/// enforces them again afterwards.
#[tokio::test]
async fn force_sync_keeps_the_rows_of_unregistered_tables() {
    for url in ["sqlite::memory:", "sqlite::memory:?cache=private"] {
        let db = Database::builder()
            .url(url)
            .max_connections(1)
            .build()
            .await
            .unwrap();
        db.exec_raw(
            "CREATE TABLE sync_parent (id INTEGER PRIMARY KEY); \
             CREATE TABLE sync_child (parent_id INTEGER REFERENCES sync_parent (id) ON DELETE CASCADE); \
             INSERT INTO sync_parent VALUES (1); \
             INSERT INTO sync_child VALUES (1)",
        )
        .await
        .unwrap();
        SyncRegistry::clear();
        SyncRegistry::register_schema(
            ModelSchema::new("sync_parent")
                .column(ColumnDef::new("id", ColumnType::BigInteger).primary_key()),
        );
        let result = sync_database_with(&db, SyncMode::Recreate).await;
        SyncRegistry::clear();
        result.unwrap();

        assert_eq!(
            crate::fixtures::row_count(&db, "sync_child").await,
            1,
            "{url}"
        );
        assert!(
            db.exec_raw("INSERT INTO sync_child VALUES (99)")
                .await
                .is_err(),
            "foreign keys are enforced again: {url}"
        );
    }
}
