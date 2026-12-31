//! `set_from()`, and filters and orderings by a computed value, on every
//! backend.

use rust_decimal::Decimal;
use tideorm::migration::Schema;
use tideorm::prelude::*;

use super::super::backend;

#[tideorm::model(table = "feature_column_updates")]
struct Purchase {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    current: i64,
    incoming: i64,
    previous: Option<i64>,
    price: Decimal,
    paid: Option<Decimal>,
    status: String,
}

async fn purchase(price: Decimal, paid: Option<Decimal>, status: &str) -> i64 {
    let purchase = Purchase {
        id: 0,
        current: 10,
        incoming: 5,
        previous: None,
        price,
        paid,
        status: status.into(),
    };
    Purchase::create(purchase).await.unwrap().id
}

async fn ids(query: QueryBuilder<Purchase>) -> Vec<i64> {
    let purchases = query.get().await.unwrap();
    purchases.into_iter().map(|purchase| purchase.id).collect()
}

#[tokio::test]
async fn columns_compute_filters_orderings_and_updates() {
    if !backend::connect().await {
        return;
    }
    let mut schema = Schema::new(backend::DATABASE_TYPE);
    schema
        .drop_table_if_exists("feature_column_updates")
        .await
        .unwrap();
    schema
        .create_table("feature_column_updates", |t| {
            t.id();
            t.big_integer("current").not_null();
            t.big_integer("incoming").not_null();
            t.big_integer("previous");
            t.decimal_with("price", 12, 2).not_null();
            t.decimal_with("paid", 12, 2);
            t.string("status").not_null();
        })
        .await
        .unwrap();
    let cents = |cents| Decimal::new(cents, 2);
    let open = purchase(cents(250), Some(cents(2000)), "open").await;
    let urgent = purchase(cents(125), None, "urgent").await;
    let closed = purchase(cents(900), Some(cents(8950)), "closed").await;

    // Left to pay: 5, 12.50 and 0.50.
    let owed = || Purchase::PRICE * Purchase::CURRENT - Purchase::PAID.coalesce(0);
    let unpaid = Purchase::query().where_col(owed().gt(1)).order_desc(owed());
    assert_eq!(ids(unpaid).await, [urgent, open]);
    let exact = Purchase::query().where_col(owed().eq(cents(50)));
    assert_eq!(ids(exact).await, [closed]);

    let rank = Expression::when(|row| row.where_eq(Purchase::STATUS, "urgent"), 0)
        .when(|row| row.where_eq(Purchase::STATUS, "open"), 1)
        .otherwise(2);
    let ranked = Purchase::query().order_asc(rank);
    assert_eq!(ids(ranked).await, [urgent, open, closed]);

    // `previous` reads `current`, and `current` reads `incoming`, before
    // either changes.
    let updated = Purchase::update_all()
        .set_from(Purchase::CURRENT, Purchase::CURRENT + Purchase::INCOMING)
        .set(Purchase::INCOMING, 0)
        .set_from(Purchase::PREVIOUS, Purchase::CURRENT)
        .set_from(Purchase::PAID, Purchase::PRICE * Purchase::CURRENT)
        .set_from(
            Purchase::STATUS,
            Expression::when(
                |row| row.where_eq(Purchase::INCOMING, 5),
                Expression::value("moved"),
            )
            .otherwise(Purchase::STATUS),
        )
        .where_eq(Purchase::ID, open)
        .execute()
        .await
        .unwrap();
    assert_eq!(updated, 1);
    let row = Purchase::find(open).await.unwrap().unwrap();
    assert_eq!((row.previous, row.current, row.incoming), (Some(10), 15, 0));
    assert_eq!(
        (row.paid, row.status.as_str()),
        (Some(cents(2500)), "moved")
    );

    let swapped = Purchase::update_all()
        .set_from(Purchase::CURRENT, Purchase::INCOMING)
        .set_from(Purchase::INCOMING, Purchase::CURRENT)
        .where_eq(Purchase::ID, urgent)
        .execute()
        .await;
    match backend::DATABASE_TYPE {
        DatabaseType::MySQL | DatabaseType::MariaDB => {
            let error = swapped.unwrap_err().to_string();
            assert!(error.contains("current, incoming"), "{error}");
        }
        _ => {
            assert_eq!(swapped.unwrap(), 1);
            let row = Purchase::find(urgent).await.unwrap().unwrap();
            assert_eq!((row.current, row.incoming), (5, 10));
        }
    }
}
