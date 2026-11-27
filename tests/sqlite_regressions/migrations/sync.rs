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
