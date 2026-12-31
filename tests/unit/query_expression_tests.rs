use super::*;
use crate::config::DatabaseType;
use crate::model::Model;
use crate::query::QueryBuilder;
use rust_decimal::Decimal;

#[tideorm::model(table = "expression_items")]
struct Item {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    label: String,
    nickname: Option<String>,
    quantity: i32,
    price: Decimal,
    code: Option<uuid::Uuid>,
    details: serde_json::Value,
}

fn rendered(query: QueryBuilder<Item>, db_type: DatabaseType) -> (String, Vec<Value>) {
    query
        .view()
        .build_select_sql_with_params_for_db(db_type)
        .expect("the query should render")
}

fn error(query: QueryBuilder<Item>) -> String {
    query
        .validate()
        .expect_err("the query should be refused")
        .to_string()
}

#[test]
fn arithmetic_keeps_its_grouping_and_reads_numbers_as_the_columns_type() {
    let query = || Item::query().where_col(((Item::PRICE - 1) * Item::QUANTITY).gt(0));

    let (sql, params) = rendered(query(), DatabaseType::Postgres);
    assert!(
        sql.contains(r#"(("expression_items"."price" - $1) * "expression_items"."quantity") > $2"#),
        "{sql}"
    );
    let decimal = |value: i64| Value::Decimal(Some(value.into()));
    assert_eq!(params, [decimal(1), decimal(0)]);

    for db_type in [DatabaseType::MySQL, DatabaseType::MariaDB] {
        let (sql, params) = rendered(query(), db_type);
        assert!(
            sql.contains("((`expression_items`.`price` - ?) * `expression_items`.`quantity`) > ?"),
            "{sql}"
        );
        assert_eq!(params, [decimal(1), decimal(0)]);
    }

    // SQLite would compare a decimal, which binds as text, with no number.
    let (sql, params) = rendered(query(), DatabaseType::SQLite);
    assert!(
        sql.contains(r#"(("expression_items"."price" - ?) * "expression_items"."quantity") > ?"#),
        "{sql}"
    );
    assert_eq!(params, [Value::from(1_i64), Value::from(0_i64)]);
}

#[test]
fn a_value_is_read_as_the_type_of_the_column_beside_it() {
    let id = uuid::Uuid::from_u128(7);
    let (_, params) = rendered(
        Item::query().where_col(
            Item::CODE
                .coalesce(Expression::value(id.to_string()))
                .eq(Expression::value(id.to_string())),
        ),
        DatabaseType::Postgres,
    );
    assert_eq!(params, [Value::from(id), Value::from(id)]);
}

#[test]
fn a_case_orders_rows_and_a_plain_column_keeps_its_own_path() {
    let rank = Expression::when(|item| item.where_eq(Item::LABEL, "new"), 0).otherwise(1);
    let (sql, params) = rendered(
        Item::query().order_desc(rank).order_asc(Item::ID),
        DatabaseType::Postgres,
    );
    let order = sql.split(" ORDER BY ").nth(1).expect("an ordering");
    assert!(order.starts_with("CASE WHEN "), "{order}");
    assert!(order.contains(" THEN $2 ELSE $3 END DESC, "), "{order}");
    assert_eq!(params.len(), 3);

    let by_name = rendered(Item::query().order_asc("price"), DatabaseType::Postgres);
    assert_eq!(
        by_name,
        rendered(Item::query().order_asc(Item::PRICE), DatabaseType::Postgres)
    );
    assert_eq!(
        by_name,
        rendered(
            Item::query().order_asc(Expression::column(Item::PRICE)),
            DatabaseType::Postgres
        )
    );
}

#[test]
fn what_the_databases_would_not_agree_on_is_refused() {
    let filtered = |condition: ColumnCondition| error(Item::query().where_col(condition));
    for (error, reason) in [
        (
            filtered((Item::LABEL + 1).gt(1)),
            "arithmetic takes numbers",
        ),
        (
            filtered((Item::PRICE + Expression::value("many")).gt(1)),
            "arithmetic takes numbers",
        ),
        (
            filtered(Item::LABEL.coalesce(Item::QUANTITY).eq(1)),
            "does not hold the type of value",
        ),
        (
            filtered(Item::QUANTITY.coalesce(Expression::value("many")).eq(1)),
            "not of the type of the column",
        ),
        (
            filtered(Expression::column(Item::DETAILS).eq(Item::DETAILS)),
            "JSON or array column",
        ),
        (filtered((Item::PRICE * f64::NAN).gt(1)), "NaN"),
        (filtered(Expression::value(1).eq(1)), "reads no column"),
        (
            filtered(Expression::when(|item| item, 1).otherwise(0).eq(1)),
            "no condition",
        ),
        (
            filtered(Expression::column("price; DROP TABLE x").gt(1)),
            "unsafe column",
        ),
        (
            filtered(
                Item::NICKNAME
                    .coalesce(Item::LABEL)
                    .eq(Expression::value(None::<String>)),
            ),
            "NULL",
        ),
        (error(Item::query().order_asc(5)), "reads no column"),
        (
            error(Item::query().order_asc(Item::PRICE * 2).distinct()),
            "distinct()",
        ),
        (
            error(
                Item::query()
                    .union(Item::query())
                    .order_asc(Item::PRICE * 2),
            ),
            "union()",
        ),
    ] {
        assert!(error.contains(reason), "{reason}: {error}");
        // An error reaches logs, so it names no value.
        assert!(!error.contains("many"), "{error}");
    }
}

#[test]
fn expressions_are_equal_when_they_are_written_and_bound_alike() {
    let doubled = |by: i32| Item::PRICE * by;
    assert_eq!(doubled(2), doubled(2));
    assert_ne!(doubled(2), doubled(3));
    assert_ne!(Item::PRICE - Item::QUANTITY, Item::QUANTITY - Item::PRICE);

    let named = |label: &str| {
        let label = label.to_string();
        Expression::when(|item| item.where_eq(Item::LABEL, label), 1).otherwise(0)
    };
    assert_eq!(named("a"), named("a"));
    assert_ne!(named("a"), named("b"));
    let open = Expression::when(|item| item.where_eq(Item::LABEL, "a"), 1);
    assert_ne!(named("a"), open.into_expression());
}
