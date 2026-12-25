//! A partial unique index a migration declares keeps only the rows its
//! predicate holds for unique.

use tideorm::prelude::*;

struct Accounts;

#[tideorm::async_trait::async_trait]
impl Migration for Accounts {
    fn version(&self) -> &str {
        "001"
    }
    fn name(&self) -> &str {
        "accounts"
    }
    async fn up(&self, schema: &mut Schema) -> tideorm::Result<()> {
        schema
            .create_table("accounts", |t| {
                t.id();
                t.string("email").not_null();
                t.soft_deletes();
                t.index(&["email"]);
                t.unique_index_where(&["email"], "deleted_at IS NULL");
            })
            .await
    }
    async fn down(&self, schema: &mut Schema) -> tideorm::Result<()> {
        schema.drop_table("accounts").await
    }
}

#[tokio::test]
async fn a_partial_unique_index_refuses_duplicates_only_where_its_predicate_holds() {
    let db = crate::fixtures::memory_database("").await;
    Migrator::new()
        .database(&db)
        .add(Accounts)
        .run()
        .await
        .map_err(|failure| failure.error)
        .unwrap();

    // The full index and the partial one on the same column both exist.
    let indexes = db
        .query_raw_json(
            "SELECT name FROM sqlite_master WHERE type = 'index' AND tbl_name = 'accounts' \
             ORDER BY name",
        )
        .await
        .unwrap();
    let names: Vec<&str> = indexes
        .iter()
        .map(|row| row["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["idx_accounts_email", "idx_accounts_email_unique_partial"]
    );

    // Deleted rows share the address with each other and with a live one.
    db.exec_raw(
        "INSERT INTO accounts (email, deleted_at) VALUES \
         ('a@example.com', '2026-01-01'), ('a@example.com', '2026-02-01'), \
         ('a@example.com', NULL)",
    )
    .await
    .unwrap();
    let second_live = db
        .exec_raw("INSERT INTO accounts (email) VALUES ('a@example.com')")
        .await;
    assert!(second_live.is_err(), "two live rows share the address");
    db.exec_raw("INSERT INTO accounts (email) VALUES ('b@example.com')")
        .await
        .unwrap();

    let count = db
        .query_raw_json("SELECT COUNT(*) AS n FROM accounts")
        .await
        .unwrap();
    assert_eq!(count[0]["n"], 4);
}
