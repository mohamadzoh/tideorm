use super::*;
use crate::Aggregate;
use crate::query::advanced::GroupValue;
use crate::query::{AggregateCondition, DateUnit, Expression};

#[tideorm::model(table = "sql_sales")]
struct Sale {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    region: String,
    price: i64,
    quantity: i64,
    status: String,
    sold_at: chrono::DateTime<chrono::Utc>,
    shipped_at: Option<chrono::NaiveDateTime>,
    due_on: Option<chrono::NaiveDate>,
}

/// `query` as `aggregates_per_group()` runs it: its groups selected as `g0`,
/// .. and `aggregates` as `a0`, ..
fn grouped(mut query: QueryBuilder<Sale>, aggregates: &[Aggregate]) -> QueryBuilder<Sale> {
    let groups = query.clauses.group_by.iter().cloned().enumerate();
    let groups = groups.map(|(index, group)| (format!("g{index}"), GroupValue::Expression(group)));
    let aggregates = aggregates.iter().cloned().enumerate();
    let aggregates =
        aggregates.map(|(index, value)| (format!("a{index}"), GroupValue::Aggregate(value)));
    query.clauses.outputs = groups.chain(aggregates).collect();
    query
}

fn rendered(query: &QueryBuilder<Sale>, db_type: DatabaseType) -> (String, Vec<Value>) {
    query.validate().expect("the query should be valid");
    query
        .view()
        .build_select_sql_with_params_for_db(db_type)
        .expect("the query should render")
}

fn refusal(query: QueryBuilder<Sale>) -> String {
    query
        .validate()
        .expect_err("the query should be refused")
        .to_string()
}

#[test]
fn a_plain_column_keeps_its_variant_and_a_computed_input_does_not() {
    assert_eq!(Aggregate::sum("price"), Aggregate::Sum("price".into()));
    assert_eq!(
        Aggregate::min(Expression::column("price")),
        Aggregate::Min("price".into())
    );
    assert_eq!(
        Aggregate::max(Sale::PRICE),
        Aggregate::Max("sql_sales.price".into())
    );
    assert!(matches!(
        Aggregate::sum(Sale::PRICE * 2),
        Aggregate::Computed(_)
    ));
    assert_eq!(
        Aggregate::sum(Sale::PRICE * 2),
        Aggregate::sum(Sale::PRICE * 2)
    );
    assert_ne!(
        Aggregate::sum(Sale::PRICE * 2),
        Aggregate::sum(Sale::PRICE * 3)
    );
}

#[test]
fn values_bind_in_the_order_of_the_clauses() {
    let query = Sale::query()
        .where_eq(Sale::REGION, "EU")
        .group_by(Sale::REGION)
        .having(
            Aggregate::count()
                .filter(|sale| sale.where_eq(Sale::STATUS, "open"))
                .gt(4),
        )
        .order_by_aggregate(Aggregate::sum(Sale::PRICE * 5), Order::Desc);
    let query = grouped(
        query,
        &[
            Aggregate::sum(Sale::PRICE * Sale::QUANTITY - 1),
            Aggregate::count().filter(|sale| sale.where_eq(Sale::STATUS, "refunded")),
        ],
    );

    let (sql, params) = rendered(&query, DatabaseType::Postgres);
    assert!(
        sql.starts_with(
            r#"SELECT "region" AS "g0", COALESCE(SUM((("sql_sales"."price" * "sql_sales"."quantity") - $1)), 0) AS "a0", COUNT(CASE WHEN "#
        ),
        "{sql}"
    );
    let clauses = ["$1", "$2", " WHERE ", "$3", " GROUP BY ", " HAVING ", "$4"];
    let clauses = clauses.iter().chain(&["$5", " ORDER BY ", "$6"]);
    let mut rest = sql.as_str();
    for part in clauses {
        let Some((_, after)) = rest.split_once(part) else {
            panic!("{part} is missing or out of order: {sql}");
        };
        rest = after;
    }
    let params: Vec<_> = params.iter().map(crate::internal::value_document).collect();
    assert_eq!(
        serde_json::Value::from(params),
        serde_json::json!([1, "refunded", "EU", "open", 4, 5])
    );

    for db_type in [
        DatabaseType::MySQL,
        DatabaseType::MariaDB,
        DatabaseType::SQLite,
    ] {
        let (sql, params) = rendered(&query, db_type);
        assert_eq!(params.len(), 6, "{sql}");
        assert!(sql.contains("COUNT(CASE WHEN "), "{sql}");
        assert!(!sql.contains("FILTER"), "{sql}");
    }
}

#[test]
fn a_computed_group_is_named_by_its_alias() {
    let size = Expression::when(
        |sale| sale.where_gt(Sale::PRICE, 100),
        Expression::value("large"),
    )
    .otherwise(Expression::value("small"));
    let query = Sale::query().group_by(size.clone()).order_desc(size);

    let (sql, params) = rendered(
        &grouped(query.clone(), &[Aggregate::count()]),
        DatabaseType::Postgres,
    );
    assert!(
        sql.ends_with(r#" GROUP BY "g0" ORDER BY "g0" DESC"#),
        "{sql}"
    );
    assert_eq!(params.len(), 3, "{sql}");

    // Anywhere else the value is in no select list to be named by.
    for refused in [
        query
            .view()
            .build_select_sql_with_params_for_db(DatabaseType::Postgres),
        query
            .view()
            .build_count_sql_with_params_for_db(DatabaseType::Postgres),
        query
            .view()
            .build_exists_sql_with_params_for_db(DatabaseType::Postgres),
    ] {
        let refused = refused.unwrap_err().to_string();
        assert!(refused.contains("aggregates_per_group()"), "{refused}");
    }
}

#[test]
fn a_bucket_reads_its_column_as_the_column_stores_it() {
    let bucket = |value: Expression, db_type| {
        rendered(&grouped(Sale::query().group_by(value), &[]), db_type).0
    };
    let zoned = || Sale::SOLD_AT.bucket_in(DateUnit::Day, "+03:00");
    let naive = || Sale::SHIPPED_AT.bucket_in(DateUnit::Month, "+03:00");
    let date = || Sale::DUE_ON.bucket_in(DateUnit::Year, "+03:00");
    for (value, db_type, expected) in [
        (
            zoned(),
            DatabaseType::Postgres,
            r#"date_trunc('day', (("sql_sales"."sold_at" AT TIME ZONE 'UTC') + INTERVAL '180 minutes'))"#,
        ),
        (
            naive(),
            DatabaseType::Postgres,
            r#"date_trunc('month', ("sql_sales"."shipped_at" + INTERVAL '180 minutes'))"#,
        ),
        (
            date(),
            DatabaseType::Postgres,
            r#"date_trunc('year', CAST("sql_sales"."due_on" AS TIMESTAMP))"#,
        ),
        (
            zoned(),
            DatabaseType::MySQL,
            "DATE_FORMAT((`sql_sales`.`sold_at` + INTERVAL 180 MINUTE), '%Y-%m-%d')",
        ),
        (
            date(),
            DatabaseType::MariaDB,
            "DATE_FORMAT(`sql_sales`.`due_on`, '%Y-01-01')",
        ),
        (
            naive(),
            DatabaseType::SQLite,
            r#"date("sql_sales"."shipped_at", '+180 minutes', 'start of month')"#,
        ),
        (
            date(),
            DatabaseType::SQLite,
            r#"date("sql_sales"."due_on", 'start of year')"#,
        ),
    ] {
        let sql = bucket(value, db_type);
        assert!(sql.contains(expected), "{db_type:?}: {sql}");
    }

    let named = Sale::query().group_by(Sale::SOLD_AT.bucket_in(DateUnit::Day, "Asia/Riyadh"));
    let refused = grouped(named, &[])
        .view()
        .build_select_sql_with_params_for_db(DatabaseType::SQLite)
        .unwrap_err()
        .to_string();
    assert!(
        refused.contains("SQLite has no time zone names"),
        "{refused}"
    );
}

#[test]
fn having_compares_aggregates_and_group_columns() {
    let having = |condition: AggregateCondition| {
        let query = Sale::query()
            .group_by(Sale::REGION)
            .group_by(Sale::QUANTITY)
            .having(condition);
        let (sql, params) = rendered(&query, DatabaseType::Postgres);
        (sql.split_once(" HAVING ").unwrap().1.to_string(), params)
    };

    let (sql, _) = having(Aggregate::sum(Sale::PRICE).gt(Aggregate::sum(Sale::QUANTITY)));
    assert_eq!(
        sql,
        r#"COALESCE(SUM("sql_sales"."price"), 0) > COALESCE(SUM("sql_sales"."quantity"), 0)"#
    );
    let (sql, params) = having(Aggregate::max("price").lte(Sale::QUANTITY * 2));
    assert_eq!(
        sql,
        r#"MAX("sql_sales"."price") <= ("sql_sales"."quantity" * $1)"#
    );
    assert_eq!(params.len(), 1);
    // Text is a value, never a column.
    let (sql, params) = having(Aggregate::min("status").eq("region"));
    assert_eq!(sql, r#"MIN("sql_sales"."status") = $1"#);
    assert_eq!(params, [Value::from("region")]);
    let (sql, _) = having(Aggregate::min("status").ne(None::<String>));
    assert_eq!(sql, r#"MIN("sql_sales"."status") IS NOT NULL"#);
    // MySQL would read a bare name as the output of that name.
    let (sql, _) = having(
        Aggregate::count()
            .filter(|sale| sale.where_gt("price", 5))
            .gt(1),
    );
    assert!(sql.contains(r#""sql_sales"."price" > "#), "{sql}");
}

#[test]
fn what_no_group_can_answer_is_refused() {
    let by_region = || Sale::query().group_by(Sale::REGION);
    let sum = || Aggregate::sum(Sale::PRICE);
    for (query, expected) in [
        (
            by_region().having(sum().gt(Sale::QUANTITY)),
            "not one of the group_by() columns",
        ),
        (
            by_region().having(sum().gt(Aggregate::max(Sale::STATUS))),
            "a value of another type",
        ),
        (
            by_region().having(Aggregate::sum(Sale::STATUS.coalesce(Sale::REGION)).gt(1)),
            "SUM/AVG: arithmetic takes numbers",
        ),
        (
            by_region().having(Aggregate::count().filter(|sale| sale).gt(1)),
            "Aggregate::filter() was given no condition",
        ),
        (
            by_region().having(Aggregate::sum(Expression::column("missing") * 2).gt(1)),
            "missing",
        ),
        (
            Sale::query().order_by_aggregate(sum(), Order::Desc),
            "has no group_by()",
        ),
        (
            by_region().order_by_aggregate(Aggregate::sum("missing"), Order::Desc),
            "missing",
        ),
        (
            by_region().order_desc(Sale::SOLD_AT.bucket(DateUnit::Day)),
            "not one of the group_by() columns",
        ),
        (
            Sale::query().group_by(Expression::value(1) + 1),
            "reads no column",
        ),
        (
            Sale::query().group_by(Sale::STATUS.bucket(DateUnit::Day)),
            "take a date or a timestamp",
        ),
        (
            Sale::query().group_by(Sale::SOLD_AT.bucket_in(DateUnit::Day, "EST")),
            "cannot read the time zone \"EST\"",
        ),
    ] {
        let refused = refusal(query);
        assert!(refused.contains(expected), "{expected}: {refused}");
    }
}

#[test]
fn a_limited_query_projects_what_its_aggregates_compute() {
    let revenue = || Aggregate::sum(Sale::PRICE * Sale::QUANTITY);
    let sql = aggregate_sql(Sale::query().limit(2), revenue()).unwrap();
    assert_eq!(
        sql,
        r#"SELECT COALESCE(SUM("tideorm_aggregate_input_0"), 0) AS "agg_result" FROM (SELECT ("sql_sales"."price" * "sql_sales"."quantity") AS "tideorm_aggregate_input_0" FROM "sql_sales" LIMIT 2) AS "tideorm_aggregate_subquery""#
    );

    let distinct = Sale::query().distinct().select(vec!["price"]);
    let refused = aggregate_sql(distinct, revenue()).unwrap_err().to_string();
    assert!(refused.contains("distinct() or union()"), "{refused}");
}

/// Two queries that differ in a bound value alone render the same SQL.
#[test]
fn a_cache_key_covers_the_values_of_aggregates_and_groups() {
    let key = |query: QueryBuilder<Sale>| {
        let mut digest = crate::cache::KeyDigest::new();
        query.view().hash_query_shape(&mut digest);
        digest.hex()
    };
    let refunds = |status: &str| {
        let status = status.to_string();
        Aggregate::count().filter(move |sale| sale.where_eq(Sale::STATUS, status))
    };
    let by_region = || Sale::query().group_by(Sale::REGION);
    let variants = [
        by_region(),
        by_region().having(refunds("a").gt(1)),
        by_region().having(refunds("b").gt(1)),
        by_region().having(Aggregate::count().gt(refunds("a"))),
        by_region().having(Aggregate::count().gt(refunds("b"))),
        by_region().order_by_aggregate(refunds("a"), Order::Asc),
        by_region().order_by_aggregate(refunds("b"), Order::Asc),
        Sale::query().group_by(Sale::PRICE + 1),
        Sale::query().group_by(Sale::PRICE + 2),
        Sale::query().group_by(Sale::SOLD_AT.bucket(DateUnit::Day)),
        Sale::query().group_by(Sale::SOLD_AT.bucket(DateUnit::Month)),
        Sale::query().group_by(Sale::SOLD_AT.bucket_in(DateUnit::Day, "+03:00")),
        grouped(by_region(), &[refunds("a")]),
        grouped(by_region(), &[refunds("b")]),
    ];
    let count = variants.len();
    let keys: std::collections::HashSet<String> = variants.map(key).into_iter().collect();
    assert_eq!(keys.len(), count);
}
