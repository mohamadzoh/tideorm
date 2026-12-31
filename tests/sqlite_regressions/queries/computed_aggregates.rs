//! What aggregates of computed values, of filtered rows and per date bucket
//! read back, cache and refuse. `tests/support/features/expressions.rs` holds
//! what they compute on every backend.

use crate::fixtures::{global_cache, memory_database};
use std::time::Duration;
use tideorm::prelude::*;
use tideorm::query::DateUnit;

#[tideorm::model(table = "computed_sales")]
struct Sale {
    #[tideorm(primary_key)]
    id: i64,
    region: String,
    price: i64,
    status: String,
    gift: bool,
    sold_at: DateTime<Utc>,
}

const SALES: &str = "CREATE TABLE computed_sales(id INTEGER PRIMARY KEY, region TEXT NOT NULL, \
         price INTEGER NOT NULL, status TEXT NOT NULL, gift BOOLEAN NOT NULL, \
         sold_at TIMESTAMP NOT NULL); \
     INSERT INTO computed_sales VALUES \
         (1, 'EU', 10, 'open', 1, '2024-01-31 23:59:59.5+00:00'), \
         (2, 'EU', 10, 'closed', 0, '2024-02-01T00:30:00+05:00'), \
         (3, 'US', 30, 'closed', 0, '2024-02-01T00:00:00Z')";

#[tokio::test]
async fn outputs_read_as_what_they_are_made_of() {
    let db = memory_database(SALES).await;
    let sales = || Sale::query_with(&db);

    let closed = |sale: OrGroup| sale.where_eq(Sale::STATUS, "closed");
    let (gift, none): (Option<bool>, Option<bool>) = sales()
        .where_eq(Sale::REGION, "EU")
        .aggregates(&[
            Aggregate::max(Sale::GIFT).filter(|sale| sale.where_eq(Sale::STATUS, "open")),
            Aggregate::max(Sale::GIFT).filter(|sale| sale.where_eq(Sale::PRICE, 0)),
        ])
        .await
        .unwrap();
    assert_eq!((gift, none), (Some(true), None));

    let dear = || Expression::when(|sale| sale.where_gt(Sale::PRICE, 20), true).otherwise(false);
    let by_price: Vec<(bool, u64)> = sales()
        .group_by(dear())
        .order_asc(dear())
        .aggregates_per_group(&[Aggregate::count().filter(closed)])
        .await
        .unwrap();
    assert_eq!(by_price, [(false, 1), (true, 1)]);

    // A text written with an offset is cut by its UTC day.
    let day = Sale::SOLD_AT.bucket(DateUnit::Day);
    let days: Vec<(NaiveDate, u64)> = sales()
        .group_by(day.clone())
        .order_asc(day)
        .aggregates_per_group(&[Aggregate::count()])
        .await
        .unwrap();
    let date = |month, day| NaiveDate::from_ymd_opt(2024, month, day).unwrap();
    assert_eq!(days, [(date(1, 31), 2), (date(2, 1), 1)]);
}

#[tokio::test]
async fn queries_differing_in_a_filter_value_are_cached_apart() {
    let db = memory_database(SALES).await;
    let cache = global_cache();
    let hits = cache.stats().hits;
    let having = |status: &str| {
        let status = status.to_string();
        let matching = Aggregate::count().filter(|sale| sale.where_eq(Sale::STATUS, status));
        Sale::query_with(&db)
            .group_by(Sale::ID)
            .having(matching.gt(0))
            .order_asc(Sale::ID)
            .cache(Duration::from_secs(60))
    };
    for _ in 0..2 {
        for (status, expected) in [("open", &[1][..]), ("closed", &[2, 3])] {
            let sales = having(status).get().await.unwrap();
            let ids: Vec<i64> = sales.iter().map(|sale| sale.id).collect();
            assert_eq!(ids, expected, "{status}");
        }
    }
    let stats = cache.stats();
    assert_eq!((stats.entries, stats.hits - hits), (2, 2));
}

#[tokio::test]
async fn what_a_query_cannot_compute_is_refused() {
    let db = memory_database(SALES).await;
    let sales = || Sale::query_with(&db);
    let doubled = || Aggregate::sum(Sale::PRICE * 2);

    // These rows are what the query selects, so no other value can be read.
    let prices = || sales().select(vec!["price"]).distinct();
    let (total,): (i64,) = prices()
        .aggregates(&[Aggregate::sum("price")])
        .await
        .unwrap();
    assert_eq!(total, 40);
    for aggregate in [
        doubled(),
        Aggregate::count().filter(|sale| sale.where_gt(Sale::PRICE, 1)),
    ] {
        let refused = prices().aggregates::<(i64,)>(&[aggregate]).await;
        let refused = refused.unwrap_err().to_string();
        assert!(refused.contains("distinct() or union()"), "{refused}");
    }

    let by_day = || sales().group_by(Sale::SOLD_AT.bucket(DateUnit::Day));
    for refused in [
        by_day().get_json().await.unwrap_err(),
        by_day().count().await.unwrap_err(),
        by_day().exists().await.unwrap_err(),
        by_day().get().await.unwrap_err(),
    ] {
        let refused = refused.to_string();
        assert!(refused.contains("aggregates_per_group()"), "{refused}");
    }

    let ungrouped = sales()
        .order_by_aggregate(doubled(), Order::Desc)
        .aggregates::<(i64,)>(&[doubled()])
        .await
        .unwrap_err()
        .to_string();
    assert!(ungrouped.contains("group_by()"), "{ungrouped}");
}

#[cfg(feature = "encrypted-fields")]
#[tokio::test]
async fn an_encrypted_column_is_refused_wherever_a_group_reads_it() {
    #[tideorm::model(table = "computed_secrets", encrypted = "value")]
    struct Secret {
        #[tideorm(primary_key)]
        id: i64,
        owner: String,
        value: String,
    }

    let db = memory_database("").await;
    let secrets = || Secret::query_with(&db).group_by(Secret::OWNER);
    let value = || Expression::column("value").coalesce(Expression::value("-"));
    let matching = || Aggregate::count().filter(|secret| secret.where_eq("value", "x"));
    for query in [
        secrets().group_by(value()),
        secrets().having(Aggregate::max(value()).gt("a")),
        secrets().having(Aggregate::count().gt(matching())),
        secrets().order_by_aggregate(Aggregate::max("value"), Order::Asc),
        secrets().order_by_aggregate(matching(), Order::Asc),
    ] {
        crate::fixtures::encrypted_error(query.validate());
    }
    crate::fixtures::encrypted_error(
        secrets()
            .aggregates_per_group::<(String, u64)>(&[matching()])
            .await,
    );
}
