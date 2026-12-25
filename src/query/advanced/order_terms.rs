//! ORDER BY terms that hold values or a subquery, which an `order_by()`
//! string cannot carry: [`QueryBuilder::in_order_of`] and
//! [`QueryBuilder::order_by_related_count`].

use std::hash::{Hash, Hasher};

use super::*;
use crate::columns::{ColumnValue, ConditionOwner, IntoColumnName};
use crate::config::DatabaseType;
use crate::internal::Value;
use crate::orm::sql_builder::{CaseStatement, Expr, ExprTrait};
use crate::query::builder::bound_order_entry;

/// An ORDER BY term [`Clauses::order_terms`](crate::query::clauses::Clauses)
/// holds, which the query's `order_by` list names by its index.
#[derive(Debug, Clone)]
pub(crate) enum OrderTerm {
    /// The position of `column`'s value among `values`:
    /// `CASE WHEN column = v0 THEN 0 WHEN column = v1 THEN 1 .. ELSE n END`.
    Position { column: String, values: Vec<Value> },
    /// How many related rows the outer row has, as a correlated count.
    Count(Subquery),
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
        }
    }

    /// The term for `debug()`, without its values.
    pub(crate) fn describe(&self) -> String {
        match self {
            Self::Position { column, values } => {
                format!("position of {column} among {} values", values.len())
            }
            Self::Count(subquery) => subquery.to_string(),
        }
    }

    /// The subquery the term embeds, if any.
    pub(crate) fn subquery(&self) -> Option<&Subquery> {
        match self {
            Self::Count(subquery) => Some(subquery),
            Self::Position { .. } => None,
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
        let Some(correlation) = self.related_correlation(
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

    /// Order by `column` with its NULLs last on every backend: PostgreSQL
    /// sorts NULL as the largest value, MySQL and SQLite as the smallest.
    pub(crate) fn order_nulls_last(self, column: &str, order: Order) -> Self {
        let column = M::own_column_name(column).unwrap_or(column).to_string();
        // Position 0 for NULL, 1 for any value: descending, NULLs follow.
        let nulls = OrderTerm::Position {
            column: column.clone(),
            values: vec![Value::BigInt(None)],
        };
        self.push_order_term(nulls, Order::Desc)
            .order_by(column, order)
    }

    fn push_order_term(mut self, term: OrderTerm, order: Order) -> Self {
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
                    let matches = if crate::query::is_sql_null(value) {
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
        })
    }
}
