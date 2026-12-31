//! `try_transaction()` and `try_atomically()` on every backend.

use tideorm::migration::Schema;
use tideorm::prelude::*;

use super::super::backend;

#[tideorm::model(table = "feature_own_error_items")]
struct Item {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    code: String,
}

#[derive(Debug)]
enum BuyError {
    SoldOut,
    Database(Error),
}

impl From<Error> for BuyError {
    fn from(error: Error) -> Self {
        Self::Database(error)
    }
}

fn item(code: &str) -> Item {
    Item {
        id: 0,
        code: code.into(),
    }
}

#[tokio::test]
async fn a_transaction_returns_its_own_error_and_rolls_back() {
    if !backend::connect().await {
        return;
    }
    let mut schema = Schema::new(backend::DATABASE_TYPE);
    schema
        .drop_table_if_exists("feature_own_error_items")
        .await
        .unwrap();
    schema
        .create_table("feature_own_error_items", |t| {
            t.id();
            t.string("code").not_null().unique();
        })
        .await
        .unwrap();
    let db = require_db().unwrap();

    let kept = db
        .try_transaction::<BuyError, _, _>(async |_tx| Ok(Item::create(item("kept")).await?))
        .await
        .unwrap();
    assert!(kept.id > 0);

    let refused = db
        .try_transaction::<BuyError, (), _>(async |_tx| {
            Item::create(item("refused")).await?;
            Err(BuyError::SoldOut)
        })
        .await;
    assert!(matches!(refused, Err(BuyError::SoldOut)), "{refused:?}");

    let refused: Result<(), BuyError> = db
        .try_atomically(async {
            Item::create(item("refused")).await?;
            Err(BuyError::SoldOut)
        })
        .await;
    assert!(matches!(refused, Err(BuyError::SoldOut)), "{refused:?}");

    // TideORM's own failure arrives through `From`, still classified.
    let duplicate = db
        .try_atomically::<BuyError, _, _>(async { Ok(Item::create(item("kept")).await?) })
        .await;
    match duplicate {
        Err(BuyError::Database(error)) => assert!(error.is_unique_violation(), "{error}"),
        other => panic!("the duplicate was not refused: {other:?}"),
    }

    // Inside another transaction it ends its own savepoint alone.
    db.transaction(async |_tx| {
        let refused = db
            .try_atomically::<BuyError, _, _>(async {
                Item::create(item("nested")).await?;
                Err::<(), _>(BuyError::SoldOut)
            })
            .await;
        assert!(matches!(refused, Err(BuyError::SoldOut)));
        Item::create(item("outer")).await?;
        Ok(())
    })
    .await
    .unwrap();

    let codes: Vec<String> = Item::query()
        .order_asc(Item::ID)
        .pluck(Item::CODE)
        .await
        .unwrap();
    assert_eq!(codes, ["kept", "outer"]);
}
