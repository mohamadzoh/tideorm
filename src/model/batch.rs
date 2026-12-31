//! Bulk `UPDATE` in a single statement.
//!
//! [`BatchUpdateBuilder`] writes columns, not models: no rows are loaded and no
//! callbacks or validations run. Use it for maintenance writes that would be
//! wasteful as a load-modify-save loop; use `Model::save()` when the model's own
//! lifecycle matters.

use crate::columns::IntoColumnName;
use crate::error::{Error, Result};
use crate::internal::sql_safety::quote_ident;
use crate::query::{Expression, IntoExpression, OrGroup, QueryBuilder, WhereCondition};

use super::Model;

mod builder_setup_filters;
mod sql_execution;
mod validation_helpers;

/// Builder for batch update operations.
///
/// # Soft-delete scope
///
/// Like [`crate::query::QueryBuilder`], a batch update leaves soft-deleted
/// rows out; [`BatchUpdateBuilder::with_trashed`] reaches them too, for a
/// backfill or a scrub that must cover the trash. An update started from a
/// query with [`QueryBuilder::update_all`](crate::query::QueryBuilder::update_all)
/// keeps that query's scope.
pub struct BatchUpdateBuilder<M: Model> {
    _marker: std::marker::PhantomData<M>,
    updates: std::collections::HashMap<String, UpdateValue>,
    /// Filters ANDed together.
    conditions: Vec<WhereCondition>,
    /// The group every `or_where_*` call joins, ANDed with `conditions`.
    or_group: OrGroup,
    limit_value: Option<u64>,
    /// Whether soft-deleted rows are in scope, when the update chose: by
    /// default they are, except for an update started from a query, which
    /// keeps that query's scope.
    include_trashed: Option<bool>,
    /// The query an update started from, whose filters, scope and database
    /// it keeps.
    base: Option<QueryBuilder<M>>,
    /// Why the update cannot run, recorded by a setter given a value SQL
    /// cannot hold and reported when the update runs.
    invalid_reason: Option<String>,
}

/// What a batch update writes into one column.
///
/// Most variants describe an assignment computed *by the database* from the
/// column's current value, so the update stays a single statement and does not
/// have to read rows first. That also means these never run model callbacks or
/// validations — a batch update writes columns, not models.
///
/// The [`BatchUpdateBuilder`] setters ([`set`](BatchUpdateBuilder::set),
/// [`increment`](BatchUpdateBuilder::increment), and friends) build each
/// variant; [`set_value`](BatchUpdateBuilder::set_value) takes one built at
/// run time.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum UpdateValue {
    /// Assign a literal value, bound as a parameter. A `None` of any type is
    /// SQL NULL; the JSON `null` document is NULL too, except in a JSON column.
    Value(crate::DbValue),
    /// Assign a raw SQL expression, spliced into the statement verbatim.
    ///
    /// Nothing escapes or validates the string, so it must never contain
    /// user-controlled input. Written by
    /// [`set_trusted_raw`](BatchUpdateBuilder::set_trusted_raw).
    UnsafeRaw(String),
    /// Assign a value computed from the row's columns as they were before the
    /// update. Written by [`set_from`](BatchUpdateBuilder::set_from).
    Expression(Expression),
    /// Add to the column's current value (`col = col + n`): an integer, a
    /// float or a `Decimal`.
    Increment(crate::DbValue),
    /// Subtract from the column's current value (`col = col - n`): an
    /// integer, a float or a `Decimal`.
    Decrement(crate::DbValue),
    /// Multiply the column's current value (`col = col * n`).
    Multiply(f64),
    /// Divide the column's current value (`col = col / n`).
    ///
    /// A divisor of zero is left to the backend, which typically errors.
    Divide(f64),
    /// Append a value to an array or JSON array column.
    ///
    /// Rendered with the backend's own function: `array_append` on PostgreSQL,
    /// `JSON_ARRAY_APPEND` on MySQL/MariaDB, `json_insert` on SQLite.
    ArrayAppend(crate::DbValue),
    /// Remove matching entries from an array or JSON array column.
    ///
    /// Every backend removes every match.
    ArrayRemove(crate::DbValue),
    /// Set one path inside a JSON column, leaving the rest of the document alone.
    ///
    /// The path is `$` followed by `.key`, `."any key"`, `['any key']` or
    /// `[index]` steps; anything else is rejected when the SQL is built.
    JsonSet(String, crate::DbValue),
    /// Replace the column only where it is currently `NULL` (`col = COALESCE(col, default)`).
    ///
    /// This is the backfill variant: rows that already hold a value keep it.
    Coalesce(crate::DbValue),
}

impl<M: Model> Default for BatchUpdateBuilder<M> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
#[path = "../../tests/unit/model_batch_tests.rs"]
mod tests;
