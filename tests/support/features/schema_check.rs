//! `Database::check_schema_for` on every backend.

use super::super::backend;
use tideorm::migration::Schema;
use tideorm::prelude::*;

#[tideorm::model(table = "schema_check_users")]
struct User {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    nickname: String,
}

#[tideorm::model(table = "schema_check_names", read_only)]
struct Name {
    #[tideorm(primary_key)]
    id: i64,
}

#[tideorm::model(table = "schema_check_absent")]
struct Absent {
    #[tideorm(primary_key)]
    id: i64,
}

#[tokio::test]
async fn the_check_names_what_is_missing() {
    if !backend::connect().await {
        return;
    }
    Database::execute("DROP VIEW IF EXISTS schema_check_names")
        .await
        .expect("drop view");
    let mut schema = Schema::new(backend::DATABASE_TYPE);
    schema
        .drop_table_if_exists("schema_check_users")
        .await
        .expect("drop");
    schema
        .create_table("schema_check_users", |t| {
            t.id();
        })
        .await
        .expect("create");
    Database::execute("CREATE VIEW schema_check_names AS SELECT id FROM schema_check_users")
        .await
        .expect("view");
    let db = tideorm::require_db().expect("connected");

    db.check_schema_for::<Name>().await.expect("a view counts");
    let message = db
        .check_schema_for::<(User, Name, Absent)>()
        .await
        .expect_err("missing")
        .to_string();
    assert!(
        message.contains(
            "table \"schema_check_absent\" (Absent); \
             column \"schema_check_users\".\"nickname\" (User)"
        ),
        "{message}"
    );
    db.transaction(async |_| db.check_schema_for::<Name>().await)
        .await
        .expect("in a transaction");
}
