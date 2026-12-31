//! `Database::check_schema_for`: what the database lacks, without syncing.

#[tideorm::model(table = "check_users")]
struct CheckUser {
    #[tideorm(primary_key)]
    id: i64,
    nickname: String,
    #[tideorm(skip)]
    cached: Option<String>,
}

/// A second model of the same table.
#[tideorm::model(table = "check_users")]
struct CheckContact {
    #[tideorm(primary_key)]
    id: i64,
    email: String,
}

#[tideorm::model(table = "check_invoices")]
struct CheckInvoice {
    #[tideorm(primary_key)]
    id: i64,
}

#[tideorm::model(table = "check_names", read_only)]
struct CheckName {
    #[tideorm(primary_key)]
    id: i64,
    nickname: String,
}

#[tokio::test]
async fn everything_missing_is_named_and_nothing_is_changed() {
    let db =
        crate::fixtures::memory_database("CREATE TABLE check_users (ID INTEGER PRIMARY KEY)").await;

    let error = db
        .check_schema_for::<(CheckUser, CheckContact, CheckInvoice, CheckName)>()
        .await
        .unwrap_err();
    assert!(matches!(error, tideorm::Error::Configuration { .. }));
    let message = error.to_string();
    assert!(
        message.contains(
            "the database lacks what the models read: table \"check_invoices\" (CheckInvoice); \
             table \"check_names\" (CheckName); column \"check_users\".\"email\" (CheckContact); \
             column \"check_users\".\"nickname\" (CheckUser)"
        ),
        "{message}"
    );
    assert_eq!(db.catalog().tables().await.unwrap(), ["check_users"]);

    // A transaction sees what it created; a view counts, and so does a
    // column whose case differs.
    db.transaction(async |_| {
        db.exec_raw(
            "ALTER TABLE check_users ADD COLUMN Nickname TEXT; \
             ALTER TABLE check_users ADD COLUMN email TEXT; \
             CREATE TABLE check_invoices (id INTEGER PRIMARY KEY); \
             CREATE VIEW check_names AS SELECT id, nickname FROM check_users",
        )
        .await?;
        db.check_schema_for::<(CheckUser, CheckContact, CheckInvoice, CheckName)>()
            .await
    })
    .await
    .unwrap();
}
