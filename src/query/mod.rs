//! Fluent query builder
//!
//! This module contains the query builder, its condition types, and the SQL
//! rendering and execution pipeline behind model reads and bulk mutations.
//!
//! When a query behaves unexpectedly, the fastest path is usually:
//! - inspect the builder with `debug()`
//! - check whether the builder was invalidated before execution
//! - inspect raw SQL validation errors for unsafe fragments or invalid subqueries
//!
//! Use the fluent builder for normal reads and mutations. Drop to raw SQL only
//! when the builder cannot express the query shape you need, and expect those
//! paths to fail validation earlier if the fragment is unsafe or not shaped like
//! the API expects.

use std::marker::PhantomData;

use crate::model::Model;

mod advanced;
mod builder;
mod clauses;
mod date_filters;
pub(crate) mod db_sql;
mod embedded;
mod expression;
mod filters;
mod or_clauses;
mod outer;
mod predicates;
mod rules;
mod sql;
mod structure;
mod view;

pub use crate::orm::sql_builder::DateUnit;
pub use advanced::{
    Aggregate, AggregateCondition, AggregateOperand, ComputedAggregate, HavingCondition,
};
pub(crate) use advanced::{HavingClause, page_offset};
pub use embedded::Subquery;
pub(crate) use embedded::{Correlation, Embedded, Operand};
pub use expression::{CaseExpression, Expression, ExpressionComparison, IntoExpression};
pub use filters::{
    ConditionValue, LogicalOp, Operator, OrBranchBuilder, OrGroup, Order, SortOrder, WhereCondition,
};
pub(crate) use filters::{
    comparable_value, condition_example, condition_is_vacuous, condition_methods, is_json_null,
    is_sql_null,
};
pub use sql::execution::{
    Chunks, CountingQuery, CursorPage, FoundOrCreated, Paginated, RelatedCounts, RowStream,
    SimplePage,
};
pub use structure::{
    CTE, FrameBound, FrameType, JoinResultConsolidator, JoinType, QueryFragment, WindowFunction,
    WindowFunctionType,
};
pub(crate) use structure::{JoinClause, UnionClause, UnionType};
pub(crate) use view::QueryView;

/// Fluent query builder for TideORM models.
#[derive(Debug, Clone)]
#[must_use = "a query builder does nothing until it is run"]
pub struct QueryBuilder<M: Model> {
    _marker: PhantomData<M>,
    database: Option<crate::database::Database>,
    pub(crate) clauses: clauses::Clauses,
    /// How many `where_has` subqueries over this query's own table enclose it.
    /// Above zero the query reads its table under an alias of its own, so a
    /// qualified column or a nested correlation names this query's row and
    /// not an enclosing one's.
    self_join_depth: usize,
}

#[cfg(test)]
#[path = "../../tests/unit/query_tests.rs"]
mod tests;
