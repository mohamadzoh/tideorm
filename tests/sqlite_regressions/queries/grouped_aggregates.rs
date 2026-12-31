//! `aggregates_per_group()` reads one row per group, its group columns and
//! aggregates typed as `aggregates()` types them.

use crate::fixtures::memory_database;
use rust_decimal::Decimal;
use tideorm::prelude::*;

#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    tideorm::orm::EnumIter,
    tideorm::orm::DeriveActiveEnum,
    serde::Serialize,
    serde::Deserialize,
)]
#[orm(rs_type = "String", db_type = "String(StringLen::None)")]
enum Mood {
    #[default]
    #[orm(string_value = "happy")]
    Happy,
    #[orm(string_value = "sad")]
    Sad,
}

#[tideorm::model(table = "grouped_sales", soft_delete)]
struct Sale {
    #[tideorm(primary_key)]
    id: i64,
    region: String,
    status: String,
    seller_id: i64,
    amount: Decimal,
    sold_on: NaiveDate,
    mood: Mood,
    deleted_at: Option<DateTime<Utc>>,
}

#[tideorm::model(table = "grouped_sellers")]
struct Seller {
    #[tideorm(primary_key)]
    id: i64,
    status: String,
    verified: bool,
    since: NaiveDate,
}

/// Six live sales in three regions and a trashed one, which no group counts.
/// The EU amounts add up past 2^53, where a float total would lose the 1.
async fn sales_database() -> Database {
    memory_database(
        "CREATE TABLE grouped_sellers(id INTEGER PRIMARY KEY, status TEXT NOT NULL, \
             verified BOOLEAN NOT NULL, since DATE NOT NULL);
         INSERT INTO grouped_sellers VALUES (1, 'active', 1, '2020-01-01'), (2, 'away', 0, '2021-06-30');
         CREATE TABLE grouped_sales(id INTEGER PRIMARY KEY, region TEXT NOT NULL, \
             status TEXT NOT NULL, seller_id INTEGER NOT NULL, amount DECIMAL(20, 2) NOT NULL, \
             sold_on DATE NOT NULL, mood TEXT NOT NULL, deleted_at TEXT);
         INSERT INTO grouped_sales VALUES
             (1, 'EU', 'open', 1, 9007199254740992, '2024-01-05', 'happy', NULL),
             (2, 'EU', 'open', 2, 1, '2024-03-01', 'sad', NULL),
             (3, 'EU', 'closed', 1, 0, '2024-02-10', 'happy', NULL),
             (4, 'US', 'open', 2, 1.25, '2023-12-31', 'sad', NULL),
             (5, 'US', 'closed', 2, 2.5, '2024-06-01', 'sad', NULL),
             (6, 'APAC', 'open', 1, 7, '2024-01-01', 'happy', NULL),
             (7, 'EU', 'open', 1, 1000, '2025-01-01', 'happy', '2024-12-01 00:00:00')",
    )
    .await
}

fn day(year: i32, month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, month, day).unwrap()
}

#[tokio::test]
async fn groups_read_as_tuples_structs_and_json_with_exact_sums_and_typed_extremes() {
    let db = sales_database().await;
    let by_region = || {
        Sale::query_with(&db)
            .group_by(Sale::REGION)
            .order_asc(Sale::REGION)
    };

    type RegionRow = (String, Decimal, u64, Option<NaiveDate>, Option<NaiveDate>);
    let rows: Vec<RegionRow> = by_region()
        .aggregates_per_group(&[
            Aggregate::sum(Sale::AMOUNT),
            Aggregate::count(),
            Aggregate::min(Sale::SOLD_ON),
            Aggregate::max(Sale::SOLD_ON),
        ])
        .await
        .unwrap();
    assert_eq!(
        rows,
        [
            (
                "APAC".to_string(),
                Decimal::from(7),
                1,
                Some(day(2024, 1, 1)),
                Some(day(2024, 1, 1)),
            ),
            (
                "EU".to_string(),
                Decimal::from(9_007_199_254_740_993_i64),
                3,
                Some(day(2024, 1, 5)),
                Some(day(2024, 3, 1)),
            ),
            (
                "US".to_string(),
                Decimal::new(375, 2),
                2,
                Some(day(2023, 12, 31)),
                Some(day(2024, 6, 1)),
            ),
        ]
    );

    // serde reads a struct from the row's values by position.
    #[derive(Debug, PartialEq, serde::Deserialize)]
    struct RegionTotal {
        region: String,
        revenue: Decimal,
        sales: u64,
    }
    let totals: Vec<RegionTotal> = by_region()
        .aggregates_per_group(&[Aggregate::sum("amount"), Aggregate::count()])
        .await
        .unwrap();
    assert_eq!(
        totals[1],
        RegionTotal {
            region: "EU".into(),
            revenue: Decimal::from(9_007_199_254_740_993_i64),
            sales: 3,
        }
    );
    let exact: Vec<(String, i64)> = by_region()
        .where_eq(Sale::REGION, "EU")
        .aggregates_per_group(&[Aggregate::sum(Sale::AMOUNT)])
        .await
        .unwrap();
    assert_eq!(exact, [("EU".to_string(), 9_007_199_254_740_993)]);

    let json: Vec<serde_json::Value> = by_region()
        .limit(1)
        .aggregates_per_group(&[Aggregate::sum(Sale::AMOUNT), Aggregate::max(Sale::SOLD_ON)])
        .await
        .unwrap();
    assert_eq!(json, [json!(["APAC", 7, "2024-01-01"])]);

    // With no aggregates a row holds its group columns alone.
    let regions: Vec<(String,)> = by_region().aggregates_per_group(&[]).await.unwrap();
    assert_eq!(regions, [("APAC".into(),), ("EU".into(),), ("US".into(),)]);

    // The rows whose group column is NULL form one group, which reads as
    // None; with_trashed() lets the trashed row form a group of its own.
    let by_deletion: Vec<(Option<DateTime<Utc>>, u64)> = Sale::query_with(&db)
        .with_trashed()
        .group_by(Sale::DELETED_AT)
        .order_asc(Sale::DELETED_AT)
        .aggregates_per_group(&[Aggregate::count()])
        .await
        .unwrap();
    let trashed_at = day(2024, 12, 1).and_hms_opt(0, 0, 0).unwrap().and_utc();
    assert_eq!(by_deletion, [(None, 6), (Some(trashed_at), 1)]);

    // The generated projection replaces select() and distinct().
    let counted: Vec<(String, u64)> = by_region()
        .select(vec!["id"])
        .distinct()
        .aggregates_per_group(&[Aggregate::count()])
        .await
        .unwrap();
    assert_eq!(
        counted,
        [("APAC".into(), 1), ("EU".into(), 3), ("US".into(), 2)]
    );
}

#[tokio::test]
async fn groups_of_two_columns_an_enum_and_a_joined_model() {
    let db = sales_database().await;
    let sales = || Sale::query_with(&db);

    let by_status: Vec<(String, String, u64)> = sales()
        .group_by(Sale::REGION)
        .group_by(Sale::STATUS)
        .order_asc(Sale::REGION)
        .order_asc(Sale::STATUS)
        .aggregates_per_group(&[Aggregate::count()])
        .await
        .unwrap();
    let expected = [
        ("APAC", "open", 1),
        ("EU", "closed", 1),
        ("EU", "open", 2),
        ("US", "closed", 1),
        ("US", "open", 1),
    ];
    assert_eq!(
        by_status,
        expected.map(|(region, status, count)| (region.to_string(), status.to_string(), count))
    );

    // An enum column reads as its variants, not as its stored `string_value`.
    let moods: Vec<(Mood, u64, Option<i64>)> = sales()
        .group_by(Sale::MOOD)
        .order_asc(Sale::MOOD)
        .aggregates_per_group(&[Aggregate::count(), Aggregate::max(Sale::ID)])
        .await
        .unwrap();
    assert_eq!(moods, [(Mood::Happy, 3, Some(6)), (Mood::Sad, 3, Some(5))]);
    let extremes: (Option<Mood>, Option<Mood>) = sales()
        .aggregates(&[Aggregate::min(Sale::MOOD), Aggregate::max(Sale::MOOD)])
        .await
        .unwrap();
    assert_eq!(extremes, (Some(Mood::Happy), Some(Mood::Sad)));

    // Two group columns named `status`, from two tables, each keep their
    // output; a joined model's columns read as that model declares them, so
    // SQLite's 0 and 1 read as booleans.
    type SellerRow = (String, String, bool, u64, Option<NaiveDate>);
    let by_seller: Vec<SellerRow> = sales()
        .inner_join(
            "grouped_sellers",
            "grouped_sales.seller_id",
            "grouped_sellers.id",
        )
        .group_by("grouped_sales.status")
        .group_by("grouped_sellers.status")
        .group_by(Seller::columns.verified)
        .order_asc("grouped_sales.status")
        .order_asc("grouped_sellers.status")
        .aggregates_per_group(&[Aggregate::count(), Aggregate::max(Seller::columns.since)])
        .await
        .unwrap();
    let expected = [
        ("closed", "active", true, 1, day(2020, 1, 1)),
        ("closed", "away", false, 1, day(2021, 6, 30)),
        ("open", "active", true, 2, day(2020, 1, 1)),
        ("open", "away", false, 2, day(2021, 6, 30)),
    ];
    assert_eq!(
        by_seller,
        expected.map(|(sale, seller, verified, count, since)| (
            sale.to_string(),
            seller.to_string(),
            verified,
            count,
            Some(since)
        ))
    );
}

#[tokio::test]
async fn having_ctes_and_limits_shape_the_groups() {
    let db = sales_database().await;
    let by_region = || {
        Sale::query_with(&db)
            .group_by(Sale::REGION)
            .order_asc(Sale::REGION)
    };

    // US totals 3.75, so two groups pass; the offset and limit count groups,
    // so EU still counts its three rows.
    let large = || by_region().having(Aggregate::sum(Sale::AMOUNT).gt(5));
    let all: Vec<(String, u64)> = large()
        .aggregates_per_group(&[Aggregate::count()])
        .await
        .unwrap();
    assert_eq!(all, [("APAC".into(), 1), ("EU".into(), 3)]);
    let second: Vec<(String, u64)> = large()
        .offset(1)
        .limit(1)
        .aggregates_per_group(&[Aggregate::count()])
        .await
        .unwrap();
    assert_eq!(second, [("EU".into(), 3)]);
    let first_two: Vec<(String, u64)> = by_region()
        .limit(2)
        .aggregates_per_group(&[Aggregate::count()])
        .await
        .unwrap();
    assert_eq!(first_two, [("APAC".into(), 1), ("EU".into(), 3)]);

    // A CTE's bound value comes before the HAVING's.
    let eu: Vec<(String, u64)> = Sale::query_with(&db)
        .with_query(
            "eu_sales",
            Sale::query_with(&db)
                .where_eq(Sale::REGION, "EU")
                .select(vec!["id"]),
        )
        .inner_join("eu_sales", "grouped_sales.id", "eu_sales.id")
        .group_by("grouped_sales.status")
        .having(Aggregate::count().gte(1))
        .order_asc("grouped_sales.status")
        .aggregates_per_group(&[Aggregate::count()])
        .await
        .unwrap();
    assert_eq!(eu, [("closed".into(), 1), ("open".into(), 2)]);
}

#[tokio::test]
async fn grouped_reads_name_what_they_cannot_answer() {
    let db = sales_database().await;
    let grouped = || Sale::query_with(&db).group_by(Sale::REGION);
    let error = |result: tideorm::Result<Vec<serde_json::Value>>| result.unwrap_err().to_string();

    let ungrouped = error(
        Sale::query_with(&db)
            .aggregates_per_group(&[Aggregate::count()])
            .await,
    );
    assert!(
        ungrouped.contains("aggregates_per_group() needs group_by()"),
        "{ungrouped}"
    );
    for (query, modifier) in [
        (grouped().union(Sale::query_with(&db)), "union()"),
        (
            grouped().window(WindowFunction::new(WindowFunctionType::RowNumber, "n")),
            "window()",
        ),
        (grouped().lock_for_update(), "lock_for_update()"),
        (grouped().lock_for_share(), "lock_for_share()"),
    ] {
        let refused = error(query.aggregates_per_group(&[Aggregate::count()]).await);
        assert!(
            refused.contains(&format!(
                "aggregates_per_group() does not support {modifier}"
            )),
            "{refused}"
        );
    }
    assert!(
        grouped()
            .aggregates_per_group::<serde_json::Value>(&[Aggregate::sum("ammount")])
            .await
            .is_err()
    );
    assert!(
        Sale::query_with(&db)
            .group_by("regoin")
            .aggregates_per_group::<serde_json::Value>(&[Aggregate::count()])
            .await
            .is_err()
    );

    // A NULL group column reads only as an Option, and the error says so.
    let null_group = Sale::query_with(&db)
        .group_by(Sale::DELETED_AT)
        .aggregates_per_group::<(DateTime<Utc>, u64)>(&[Aggregate::count()])
        .await
        .unwrap_err()
        .to_string();
    assert!(
        null_group.contains("a NULL reads only as an Option"),
        "{null_group}"
    );

    // The single-value terminals point at it.
    let scalar = grouped()
        .sum::<i64>(Sale::ID)
        .await
        .unwrap_err()
        .to_string();
    assert!(scalar.contains("aggregates_per_group()"), "{scalar}");
}

#[tideorm::model(table = "grouped_prices")]
struct Price {
    #[tideorm(primary_key)]
    id: i64,
    region: String,
    price: Decimal,
    qty: i64,
}

/// Each cell of a row decodes as its own part of the target: numeric text as
/// a number where a number is asked for, and a `Decimal` beside it reads its
/// text exactly, not through a float.
#[tokio::test]
async fn each_cell_of_a_row_decodes_as_its_own_type() {
    let db = memory_database(
        "CREATE TABLE grouped_prices(id INTEGER PRIMARY KEY, region TEXT NOT NULL, \
             price TEXT NOT NULL, qty TEXT NOT NULL);
         INSERT INTO grouped_prices VALUES (1, 'EU', '0.12345678901234567891', '5')",
    )
    .await;
    let exact: Decimal = "0.12345678901234567891".parse().unwrap();
    let extremes = [Aggregate::max(Price::PRICE), Aggregate::max(Price::QTY)];
    let row: (Decimal, i64) = Price::query_with(&db).aggregates(&extremes).await.unwrap();
    assert_eq!(row, (exact, 5));
    let rows: Vec<(String, Decimal, i64)> = Price::query_with(&db)
        .group_by(Price::REGION)
        .aggregates_per_group(&extremes)
        .await
        .unwrap();
    assert_eq!(rows, [("EU".to_string(), exact, 5)]);

    // An `Option` of the row reads it, and a target that takes any value
    // reads numeric text as the number it spells.
    let quantity = [Aggregate::max(Price::QTY)];
    let row: Option<(i64,)> = Price::query_with(&db).aggregates(&quantity).await.unwrap();
    assert_eq!(row, Some((5,)));
    let (number,): (serde_json::Number,) =
        Price::query_with(&db).aggregates(&quantity).await.unwrap();
    assert_eq!(number, serde_json::Number::from(5));

    // A target that fails the first pass does not round the `Decimal` beside
    // it: the second reads only text a float holds exactly as a number.
    let both: (Decimal, serde_json::Number) =
        Price::query_with(&db).aggregates(&extremes).await.unwrap();
    assert_eq!(both, (exact, serde_json::Number::from(5)));
}

/// A raw condition's own `OR` must not take in the conditions beside it.
#[tokio::test]
async fn a_raw_having_with_an_or_keeps_the_other_conditions() {
    let db = sales_database().await;
    let regions: Vec<(String, u64)> = Sale::query_with(&db)
        .group_by(Sale::REGION)
        .having(Aggregate::count().gte(2))
        .having_raw("COUNT(*) = 1 OR COUNT(*) = 3")
        .order_asc(Sale::REGION)
        .aggregates_per_group(&[Aggregate::count()])
        .await
        .unwrap();
    assert_eq!(regions, [("EU".to_string(), 3)]);
}
