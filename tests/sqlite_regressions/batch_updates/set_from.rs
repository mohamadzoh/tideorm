//! `set_from` writes a value computed from the row as it was before the
//! update, and only one the model can read back.

use crate::fixtures::memory_database;
use rust_decimal::Decimal;
use tideorm::prelude::*;

#[tideorm::model(table = "set_from_counters")]
struct Counter {
    #[tideorm(primary_key)]
    id: i64,
    current: i32,
    incoming: i32,
    previous: Option<i32>,
    ratio: Decimal,
    name: String,
    nickname: Option<String>,
}

const COUNTERS: &str = "CREATE TABLE set_from_counters(id INTEGER PRIMARY KEY, \
         current INTEGER NOT NULL, incoming INTEGER NOT NULL, previous INTEGER, \
         ratio REAL NOT NULL, name TEXT NOT NULL, nickname TEXT); \
     INSERT INTO set_from_counters VALUES \
         (1, 10, 5, 7, 2.5, 'first', NULL), \
         (2, 2000000000, 1, NULL, 0.5, 'second', 'deux')";

fn update(db: &Database, id: i64) -> BatchUpdateBuilder<Counter> {
    Counter::query_with(db)
        .where_eq(Counter::ID, id)
        .update_all()
}

async fn stored(db: &Database, id: i64) -> Counter {
    Counter::find_with(id, db).await.unwrap().unwrap()
}

#[tokio::test]
async fn every_expression_reads_the_row_as_it_was() {
    let db = memory_database(COUNTERS).await;
    let updated = update(&db, 1)
        .set_from(Counter::PREVIOUS, Counter::CURRENT)
        .set_from(Counter::CURRENT, Counter::CURRENT + Counter::INCOMING)
        .set(Counter::INCOMING, 0)
        .set_from(Counter::RATIO, Counter::RATIO * Counter::CURRENT)
        .set_from(Counter::NICKNAME, Counter::NICKNAME.coalesce(Counter::NAME))
        .execute_returning()
        .await
        .unwrap();
    let row = &updated[0];
    assert_eq!((row.previous, row.current, row.incoming), (Some(10), 15, 0));
    assert_eq!(row.ratio, Decimal::from(25));
    assert_eq!(row.nickname.as_deref(), Some("first"));

    // Two columns trade values.
    let swapped = Counter::query_with(&db)
        .where_gt(Counter::ID, 0)
        .update_all()
        .set_from(Counter::CURRENT, Counter::INCOMING)
        .set_from(Counter::INCOMING, Counter::CURRENT)
        .limit(1)
        .execute()
        .await
        .unwrap();
    assert_eq!(swapped, 1);
    let row = stored(&db, 1).await;
    assert_eq!((row.current, row.incoming), (0, 15));
}

#[tokio::test]
async fn a_case_writes_null_where_no_arm_holds() {
    let db = memory_database(COUNTERS).await;
    let kept = Expression::when(|row| row.where_gt(Counter::CURRENT, 100), Counter::INCOMING);
    Counter::query_with(&db)
        .where_gt(Counter::ID, 0)
        .update_all()
        .set_from(Counter::PREVIOUS, kept)
        .execute()
        .await
        .unwrap();
    assert_eq!(stored(&db, 1).await.previous, None);
    assert_eq!(stored(&db, 2).await.previous, Some(1));
}

#[tokio::test]
async fn a_value_the_column_cannot_hold_changes_no_row() {
    let db = memory_database(COUNTERS).await;
    let whole = "computed from integers only";
    for (refused, reason) in [
        (update(&db, 1).set_from("current", Counter::RATIO), whole),
        (
            update(&db, 1).set_from("current", Counter::INCOMING * 1.5),
            whole,
        ),
        (
            update(&db, 1).set_from("current", Counter::NAME),
            "does not hold the type of value",
        ),
        (
            update(&db, 1).set_from("current", Expression::value("ten")),
            "integer range",
        ),
        (
            update(&db, 1).set_from("current", Counter::INCOMING * f64::NAN),
            "NaN",
        ),
        // Past what an `i32` field reads back.
        (
            Counter::query_with(&db)
                .where_gt("id", 0)
                .update_all()
                .set_from("current", Counter::CURRENT * 2),
            "overflow",
        ),
    ] {
        let error = refused.execute().await.unwrap_err();
        assert!(error.to_string().contains(reason), "{reason}: {error}");
    }
    assert_eq!(stored(&db, 1).await.current, 10);
}
