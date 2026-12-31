//! ORDER BY terms that are expressions, which an `order_by()` string cannot
//! carry: an [`Expression`] given to [`QueryBuilder::order_by`],
//! [`QueryBuilder::in_order_of`], [`QueryBuilder::order_by_related_count`],
//! [`QueryBuilder::order_by_aggregate`], [`QueryBuilder::order_nulls_last`]
//! and [`QueryBuilder::in_random_order`].

use std::hash::{Hash, Hasher};

use super::*;
use crate::columns::{ColumnValue, ConditionOwner, IntoColumnName};
use crate::config::DatabaseType;
use crate::internal::Value;
use crate::orm::sql_builder::{CaseStatement, Expr, ExprTrait, Func};
use crate::query::builder::{bound_order_entry, split_direction};
use crate::query::expression::{Expression, IntoExpression};

/// An ORDER BY term [`Clauses::order_terms`](crate::query::clauses::Clauses)
/// holds, which the query's `order_by` list names by its index.
#[derive(Debug, Clone)]
pub(crate) enum OrderTerm {
    /// The position of `column`'s value among `values`:
    /// `CASE WHEN column = v0 THEN 0 WHEN column = v1 THEN 1 .. ELSE n END`.
    Position { column: String, values: Vec<Value> },
    /// How many related rows the outer row has, as a correlated count.
    Count(Subquery),
    /// The value of an expression `order_by()` was given. One a `group_by()`
    /// was given too orders the groups by that value.
    Expression(Expression),
    /// An aggregate of each group.
    Aggregate(Aggregate),
    /// 0 where the value is NULL and 1 elsewhere, so descending puts NULLs
    /// last. The `order_by` entry after it orders by the value, and checks it.
    NullRank(Expression),
    /// Trusted SQL whose `?` placeholders bind `values`.
    Raw { sql: String, values: Vec<Value> },
    /// The backend's random number function.
    Random,
}

impl OrderTerm {
    /// Hash the term into a cache key, values included.
    pub(crate) fn hash_into<H: Hasher>(&self, hasher: &mut H) {
        match self {
            Self::Position { column, values } => {
                column.hash(hasher);
                for value in values {
                    value.hash_binding(hasher);
                }
            }
            Self::Count(subquery) => subquery.hash_into(hasher),
            Self::Expression(value) => ("value", value).hash(hasher),
            Self::Aggregate(aggregate) => ("aggregate", aggregate).hash(hasher),
            Self::NullRank(value) => ("nulls", value).hash(hasher),
            Self::Raw { sql, values } => {
                ("raw", sql).hash(hasher);
                for value in values {
                    value.hash_binding(hasher);
                }
            }
            Self::Random => "random".hash(hasher),
        }
    }

    /// The term for `debug()`, without its values.
    pub(crate) fn describe(&self) -> String {
        match self {
            Self::Position { column, values } => {
                format!("position of {column} among {} values", values.len())
            }
            Self::Count(subquery) => subquery.to_string(),
            Self::Expression(value) => QueryView::describe_expression(value, true),
            Self::Aggregate(aggregate) => aggregate.describe(),
            Self::NullRank(value) => {
                format!(
                    "{} IS NOT NULL",
                    QueryView::describe_expression(value, true)
                )
            }
            Self::Raw { sql, .. } => sql.clone(),
            Self::Random => "random".to_string(),
        }
    }

    /// The subquery the term embeds, if any.
    pub(crate) fn subquery(&self) -> Option<&Subquery> {
        match self {
            Self::Count(subquery) => Some(subquery),
            Self::Position { .. }
            | Self::Expression(_)
            | Self::Aggregate(_)
            | Self::NullRank(_)
            | Self::Raw { .. }
            | Self::Random => None,
        }
    }
}

impl<M: Model> QueryBuilder<M> {
    /// Keep the rows whose `column` holds one of `values`, ordered as
    /// `values` lists them: `where_in(column, values)` plus an ORDER BY of
    /// each row's position in the list, so `in_order_of(Task::STATUS,
    /// ["urgent", "open", "done"])` reads the urgent tasks first.
    ///
    /// A value matches as `where_in` matches it (a `None` the rows holding
    /// NULL). The values are bound as `where_in` binds them, and once more
    /// each in the ordering, so a list of many thousands of values can pass
    /// the backend's bind-parameter limit. Further ordering (`order_desc(..)`
    /// after it) sorts the rows that share a value. With no values, no row
    /// matches. A union refuses it: a union's order names its result's
    /// columns only.
    ///
    /// ```
    /// use tideorm::prelude::*;
    /// # #[tideorm::model(table = "tasks")]
    /// # struct Task { #[tideorm(primary_key)] id: i64, status: String }
    /// Task::query()
    ///     .in_order_of(Task::STATUS, ["urgent", "open", "done"])
    ///     .order_asc(Task::ID)
    ///     .validate()
    ///     .unwrap();
    /// ```
    pub fn in_order_of<C, V>(mut self, column: C, values: impl IntoIterator<Item = V>) -> Self
    where
        C: ColumnValue<V>,
    {
        let values: Vec<Value> = values
            .into_iter()
            .map(|value| C::convert_value(value).into())
            .collect();
        let condition = Self::condition(
            &column,
            Operator::In,
            ConditionValue::list(values.iter().cloned()),
        );
        let column = condition.column.clone();
        self.clauses.conditions.push(condition);
        if values.is_empty() {
            return self;
        }
        self.push_order_term(OrderTerm::Position { column, values }, Order::Asc)
    }

    /// Order the rows by how many related `R` rows `constrain` keeps for
    /// each, as [`where_has`](Self::where_has) relates them: `foreign_key`
    /// is `R`'s column holding this model's `local_key`. `R`'s soft-delete
    /// scope applies, and a row with no related rows counts 0.
    ///
    /// ```
    /// use tideorm::prelude::*;
    /// # #[tideorm::model(table = "users")]
    /// # struct User { #[tideorm(primary_key)] id: i64, name: String }
    /// # #[tideorm::model(table = "posts")]
    /// # struct Post { #[tideorm(primary_key)] id: i64, user_id: i64, published: bool }
    /// // The authors with the most published posts first.
    /// User::query()
    ///     .order_by_related_count::<Post>(Post::USER_ID, User::ID, Order::Desc, |posts| {
    ///         posts.where_eq(Post::PUBLISHED, true)
    ///     })
    ///     .validate()
    ///     .unwrap();
    /// ```
    pub fn order_by_related_count<R: Model>(
        mut self,
        foreign_key: impl IntoColumnName,
        local_key: impl IntoColumnName,
        order: Order,
        constrain: impl FnOnce(QueryBuilder<R>) -> QueryBuilder<R>,
    ) -> Self {
        let method = "order_by_related_count";
        let related = constrain(self.related_query::<R>());
        let Some(correlation) = self.counted_correlation(
            method,
            foreign_key.column_name(),
            local_key.column_name(),
            &related,
        ) else {
            return self;
        };
        self.push_order_term(
            OrderTerm::Count(Subquery::count(correlation, related)),
            order,
        )
    }

    /// Order by `column` with its NULLs last on every backend, whichever the
    /// direction: left to itself PostgreSQL sorts NULL as the largest value,
    /// MySQL, MariaDB and SQLite as the smallest.
    ///
    /// The column, or the [`Expression`], is named and checked as
    /// [`order_by`](Self::order_by) takes it, another model's typed column
    /// included. The NULL test is an expression in the ORDER BY, so a
    /// `distinct()` query and a `union()` refuse it.
    ///
    /// ```
    /// use tideorm::prelude::*;
    /// # #[tideorm::model(table = "tasks")]
    /// # struct Task { #[tideorm(primary_key)] id: i64, due_at: Option<chrono::DateTime<chrono::Utc>> }
    /// Task::query()
    ///     .order_nulls_last(Task::DUE_AT, Order::Asc)
    ///     .validate()
    ///     .unwrap();
    /// ```
    pub fn order_nulls_last(self, column: impl IntoExpression, order: Order) -> Self {
        match column.__column(Some(crate::columns::model_table::<M>())) {
            Some(written) => {
                let name = split_direction(&written).map_or(written.as_str(), |(name, _)| name);
                let ranked = Expression::column(M::own_column_name(name).unwrap_or(name));
                self.push_order_term(OrderTerm::NullRank(ranked), Order::Desc)
                    .order_by(written, order)
            }
            None => {
                let value = column.into_expression();
                self.push_order_term(OrderTerm::NullRank(value.clone()), Order::Desc)
                    .order_by(value, order)
            }
        }
    }

    /// Order the groups of a [`group_by()`](Self::group_by) query by an
    /// aggregate of each: the largest count first, or the smallest sum.
    ///
    /// It works with
    /// [`aggregates_per_group()`](Self::aggregates_per_group), whether or not
    /// that computes the same aggregate, and with a raw grouped select. Groups
    /// with equal values come in no order of their own, so add a second key
    /// when `limit()` or `offset()` cuts the list. Without `group_by()` the
    /// query fails.
    ///
    /// ```
    /// use tideorm::prelude::*;
    /// # #[tideorm::model(table = "sales")]
    /// # struct Sale { #[tideorm(primary_key)] id: i64, region: String, price: i64, quantity: i64 }
    /// Sale::query()
    ///     .group_by(Sale::REGION)
    ///     .order_by_aggregate(Aggregate::sum(Sale::PRICE * Sale::QUANTITY), Order::Desc)
    ///     .order_asc(Sale::REGION)
    ///     .validate()
    ///     .unwrap();
    /// ```
    pub fn order_by_aggregate(self, aggregate: Aggregate, order: Order) -> Self {
        self.push_order_term(OrderTerm::Aggregate(aggregate), order)
    }

    /// Order the rows at random, by the backend's own function (`RANDOM()` on
    /// PostgreSQL and SQLite, `RAND()` on MySQL and MariaDB).
    ///
    /// The database draws a number for every matching row and sorts them all,
    /// so it suits small sets, usually with `limit()`. Every statement draws
    /// again, so `page()` and `paginate()` can repeat or skip rows from one
    /// page to the next, and `chunk()`, `stream()` and `cursor_paginate()`
    /// refuse it, as any order but the primary key's. A `distinct()` query and
    /// a `union()` refuse it too.
    ///
    /// ```
    /// use tideorm::prelude::*;
    /// # #[tideorm::model(table = "posts")]
    /// # struct Post { #[tideorm(primary_key)] id: i64 }
    /// Post::query().in_random_order().limit(3).validate().unwrap();
    /// ```
    pub fn in_random_order(self) -> Self {
        self.push_order_term(OrderTerm::Random, Order::Asc)
    }

    pub(super) fn push_order_term(mut self, term: OrderTerm, order: Order) -> Self {
        let index = self.clauses.order_terms.len();
        self.clauses.order_terms.push(term);
        self.clauses
            .order_by
            .push((bound_order_entry(index), order));
        self
    }
}

impl<'a> QueryView<'a> {
    /// The ORDER BY expression of the term at `index`.
    pub(in crate::query) fn order_term_expr(
        &self,
        db_type: DatabaseType,
        index: usize,
    ) -> Result<Expr> {
        let term = self.clauses.order_terms.get(index).ok_or_else(|| {
            crate::Error::internal(format!("ORDER BY term {index} is missing from the query"))
        })?;
        let qualify_own = self.qualifies_own();
        Ok(match term {
            OrderTerm::Position { column, values } => {
                let expr = self.column_expr(db_type, column);
                let column_type = self.column_type(column);
                let json = self.is_json_column(column);
                let column_sql = json.then(|| self.condition_column_sql(db_type, column));
                // Each value matches as `where_in` matches it; the positions
                // are written, so the list binds its values once more only.
                let mut case = CaseStatement::new();
                for (position, value) in values.iter().enumerate() {
                    let matches = if crate::query::is_sql_null(value)
                        || (!json && crate::query::is_json_null(value))
                    {
                        expr.clone().is_null()
                    } else if let Some(column_sql) = &column_sql {
                        let document = crate::internal::value_document(value);
                        crate::query::QueryView::build_json_equals_expression(
                            db_type, column_sql, &document, false,
                        )
                    } else {
                        expr.clone()
                            .eq(crate::internal::column_value(value, column_type.as_ref()))
                    };
                    case = case.case(matches, Expr::cust(position.to_string()));
                }
                case.finally(Expr::cust(values.len().to_string())).into()
            }
            OrderTerm::Count(subquery) => subquery.render(db_type)?.into(),
            OrderTerm::Expression(value) => match self.group_alias(value) {
                Some(alias) => Expr::cust(db_sql::quote_ident(db_type, alias)),
                None => self.expression_bound(db_type, value, qualify_own)?.into(),
            },
            OrderTerm::Aggregate(aggregate) => QueryView {
                qualify_own: true,
                ..*self
            }
            .aggregate_bound(db_type, aggregate)?
            .into(),
            OrderTerm::NullRank(value) => {
                let is_null = match value.lone_column() {
                    Some(column) => self.column_expr(db_type, column).is_null(),
                    None => {
                        let mut bound = self.expression_bound(db_type, value, qualify_own)?;
                        bound.push(" IS NULL");
                        bound.into()
                    }
                };
                CaseStatement::new()
                    .case(is_null, Expr::cust("0"))
                    .finally(Expr::cust("1"))
                    .into()
            }
            OrderTerm::Raw { sql, values } => db_sql::template_bound(sql, values.clone()).into(),
            OrderTerm::Random => Func::random().into(),
        })
    }
}
