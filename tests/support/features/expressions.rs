//! Aggregates of computed values and of filtered rows, HAVING and ORDER BY
//! aggregates, and date buckets, on every backend.

use rust_decimal::Decimal;
use tideorm::migration::Schema;
use tideorm::prelude::*;
use tideorm::query::DateUnit;

use super::super::backend;

#[tideorm::model(table = "feature_expression_sales")]
struct Sale {
    #[tideorm(primary_key)]
    id: i64,
    shop_id: i64,
    status: String,
    price: Decimal,
    quantity: i64,
    cost: Decimal,
    sold_at: Option<DateTime<Utc>>,
    /// The same moment as `sold_at`, without its zone.
    noted_at: Option<NaiveDateTime>,
    due_on: Option<NaiveDate>,
}

#[tideorm::model(table = "feature_expression_shops")]
struct Shop {
    #[tideorm(primary_key)]
    id: i64,
    fee: i64,
    opened_at: DateTime<Utc>,
}

type Buckets = Vec<(Option<NaiveDate>, u64)>;

fn day(year: i32, month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, month, day).unwrap()
}

fn sale(
    (id, shop_id, status): (i64, i64, &str),
    (price, quantity, cost): (&str, i64, &str),
    sold_at: Option<(NaiveDate, u32, u32, u32)>,
    due_on: Option<NaiveDate>,
) -> Sale {
    let noted_at = sold_at.map(|(day, h, m, s)| day.and_hms_opt(h, m, s).unwrap());
    Sale {
        id,
        shop_id,
        status: status.to_string(),
        price: price.parse().unwrap(),
        quantity,
        cost: cost.parse().unwrap(),
        sold_at: noted_at.map(|at| at.and_utc()),
        noted_at,
        due_on,
    }
}

/// Six sales in two shops, around midnight in `+03:00` and in `-05:30`;
/// `false` when the backend is off.
async fn sales() -> bool {
    if !backend::connect().await {
        return false;
    }
    let mut schema = Schema::new(backend::DATABASE_TYPE);
    for table in ["feature_expression_sales", "feature_expression_shops"] {
        schema.drop_table_if_exists(table).await.unwrap();
    }
    schema
        .create_table("feature_expression_sales", |t| {
            t.big_integer("id").primary_key();
            t.big_integer("shop_id").not_null();
            t.string("status").not_null();
            t.decimal_with("price", 20, 2).not_null();
            t.big_integer("quantity").not_null();
            t.decimal_with("cost", 20, 2).not_null();
            t.timestamptz("sold_at");
            t.datetime("noted_at");
            t.date("due_on");
        })
        .await
        .unwrap();
    schema
        .create_table("feature_expression_shops", |t| {
            t.big_integer("id").primary_key();
            t.big_integer("fee").not_null();
            t.timestamptz("opened_at").not_null();
        })
        .await
        .unwrap();

    let (january, february) = (day(2024, 1, 31), day(2024, 2, 1));
    let december = day(2024, 12, 31);
    Sale::insert_all(vec![
        sale(
            (1, 1, "paid"),
            ("10.50", 2, "5.00"),
            Some((january, 20, 59, 59)),
            Some(january),
        ),
        sale(
            (2, 1, "paid"),
            ("0.10", 3, "100.00"),
            Some((january, 21, 0, 0)),
            Some(february),
        ),
        sale(
            (3, 1, "refunded"),
            ("4.25", 1, "1.00"),
            Some((december, 23, 30, 0)),
            Some(december),
        ),
        sale(
            (4, 2, "paid"),
            ("99.99", 10, "0.01"),
            Some((february, 5, 29, 59)),
            Some(february),
        ),
        sale(
            (5, 2, "refunded"),
            ("1.00", 4, "2.00"),
            Some((february, 5, 30, 0)),
            None,
        ),
        sale((6, 2, "open"), ("3.00", 1, "0.00"), None, None),
    ])
    .await
    .unwrap();
    let opened = |year| day(year, 5, 1).and_hms_opt(9, 0, 0).unwrap().and_utc();
    Shop::insert_all(vec![
        Shop {
            id: 1,
            fee: 2,
            opened_at: opened(2020),
        },
        Shop {
            id: 2,
            fee: 3,
            opened_at: opened(2023),
        },
    ])
    .await
    .unwrap();
    true
}

/// How many sales each bucket holds, NULL first whatever the backend sorts it
/// as.
async fn counted(bucket: Expression) -> tideorm::Result<Buckets> {
    let mut buckets: Buckets = Sale::query()
        .group_by(bucket)
        .aggregates_per_group(&[Aggregate::count()])
        .await?;
    buckets.sort();
    Ok(buckets)
}

#[tokio::test]
async fn aggregates_compute_a_value_and_filter_their_rows() {
    if !sales().await {
        return;
    }
    let decimal = |text: &str| text.parse::<Decimal>().unwrap();
    let revenue = || Aggregate::sum(Sale::PRICE * Sale::QUANTITY);
    let paid_in_bulk = |sale: OrGroup| {
        sale.where_eq(Sale::STATUS, "paid")
            .where_gt(Sale::QUANTITY, 2)
    };
    let missing = |sale: OrGroup| sale.where_eq(Sale::STATUS, "missing");

    type ShopRow = (
        i64,
        Decimal,
        u64,
        Decimal,
        Option<DateTime<Utc>>,
        Option<Decimal>,
        i64,
    );
    let shops: Vec<ShopRow> = Sale::query()
        .group_by(Sale::SHOP_ID)
        .order_asc(Sale::SHOP_ID)
        .aggregates_per_group(&[
            revenue(),
            Aggregate::count().filter(|sale| sale.where_eq(Sale::STATUS, "refunded")),
            Aggregate::sum(Sale::PRICE).filter(paid_in_bulk),
            Aggregate::max(Sale::SOLD_AT).filter(|sale| sale.where_eq(Sale::STATUS, "refunded")),
            Aggregate::min(Sale::PRICE).filter(missing),
            Aggregate::sum(Sale::QUANTITY).filter(missing),
        ])
        .await
        .unwrap();
    let at = |day: NaiveDate, h, m| Some(day.and_hms_opt(h, m, 0).unwrap().and_utc());
    assert_eq!(
        shops,
        [
            (
                1,
                decimal("25.55"),
                1,
                decimal("0.10"),
                at(day(2024, 12, 31), 23, 30),
                None,
                0
            ),
            (
                2,
                decimal("1006.90"),
                1,
                decimal("99.99"),
                at(day(2024, 2, 1), 5, 30),
                None,
                0
            ),
        ]
    );

    // A second filter keeps the rows both keep.
    let twice = Aggregate::count()
        .filter(|sale| sale.where_eq(Sale::STATUS, "paid"))
        .filter(|sale| sale.where_gt(Sale::PRICE, 1));
    // The two first sales alone are added up.
    let (first_two, tripled, expensive): (Decimal, u64, u64) = Sale::query()
        .order_asc(Sale::ID)
        .limit(2)
        .aggregates(&[
            revenue(),
            Aggregate::count().filter(|sale| sale.where_eq(Sale::QUANTITY, 3)),
            twice,
        ])
        .await
        .unwrap();
    assert_eq!((first_two, tripled, expensive), (decimal("21.30"), 1, 1));

    // SQLite adds decimals as floats.
    if backend::DATABASE_TYPE != DatabaseType::SQLite {
        Sale::create(sale(
            (7, 3, "paid"),
            ("90071992547409.93", 100, "0.00"),
            None,
            None,
        ))
        .await
        .unwrap();
        let (exact,): (Decimal,) = Sale::query()
            .where_eq(Sale::SHOP_ID, 3)
            .aggregates(&[revenue()])
            .await
            .unwrap();
        assert_eq!(exact, decimal("9007199254740993"));
    }
}

#[tokio::test]
async fn groups_are_kept_and_ordered_by_aggregates() {
    if !sales().await {
        return;
    }
    let revenue = || Aggregate::sum(Sale::PRICE * Sale::QUANTITY);

    let profitable: Vec<(i64,)> = Sale::query()
        .group_by(Sale::SHOP_ID)
        .having(revenue().gt(Aggregate::sum(Sale::COST)))
        .aggregates_per_group(&[])
        .await
        .unwrap();
    assert_eq!(profitable, [(2,)]);

    let above_key: Vec<(i64, u64)> = Sale::query()
        .group_by(Sale::SHOP_ID)
        .having(Aggregate::count().gt(Sale::SHOP_ID * 2))
        .aggregates_per_group(&[Aggregate::count()])
        .await
        .unwrap();
    assert_eq!(above_key, [(1, 3)]);

    // A value in every clause binds in the order the clauses are written.
    let ranked: Vec<(i64, u64)> = Sale::query()
        .where_ne(Sale::STATUS, "open")
        .group_by(Sale::SHOP_ID)
        .having(
            Aggregate::count()
                .filter(|sale| sale.where_gt(Sale::QUANTITY, 2))
                .gte(1),
        )
        .order_by_aggregate(Aggregate::sum(Sale::PRICE * 2), Order::Desc)
        .aggregates_per_group(&[
            Aggregate::count().filter(|sale| sale.where_eq(Sale::STATUS, "paid"))
        ])
        .await
        .unwrap();
    assert_eq!(ranked, [(2, 1), (1, 2)]);

    let raw = Sale::query()
        .select_raw("shop_id, COUNT(*) AS sales")
        .group_by(Sale::SHOP_ID)
        .order_by_aggregate(Aggregate::sum(Sale::COST), Order::Desc)
        .get_json()
        .await
        .unwrap();
    let shops: Vec<_> = raw.iter().map(|row| row["shop_id"].as_i64()).collect();
    assert_eq!(shops, [Some(1), Some(2)]);

    // A group whose value binds parameters is written once.
    let size = Expression::when(
        |sale| sale.where_gte(Sale::QUANTITY, 3),
        Expression::value("bulk"),
    )
    .otherwise(Expression::value("single"));
    let sizes: Vec<(String, u64)> = Sale::query()
        .group_by(size.clone())
        .order_asc(size)
        .aggregates_per_group(&[Aggregate::count()])
        .await
        .unwrap();
    assert_eq!(sizes, [("bulk".to_string(), 3), ("single".to_string(), 3)]);
}

#[tokio::test]
async fn buckets_follow_the_calendar_of_their_zone() {
    if !sales().await {
        return;
    }
    let (january, february) = (day(2024, 1, 31), day(2024, 2, 1));
    let east = [
        (None, 1),
        (Some(january), 1),
        (Some(february), 3),
        (Some(day(2025, 1, 1)), 1),
    ];
    for (bucket, expected) in [
        (
            Sale::SOLD_AT.bucket(DateUnit::Day),
            &[
                (None, 1),
                (Some(january), 2),
                (Some(february), 2),
                (Some(day(2024, 12, 31)), 1),
            ][..],
        ),
        (Sale::SOLD_AT.bucket_in(DateUnit::Day, "+03:00"), &east),
        // A timestamp without a zone counts as UTC.
        (Sale::NOTED_AT.bucket_in(DateUnit::Day, "+03:00"), &east),
        (
            Sale::SOLD_AT.bucket_in(DateUnit::Day, "-05:30"),
            &[
                (None, 1),
                (Some(january), 3),
                (Some(february), 1),
                (Some(day(2024, 12, 31)), 1),
            ],
        ),
        (
            Sale::SOLD_AT.bucket_in(DateUnit::Month, "+03:00"),
            &[
                (None, 1),
                (Some(day(2024, 1, 1)), 1),
                (Some(february), 3),
                (Some(day(2025, 1, 1)), 1),
            ],
        ),
        (
            Sale::SOLD_AT.bucket_in(DateUnit::Year, "+03:00"),
            &[
                (None, 1),
                (Some(day(2024, 1, 1)), 4),
                (Some(day(2025, 1, 1)), 1),
            ],
        ),
        // A date has no time a zone could shift.
        (
            Sale::DUE_ON.bucket_in(DateUnit::Month, "-14:00"),
            &[
                (None, 2),
                (Some(day(2024, 1, 1)), 1),
                (Some(february), 2),
                (Some(day(2024, 12, 1)), 1),
            ],
        ),
    ] {
        let described = bucket.to_string();
        assert_eq!(counted(bucket).await.unwrap(), expected, "{described}");
    }

    let in_february = Sale::SOLD_AT
        .bucket_in(DateUnit::Day, "+03:00")
        .eq(Expression::value(february));
    let kept = Sale::query().where_col(in_february).count().await.unwrap();
    assert_eq!(kept, 3);
    let (first,): (Option<NaiveDate>,) = Sale::query()
        .aggregates(&[Aggregate::min(Sale::SOLD_AT.bucket(DateUnit::Month))])
        .await
        .unwrap();
    assert_eq!(first, Some(day(2024, 1, 1)));

    // A joined model's column, the latest bucket first.
    let opened = || Shop::OPENED_AT.bucket(DateUnit::Year);
    let by_opening: Vec<(NaiveDate, i64)> = Sale::query()
        .inner_join(
            "feature_expression_shops",
            "feature_expression_sales.shop_id",
            "feature_expression_shops.id",
        )
        .group_by(opened())
        .order_desc(opened())
        .aggregates_per_group(&[Aggregate::max(Shop::FEE * Sale::QUANTITY)])
        .await
        .unwrap();
    assert_eq!(by_opening, [(day(2023, 1, 1), 30), (day(2020, 1, 1), 6)]);
}

#[tokio::test]
async fn a_zone_the_database_does_not_know_is_an_error() {
    if !sales().await {
        return;
    }
    let named = |zone: &str| Sale::SOLD_AT.bucket_in(DateUnit::Day, zone);
    // Twice, as a zone found known is remembered and an unknown one is not.
    for _ in 0..2 {
        assert!(counted(named("Asia/Nowhere")).await.is_err());
        let error = match counted(named("Asia/Riyadh")).await {
            Ok(buckets) => {
                assert_eq!(buckets, counted(named("+03:00")).await.unwrap());
                continue;
            }
            Err(error) => error.to_string(),
        };
        // A MySQL or MariaDB server may run without its zone tables.
        let expected = match backend::DATABASE_TYPE {
            DatabaseType::SQLite => "SQLite has no time zone names",
            DatabaseType::MySQL | DatabaseType::MariaDB => "time zone tables",
            DatabaseType::Postgres => panic!("PostgreSQL has its own zones: {error}"),
        };
        assert!(error.contains(expected), "{error}");
    }

    let abbreviated = counted(named("EST")).await.unwrap_err().to_string();
    assert!(
        abbreviated.contains("cannot read the time zone"),
        "{abbreviated}"
    );
}
