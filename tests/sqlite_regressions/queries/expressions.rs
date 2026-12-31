//! Filters and orderings by a value computed from the row's columns.

use crate::fixtures::memory_database;
use rust_decimal::Decimal;
use tideorm::prelude::*;

#[tideorm::model(table = "expression_purchases")]
struct Purchase {
    #[tideorm(primary_key)]
    id: i64,
    parent_id: Option<i64>,
    price: Decimal,
    quantity: i64,
    paid: Option<Decimal>,
    status: String,
}

const PURCHASES: &str = "CREATE TABLE expression_purchases(id INTEGER PRIMARY KEY, \
         parent_id INTEGER, price REAL NOT NULL, quantity INTEGER NOT NULL, paid REAL, \
         status TEXT NOT NULL); \
     INSERT INTO expression_purchases VALUES \
         (1, NULL, 2.5, 4, 10, 'open'), \
         (2, 1, 1.25, 2, NULL, 'urgent'), \
         (3, 1, 100, 1, 40, 'closed'), \
         (4, 2, 3, 3, 8.5, 'open')";

/// What is left to pay: 0, 2.5, 60 and 0.5.
fn owed() -> Expression {
    Purchase::PRICE * Purchase::QUANTITY - Purchase::PAID.coalesce(0)
}

async fn ids(query: QueryBuilder<Purchase>) -> Vec<i64> {
    let purchases = query.get().await.unwrap();
    purchases.into_iter().map(|purchase| purchase.id).collect()
}

#[tokio::test]
async fn computed_values_filter_and_order_rows() {
    let db = memory_database(PURCHASES).await;
    let purchases = || Purchase::query_with(&db);

    let unpaid = purchases().where_col(owed().gt(0)).order_desc(owed());
    assert_eq!(ids(unpaid.clone()).await, [3, 2, 4]);
    let page = unpaid.paginate(1, 2).await.unwrap();
    assert_eq!((page.items.len(), page.total), (2, 3));

    let above_half = purchases().where_col(owed().gt(Decimal::new(5, 1)));
    assert_eq!(ids(above_half.order_asc("id")).await, [2, 3]);
    let either = purchases()
        .where_eq("id", 1)
        .or_where_col(owed().lt(1))
        .or_where_col(owed().gt(50));
    assert_eq!(ids(either).await, [1]);

    let rank = Expression::when(|purchase| purchase.where_eq(Purchase::STATUS, "urgent"), 0)
        .when(|purchase| purchase.where_eq(Purchase::STATUS, "open"), 1)
        .otherwise(2);
    let ranked = purchases().order_asc(rank).order_asc(Purchase::ID);
    assert_eq!(ids(ranked).await, [2, 1, 4, 3]);

    let doubled = purchases().order_nulls_last(Purchase::PAID * 2, Order::Desc);
    assert_eq!(ids(doubled).await, [3, 1, 4, 2]);
}

/// The model's columns are the closure's rows in a `where_has` over the same
/// table, and its own table's beside a joined copy of it.
#[tokio::test]
async fn computed_values_read_the_right_copy_of_a_table() {
    let db = memory_database(PURCHASES).await;
    let total = || Purchase::PRICE * Purchase::QUANTITY;

    let with_large_child =
        Purchase::query_with(&db)
            .where_has::<Purchase>("parent_id", "id", |child| child.where_col(total().gt(50)));
    assert_eq!(ids(with_large_child).await, [1]);

    let below_parent = Purchase::query_with(&db)
        .inner_join_as(
            "expression_purchases",
            "parent",
            "expression_purchases.parent_id",
            "parent.id",
        )
        .where_col(total().lt(Expression::column("parent.price") * 2));
    assert_eq!(ids(below_parent).await, [2]);
}

#[tokio::test]
async fn a_delete_needs_an_expression_that_can_exclude_a_row() {
    let db = memory_database(PURCHASES).await;
    let always = Expression::when(
        |purchase| purchase.where_not_in(Purchase::ID, Vec::<i64>::new()),
        1,
    );
    for condition in [
        Expression::column(Purchase::ID).eq(Purchase::ID),
        always.otherwise(0).eq(1),
    ] {
        let error = Purchase::query_with(&db)
            .where_col(condition)
            .delete()
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("bulk mutations are blocked"),
            "{error}"
        );
    }
    let deleted = Purchase::query_with(&db)
        .where_col((Purchase::QUANTITY * 2).gte(8))
        .delete()
        .await
        .unwrap();
    assert_eq!(deleted, 1);
    assert_eq!(
        ids(Purchase::query_with(&db).order_asc("id")).await,
        [2, 3, 4]
    );
}
