use crate::config::DatabaseType;
use crate::internal::Value;
use crate::model::Model;

#[tideorm::model(table = "select_render_users")]
struct SelectRenderUser {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    name: String,
}

#[tideorm::model(table = "select_render_accounts")]
struct SelectRenderAccount {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    #[tideorm(column = "user_name")]
    user_name_field: String,
}

#[tideorm::model(table = "invoices", schema = "billing")]
struct BillingInvoice {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    total: i64,
}

/// A model with a schema is read as `schema.table`, by its own queries and
/// through a join, or it reads a same-named table on the search path instead.
#[test]
fn test_schema_qualified_models_render_their_schema() {
    use crate::model::ModelMeta;

    assert_eq!(BillingInvoice::schema_name(), Some("billing"));
    assert_eq!(SelectRenderUser::schema_name(), None);

    let select = BillingInvoice::query()
        .where_eq("total", 5)
        .view()
        .build_select_sql_for_db(DatabaseType::Postgres);
    assert_eq!(
        select,
        "SELECT \"invoices\".\"id\", \"invoices\".\"total\" FROM \"billing\".\"invoices\" WHERE \"total\" = 5"
    );

    let joined = SelectRenderUser::query()
        .inner_join("billing.invoices", "select_render_users.id", "invoices.id")
        .where_eq("invoices.total", 5)
        .view()
        .build_select_sql_for_db(DatabaseType::Postgres);
    assert!(
        joined.contains(r#"INNER JOIN "billing"."invoices" ON"#),
        "{joined}"
    );
}

#[test]
fn test_distinct_composes_with_every_projection_source() {
    let sql = SelectRenderUser::query()
        .select(vec!["id", "name"])
        .select_raw("COUNT(*) AS total")
        .distinct()
        .view()
        .build_select_sql_for_db(DatabaseType::Postgres);

    assert_eq!(
        sql,
        "SELECT DISTINCT \"select_render_users\".\"id\", \"select_render_users\".\"name\", COUNT(*) AS total FROM \"select_render_users\""
    );
}

#[test]
fn test_distinct_sentinel_never_reaches_parameterized_sql() {
    let (sql, _) = SelectRenderUser::query()
        .distinct()
        .where_eq("name", "ada")
        .view()
        .build_select_sql_with_params_for_db(DatabaseType::Postgres)
        .unwrap();

    assert!(
        sql.starts_with(
            "SELECT DISTINCT \"select_render_users\".\"id\", \"select_render_users\".\"name\" "
        ),
        "{sql}"
    );
    assert!(!sql.contains('\u{1}'), "{sql}");
}

#[test]
fn test_distinct_count_counts_the_deduplicated_rows() {
    let (sql, _) = SelectRenderUser::query()
        .distinct()
        .view()
        .build_count_sql_with_params_for_db(DatabaseType::Postgres)
        .unwrap();

    // The `SELECT COUNT(*)` fast path would count the duplicate rows that
    // DISTINCT exists to collapse, so a distinct query has to count the
    // deduplicated result set through the derived table instead.
    assert_eq!(
        sql,
        "SELECT COUNT(*) AS count FROM (SELECT DISTINCT \"select_render_users\".\"id\", \"select_render_users\".\"name\" FROM \"select_render_users\") AS \"tideorm_count_subquery\""
    );
}

#[test]
fn test_distinct_does_not_change_the_exists_projection() {
    let (sql, _) = SelectRenderUser::query()
        .distinct()
        .view()
        .build_exists_sql_with_params_for_db(DatabaseType::Postgres)
        .unwrap();

    assert_eq!(
        sql,
        "SELECT EXISTS(SELECT 1 FROM \"select_render_users\" LIMIT 1) AS \"exists_result\""
    );
}

#[test]
fn test_distinct_survives_a_fragment_round_trip_without_duplicating() {
    let fragment = SelectRenderUser::query().distinct().consolidate();

    assert!(!fragment.is_empty());

    let sql = SelectRenderUser::query()
        .distinct()
        .apply(&fragment)
        .view()
        .build_select_sql_for_db(DatabaseType::Postgres);

    assert_eq!(
        sql,
        "SELECT DISTINCT \"select_render_users\".\"id\", \"select_render_users\".\"name\" FROM \"select_render_users\""
    );
}

#[test]
fn test_empty_selection_falls_back_to_the_model_projection() {
    let sql = SelectRenderUser::query()
        .select(Vec::<&str>::new())
        .view()
        .build_select_sql_for_db(DatabaseType::Postgres);

    assert_eq!(
        sql,
        "SELECT \"select_render_users\".\"id\", \"select_render_users\".\"name\" FROM \"select_render_users\""
    );
}

/// A field renamed with `column = ".."` renders as its database column in
/// every clause, qualified with the model's table or not; the Rust name never
/// reaches SQL, and another table's column is left as written.
#[test]
fn test_rust_field_names_render_the_database_column() {
    let sql = SelectRenderAccount::query()
        .select(vec!["select_render_accounts.user_name_field"])
        .where_eq("select_render_accounts.user_name_field", "alice")
        .where_eq("user_name_field", "bob")
        .group_by("select_render_accounts.user_name_field")
        .order_desc("select_render_accounts.user_name_field")
        .order_asc("user_name_field")
        .view()
        .build_select_sql_for_db(DatabaseType::Postgres);

    assert_eq!(
        sql,
        "SELECT \"select_render_accounts\".\"user_name\" FROM \"select_render_accounts\" \
         WHERE \"select_render_accounts\".\"user_name\" = 'alice' AND \"user_name\" = 'bob' \
         GROUP BY \"select_render_accounts\".\"user_name\" \
         ORDER BY \"select_render_accounts\".\"user_name\" DESC, \"user_name\" ASC"
    );

    let joined = SelectRenderAccount::query()
        .inner_join(
            "select_render_logins",
            "select_render_accounts.id",
            "select_render_logins.account_id",
        )
        .view()
        .build_select_sql_for_db(DatabaseType::Postgres);
    assert!(
        joined.contains(
            "ON \"select_render_accounts\".\"id\" = \"select_render_logins\".\"account_id\""
        ),
        "{joined}"
    );
}

#[test]
fn test_select_subquery_binds_its_values_ahead_of_the_where_clause() {
    // The scalar subquery sits in the projection, left of the WHERE clause, so
    // its value is bound first and the outer filter's placeholder follows it.
    let (sql, params) = SelectRenderUser::query()
        .select_subquery(
            SelectRenderAccount::query()
                .select(vec!["id"])
                .where_eq("user_name_field", "o'brien")
                .limit(1),
            "account_id",
        )
        .where_eq("name", "ada")
        .view()
        .build_select_sql_with_params_for_db(DatabaseType::Postgres)
        .unwrap();

    assert_eq!(
        sql,
        "SELECT (SELECT \"select_render_accounts\".\"id\" FROM \"select_render_accounts\" WHERE \"user_name\" = $1 LIMIT 1) AS \"account_id\" FROM \"select_render_users\" WHERE \"name\" = $2"
    );
    assert_eq!(
        params,
        vec![
            Value::String(Some("o'brien".to_string())),
            Value::String(Some("ada".to_string())),
        ]
    );
}

#[test]
fn test_lock_for_update_closes_the_statement_and_survives_a_fragment() {
    let locked = || {
        SelectRenderUser::query()
            .where_eq("name", "ada")
            .lock_for_update()
    };

    let (sql, _) = locked()
        .limit(1)
        .view()
        .build_select_sql_with_params_for_db(DatabaseType::MySQL)
        .unwrap();
    assert_eq!(
        sql,
        "SELECT `select_render_users`.`id`, `select_render_users`.`name` FROM `select_render_users` WHERE `name` = ? LIMIT 1 FOR UPDATE"
    );
    // SQLite has no row locks and no FOR UPDATE syntax.
    let (sql, _) = locked()
        .view()
        .build_select_sql_with_params_for_db(DatabaseType::SQLite)
        .unwrap();
    assert!(!sql.contains("FOR UPDATE"), "{sql}");

    // PostgreSQL refuses FOR UPDATE next to an aggregate, so a locked count
    // locks the rows it reads through a derived table.
    let (sql, _) = locked()
        .view()
        .build_count_sql_with_params_for_db(DatabaseType::Postgres)
        .unwrap();
    assert_eq!(
        sql,
        "SELECT COUNT(*) AS count FROM (SELECT \"select_render_users\".\"id\", \"select_render_users\".\"name\" FROM \"select_render_users\" WHERE \"name\" = $1 FOR UPDATE) AS \"tideorm_count_subquery\""
    );

    let fragment = SelectRenderUser::query().lock_for_update().consolidate();
    assert!(!fragment.is_empty());
    let (sql, _) = SelectRenderUser::query()
        .apply(&fragment)
        .view()
        .build_select_sql_with_params_for_db(DatabaseType::Postgres)
        .unwrap();
    assert!(sql.ends_with(" FOR UPDATE"), "{sql}");
}

#[test]
fn test_lock_options_render_in_each_dialect() {
    let rendered = |query: crate::query::QueryBuilder<SelectRenderUser>, db_type| {
        query
            .limit(1)
            .view()
            .build_select_sql_with_params_for_db(db_type)
            .unwrap()
            .0
    };
    let query = SelectRenderUser::query;
    for (query, db_type, tail) in [
        (
            query().lock_for_update().skip_locked(),
            DatabaseType::Postgres,
            " LIMIT 1 FOR UPDATE SKIP LOCKED",
        ),
        (
            query().lock_for_share().nowait(),
            DatabaseType::Postgres,
            " LIMIT 1 FOR SHARE NOWAIT",
        ),
        (
            query().lock_for_share().skip_locked(),
            DatabaseType::MySQL,
            " LIMIT 1 FOR SHARE SKIP LOCKED",
        ),
        (
            query().nowait().lock_for_share(),
            DatabaseType::MariaDB,
            " LIMIT 1 LOCK IN SHARE MODE NOWAIT",
        ),
        (
            query().lock_for_no_key_update().skip_locked(),
            DatabaseType::Postgres,
            " LIMIT 1 FOR NO KEY UPDATE SKIP LOCKED",
        ),
        (
            query().lock_for_no_key_update(),
            DatabaseType::SQLite,
            " LIMIT 1",
        ),
        // The stronger lock wins, whichever is called first.
        (
            query().lock_for_no_key_update().lock_for_share(),
            DatabaseType::Postgres,
            " LIMIT 1 FOR NO KEY UPDATE",
        ),
        (
            query().lock_for_no_key_update().lock_for_update(),
            DatabaseType::Postgres,
            " LIMIT 1 FOR UPDATE",
        ),
        (
            query().lock_for_update().lock_for_share(),
            DatabaseType::Postgres,
            " LIMIT 1 FOR UPDATE",
        ),
        (
            query().lock_for_share().lock_for_update(),
            DatabaseType::Postgres,
            " LIMIT 1 FOR UPDATE",
        ),
        (
            query().lock_for_share().skip_locked(),
            DatabaseType::SQLite,
            " LIMIT 1",
        ),
    ] {
        let sql = rendered(query, db_type);
        assert!(sql.ends_with(tail), "{db_type:?}: {sql}");
    }

    for db_type in [DatabaseType::MySQL, DatabaseType::MariaDB] {
        let error = query()
            .lock_for_no_key_update()
            .view()
            .build_select_sql_with_params_for_db(db_type)
            .unwrap_err();
        assert!(error.to_string().contains("FOR NO KEY UPDATE"), "{error}");
    }

    let error = query().skip_locked().validate().unwrap_err();
    assert!(error.to_string().contains("lock_for_update()"), "{error}");

    let fragment = query().lock_for_share().nowait().consolidate();
    assert!(!fragment.is_empty());
    let sql = rendered(
        query().lock_for_update().apply(&fragment),
        DatabaseType::Postgres,
    );
    assert!(sql.ends_with(" FOR UPDATE NOWAIT"), "{sql}");
}

/// The page size is written into the SQL and the offset bound after every
/// other value, so each page of a paged query reuses one prepared statement.
/// An offset without a limit takes each backend's way to write no limit.
#[test]
fn test_offset_is_bound_last_and_the_limit_written_in() {
    let (sql, params) = SelectRenderUser::query()
        .where_eq("name", "ada")
        .limit(20)
        .offset(40)
        .view()
        .build_select_sql_with_params_for_db(DatabaseType::Postgres)
        .unwrap();
    assert!(sql.ends_with(" LIMIT 20 OFFSET $2"), "{sql}");
    assert_eq!(params.last(), Some(&Value::BigUnsigned(Some(40))));

    let (sql, params) = SelectRenderUser::query()
        .offset(40)
        .view()
        .build_select_sql_with_params_for_db(DatabaseType::SQLite)
        .unwrap();
    assert!(sql.ends_with(" LIMIT -1 OFFSET ?"), "{sql}");
    assert_eq!(params, vec![Value::BigUnsigned(Some(40))]);

    let preview = SelectRenderUser::query()
        .limit(20)
        .offset(40)
        .view()
        .build_select_sql_for_db(DatabaseType::MySQL);
    assert!(preview.ends_with(" LIMIT 20 OFFSET 40"), "{preview}");

    for (db_type, page) in [
        (DatabaseType::Postgres, "\"select_render_users\" OFFSET 40"),
        (DatabaseType::SQLite, " LIMIT -1 OFFSET 40"),
        (DatabaseType::MySQL, " LIMIT 18446744073709551615 OFFSET 40"),
    ] {
        let preview = SelectRenderUser::query()
            .offset(40)
            .view()
            .build_select_sql_for_db(db_type);
        assert!(preview.ends_with(page), "{db_type:?}: {preview}");
    }
}

/// A long list is one array parameter on PostgreSQL and one JSON value on
/// SQLite, so it fits under every parameter limit; a short one stays `IN (..)`.
#[test]
fn test_long_lists_bind_one_parameter_where_the_backend_can() {
    let names: Vec<String> = (0..1_500).map(|i| format!("name{i}")).collect();

    let (sql, params) = SelectRenderUser::query()
        .where_in("name", names.clone())
        .view()
        .build_select_sql_with_params_for_db(DatabaseType::Postgres)
        .unwrap();
    assert!(sql.contains(r#""name" = ANY($1)"#), "{sql}");
    assert_eq!(params.len(), 1);

    let (sql, params) = SelectRenderUser::query()
        .where_not_in("name", names.clone())
        .view()
        .build_select_sql_with_params_for_db(DatabaseType::SQLite)
        .unwrap();
    assert!(
        sql.contains(r#""name" NOT IN (SELECT value FROM json_each(?))"#),
        "{sql}"
    );
    assert_eq!(params.len(), 1);

    let (sql, params) = SelectRenderUser::query()
        .where_in("name", names[..3].to_vec())
        .view()
        .build_select_sql_with_params_for_db(DatabaseType::Postgres)
        .unwrap();
    assert!(sql.contains(r#""name" IN ($1, $2, $3)"#), "{sql}");
    assert_eq!(params.len(), 3);
}

#[test]
fn test_random_and_nulls_last_orders_render_per_backend() {
    for (db_type, random) in [
        (DatabaseType::Postgres, "ORDER BY RANDOM() ASC"),
        (DatabaseType::SQLite, "ORDER BY RANDOM() ASC"),
        (DatabaseType::MySQL, "ORDER BY RAND() ASC"),
        (DatabaseType::MariaDB, "ORDER BY RAND() ASC"),
    ] {
        let sql = SelectRenderUser::query()
            .in_random_order()
            .view()
            .build_select_sql_for_db(db_type);
        assert!(sql.ends_with(random), "{sql}");

        let sql = SelectRenderUser::query()
            .order_nulls_last("name", crate::query::Order::Asc)
            .view()
            .build_select_sql_for_db(db_type);
        let rank = sql.find("THEN 0 ELSE 1 END").expect("a NULL rank");
        assert!(sql[..rank].contains("IS NULL"), "{sql}");
        assert!(sql[rank..].contains("DESC"), "{sql}");
        assert!(sql.ends_with("ASC"), "{sql}");
    }
}
