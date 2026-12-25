//! Assertions about what a test left in the database, for application
//! tests: each runs its query and panics with a message naming the table,
//! the filters and what it found when the database does not hold what it
//! asserts. A failed read panics too, with the error.
//!
//! They read through the current connection, so inside a test's
//! transaction they see its uncommitted rows.
//!
//! Run this example with the `sqlite` feature.
//!
//! ```
//! # #[cfg(feature = "sqlite")]
//! # {
//! use tideorm::prelude::*;
//! use tideorm::testing::{assert_database_count, assert_database_has, assert_database_missing};
//! # #[tideorm::model(table = "users")]
//! # struct User { #[tideorm(primary_key, auto_increment)] id: i64, email: String }
//! # tokio::runtime::Runtime::new().unwrap().block_on(async {
//! # TideConfig::init().database("sqlite::memory:").max_connections(1).models::<(User,)>().sync(true).connect().await?;
//! User::create(User { id: 0, email: "ada@example.com".into() }).await?;
//! assert_database_has(User::query().where_eq(User::EMAIL, "ada@example.com")).await;
//! assert_database_missing(User::query().where_eq(User::EMAIL, "grace@example.com")).await;
//! assert_database_count(User::query(), 1).await;
//! # Ok::<(), tideorm::Error>(())
//! # }).unwrap();
//! # }
//! ```

use crate::model::Model;
use crate::query::QueryBuilder;

/// What `query` asks for, for a failure message: its table and its SQL,
/// values written in.
fn described<M: Model>(query: &QueryBuilder<M>) -> String {
    let db_type = query
        .view()
        .db_type_for_sql()
        .unwrap_or(crate::config::DatabaseType::Postgres);
    format!(
        "`{}` matching `{}`",
        M::table_name(),
        query.view().build_select_sql_for_db(db_type)
    )
}

/// The rows `query` counts, or a panic with the read's error.
async fn count_of<M: Model>(query: QueryBuilder<M>, assertion: &str) -> u64 {
    let description = described(&query);
    match query.count().await {
        Ok(count) => count,
        Err(error) => panic!("{assertion}: reading {description} failed: {error}"),
    }
}

/// Assert that `query` matches at least one row.
pub async fn assert_database_has<M: Model>(query: QueryBuilder<M>) {
    let description = described(&query);
    let count = count_of(query, "assert_database_has").await;
    assert!(
        count > 0,
        "assert_database_has: expected a row of {description}, found none"
    );
}

/// Assert that `query` matches no row.
pub async fn assert_database_missing<M: Model>(query: QueryBuilder<M>) {
    let description = described(&query);
    let count = count_of(query, "assert_database_missing").await;
    assert!(
        count == 0,
        "assert_database_missing: expected no row of {description}, found {count}"
    );
}

/// Assert that `query` matches exactly `expected` rows.
pub async fn assert_database_count<M: Model>(query: QueryBuilder<M>, expected: u64) {
    let description = described(&query);
    let count = count_of(query, "assert_database_count").await;
    assert!(
        count == expected,
        "assert_database_count: expected {expected} rows of {description}, found {count}"
    );
}

/// Assert that `model`'s row exists and is not soft-deleted.
pub async fn assert_model_exists<M: Model>(model: &M) {
    let key = M::primary_key_display(&model.primary_key());
    let count = count_of(model_row(model), "assert_model_exists").await;
    assert!(
        count > 0,
        "assert_model_exists: expected the `{}` row with {key}, found none",
        M::table_name()
    );
}

/// Assert that `model`'s row is gone, or soft-deleted on a soft-delete
/// model: no read finds it.
pub async fn assert_model_missing<M: Model>(model: &M) {
    let key = M::primary_key_display(&model.primary_key());
    let count = count_of(model_row(model), "assert_model_missing").await;
    assert!(
        count == 0,
        "assert_model_missing: expected no `{}` row with {key}, found one",
        M::table_name()
    );
}

/// Assert that `model`'s row is still there, soft-deleted.
pub async fn assert_soft_deleted<M: Model>(model: &M) {
    let key = M::primary_key_display(&model.primary_key());
    assert!(
        M::soft_delete_enabled(),
        "assert_soft_deleted: `{}` has no soft delete",
        M::table_name()
    );
    let count = count_of(model_row(model).only_trashed(), "assert_soft_deleted").await;
    assert!(
        count > 0,
        "assert_soft_deleted: expected the `{}` row with {key} in the trash, found none there",
        M::table_name()
    );
}

/// The query for `model`'s row, by its primary key.
fn model_row<M: Model>(model: &M) -> QueryBuilder<M> {
    M::primary_key_names()
        .iter()
        .zip(M::primary_key_values(&model.primary_key()))
        .fold(M::query(), |query, (name, value)| {
            query.where_eq(*name, value)
        })
}
