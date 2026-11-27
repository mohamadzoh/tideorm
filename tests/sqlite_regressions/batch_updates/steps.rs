//! `increment` and `decrement` take an integer, a float or a `Decimal`: a
//! fraction steps a decimal or float column, and an integer column refuses
//! one before any row changes.

use crate::fixtures::{MoneyRow, memory_database};
use rust_decimal::Decimal;
use tideorm::prelude::*;

const MONEY: &str = "CREATE TABLE resume_decimals(id INTEGER PRIMARY KEY, amount REAL, marker INTEGER); \
     INSERT INTO resume_decimals VALUES(1, 10, 5)";

async fn stored(db: &Database) -> (Option<Decimal>, i64) {
    let row = MoneyRow::find_with(1, db).await.unwrap().unwrap();
    (row.amount, row.marker)
}

#[tokio::test]
async fn fractions_step_a_decimal_column_and_whole_ones_an_integer_column() {
    let db = memory_database(MONEY).await;
    MoneyRow::query_with(&db)
        .where_eq(MoneyRow::ID, 1)
        .update_all()
        .decrement(MoneyRow::AMOUNT, Decimal::new(225, 2))
        .increment(MoneyRow::MARKER, Decimal::new(20, 1))
        .execute()
        .await
        .unwrap();
    MoneyRow::query_with(&db)
        .where_eq(MoneyRow::ID, 1)
        .update_all()
        .increment(MoneyRow::AMOUNT, 0.5)
        .decrement(MoneyRow::MARKER, 3.0)
        .execute()
        .await
        .unwrap();
    assert_eq!(stored(&db).await, (Some(Decimal::new(825, 2)), 4));
}

#[tokio::test]
async fn amounts_a_column_cannot_take_are_refused_before_any_row_changes() {
    let db = memory_database(MONEY).await;
    let refused: [(&str, DbValue, &str); 5] = [
        ("marker", 0.5.into(), "whole amount"),
        ("marker", Decimal::new(5, 1).into(), "whole amount"),
        ("marker", u64::MAX.into(), "64-bit amount"),
        ("amount", f64::NAN.into(), "finite amount"),
        ("amount", "1".into(), "an integer, a float or a Decimal"),
    ];
    for (field, amount, reason) in refused {
        // Another column's valid assignment is not written either.
        let other = if field == "marker" {
            "amount"
        } else {
            "marker"
        };
        let error = MoneyRow::query_with(&db)
            .where_eq(MoneyRow::ID, 1)
            .update_all()
            .set(other, 1)
            .increment(field, amount)
            .execute()
            .await
            .unwrap_err();
        assert!(error.to_string().contains(reason), "{field}: {error}");
        assert_eq!(stored(&db).await, (Some(Decimal::TEN), 5));
    }
}
