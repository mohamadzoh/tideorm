//! `insert_if_absent()` on every backend.

use super::super::backend;
use tideorm::migration::{Schema, TableBuilder};
use tideorm::prelude::*;

#[tideorm::model(table = "insert_missing_orders")]
struct Purchase {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    number: Option<String>,
    reference: String,
}

#[tideorm::model(table = "insert_missing_lines")]
struct Line {
    #[tideorm(primary_key, auto_increment = false)]
    order_id: i64,
    #[tideorm(primary_key, auto_increment = false)]
    position: i64,
}

async fn fresh_table(name: &str, build: impl FnOnce(&mut TableBuilder)) {
    let mut schema = Schema::new(backend::DATABASE_TYPE);
    schema.drop_table_if_exists(name).await.expect("drop");
    schema.create_table(name, build).await.expect("create");
}

fn order(number: Option<&str>, reference: &str) -> Purchase {
    Purchase {
        id: 0,
        number: number.map(str::to_string),
        reference: reference.into(),
    }
}

async fn insert(row: Purchase) -> tideorm::Result<Option<Purchase>> {
    Purchase::on_conflict([Purchase::columns.number])
        .insert_if_absent(row)
        .await
}

#[tokio::test]
async fn insert_if_absent_says_whether_it_inserted() {
    if !backend::connect().await {
        return;
    }
    fresh_table("insert_missing_orders", |t| {
        t.id();
        t.string("number").unique();
        t.string("reference").not_null().unique();
    })
    .await;
    fresh_table("insert_missing_lines", |t| {
        t.big_integer("order_id").not_null();
        t.big_integer("position").not_null();
        t.primary_key(&["order_id", "position"]);
    })
    .await;

    let new = insert(order(Some("a"), "A"))
        .await
        .expect("insert")
        .expect("a new row");
    assert!(new.id > 0);
    let again = insert(order(Some("a"), "changed")).await.expect("insert");
    assert!(again.is_none(), "{again:?}");
    let stored = Purchase::find(new.id).await.expect("read").expect("stored");
    assert_eq!(stored.reference, "A");

    let error = insert(order(Some("b"), "A")).await.unwrap_err();
    assert!(error.is_unique_violation(), "{error}");
    for reference in ["n1", "n2"] {
        let written = insert(order(None, reference)).await.expect("insert");
        assert!(written.is_some(), "a NULL number conflicts with no row");
    }

    // Exactly one of several racing inserts of one key wins, each round. Their
    // references differ: PostgreSQL reports a clash on another unique key.
    for round in 0..5 {
        let racers: Vec<_> = (0..6)
            .map(|racer| {
                let key = format!("race-{round}");
                let reference = format!("{key}-{racer}");
                tokio::spawn(async move { insert(order(Some(&key), &reference)).await })
            })
            .collect();
        let mut inserted = 0;
        for racer in racers {
            let written = racer.await.expect("task").expect("racing insert");
            inserted += usize::from(written.is_some());
        }
        assert_eq!(inserted, 1, "round {round}");
    }

    tideorm::db()
        .transaction(async |_| {
            assert!(insert(order(Some("a"), "A")).await?.is_none());
            assert!(insert(order(Some("t"), "T")).await?.is_some());
            assert!(insert(order(Some("t"), "T")).await?.is_none());
            Ok(())
        })
        .await
        .expect("the transaction goes on after a row that was there");
    let in_transaction = Purchase::query().where_eq("number", "t").count().await;
    assert_eq!(in_transaction.expect("count"), 1);

    for expected in [true, false] {
        let line = Line {
            order_id: new.id,
            position: 1,
        };
        let written = Line::on_conflict(["order_id", "position"])
            .insert_if_absent(line)
            .await
            .expect("insert");
        assert_eq!(written.is_some(), expected);
    }
}
