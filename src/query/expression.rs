//! Values the database computes from a row: arithmetic on columns, `COALESCE`
//! and `CASE`.

use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::{Add, Mul, Sub};

use super::{ConditionValue, Operator, OrGroup, QueryView, WhereCondition, comparable_value};
use crate::columns::{
    Column, ColumnCondition, IntoColumnName, column_reference, unqualified_own_column,
};
use crate::internal::Value;
use crate::orm::sql_builder::{BucketZone, DateUnit};

mod date_buckets;

/// A value the database computes from a row's columns.
///
/// `+`, `-` and `*` work on typed columns, numbers and other expressions, a
/// typed column has [`coalesce()`](Column::coalesce), and
/// [`Expression::when`] writes a `CASE`. Comparing an expression gives a
/// condition for `where_col()`. [`bucket_in()`](Self::bucket_in) cuts a date or
/// a timestamp to the day, month or year it falls in.
///
/// A string names a column, as everywhere in a query; a text value is written
/// with [`Expression::value`]. Values are bound, never written into the SQL.
///
/// ```
/// use tideorm::prelude::*;
/// # #[tideorm::model(table = "orders")]
/// # struct Order { #[tideorm(primary_key)] id: i64, price: i64, quantity: i64, paid: i64, status: String }
/// Order::query()
///     .where_col((Order::PRICE * Order::QUANTITY - Order::PAID).gt(0))
///     .validate()?;
///
/// let owed = Expression::when(|order| order.where_eq(Order::STATUS, "open"), Order::PRICE)
///     .otherwise(0);
/// Order::query().where_col(owed.gte(100)).validate()?;
/// # Ok::<(), tideorm::Error>(())
/// ```
///
/// Arithmetic takes numbers only, and there is no division: integers divide
/// to an integer on some databases and to a fraction on others. A result past
/// what the column's type holds is an error on PostgreSQL, MySQL and MariaDB,
/// as is one below zero from unsigned MySQL columns; SQLite, which has no
/// decimal arithmetic, computes decimals as floats. An encrypted column cannot
/// be part of an expression.
#[derive(Debug, Clone)]
#[must_use = "an expression computes nothing until a query or an update takes it"]
pub struct Expression(pub(crate) ExpressionNode);

#[derive(Debug, Clone)]
pub(crate) enum ExpressionNode {
    /// A column, as [`column_reference`] names it.
    Column(String),
    Value(Value),
    /// Why a value given cannot be bound.
    Invalid(String),
    /// `(left <operator> right)`.
    Arithmetic(Box<Expression>, &'static str, Box<Expression>),
    Coalesce(Vec<Expression>),
    Case {
        arms: Vec<(OrGroup, Expression)>,
        /// The value where no arm holds, NULL without one.
        otherwise: Option<Box<Expression>>,
    },
    /// The first day of the `unit` the moment `of` falls in, in `zone`.
    Bucket {
        of: Box<Expression>,
        unit: DateUnit,
        zone: BucketZone,
    },
    /// The number 1, written into the SQL: what a filtered count counts.
    One,
}

/// What an [`Expression`] is made of: a column, by name or typed, a number, a
/// boolean, or another expression.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a column, a number or an expression",
    note = "write any other value, text included, with `Expression::value(..)`"
)]
pub trait IntoExpression {
    /// The expression this stands for.
    fn into_expression(self) -> Expression;

    /// The column this names, as a query of `own_table` refers to it; `None`
    /// for anything computed.
    #[doc(hidden)]
    fn __column(&self, _own_table: Option<(&str, Option<&str>)>) -> Option<String> {
        None
    }
}

impl<C: IntoColumnName> IntoExpression for C {
    fn into_expression(self) -> Expression {
        Expression::column(self)
    }

    fn __column(&self, own_table: Option<(&str, Option<&str>)>) -> Option<String> {
        Some(column_reference(self, own_table))
    }
}

impl IntoExpression for Expression {
    fn into_expression(self) -> Expression {
        self
    }

    fn __column(&self, own_table: Option<(&str, Option<&str>)>) -> Option<String> {
        self.lone_column()
            .map(|column| unqualified_own_column(column.to_string(), own_table))
    }
}

macro_rules! value_expressions {
    ($($ty:ty),+) => {$(
        impl IntoExpression for $ty {
            fn into_expression(self) -> Expression {
                Expression::value(self)
            }
        }
    )+};
}
value_expressions!(
    bool,
    i8,
    i16,
    i32,
    i64,
    u8,
    u16,
    u32,
    u64,
    f32,
    f64,
    rust_decimal::Decimal
);

impl Expression {
    /// A column's value: how a comparison or arithmetic starts from a column
    /// named by a string.
    ///
    /// ```
    /// use tideorm::prelude::*;
    /// # #[tideorm::model(table = "orders")]
    /// # struct Order { #[tideorm(primary_key)] id: i64, price: i64, paid: i64 }
    /// Order::query()
    ///     .where_col(Expression::column("paid").lt(Order::PRICE - 10))
    ///     .validate()
    ///     .unwrap();
    /// ```
    pub fn column(column: impl IntoColumnName) -> Self {
        Self(ExpressionNode::Column(column_reference(&column, None)))
    }

    /// A value, bound as a query parameter: text, a date, anything a column
    /// can hold. Beside a column it is read as the column's type.
    ///
    /// ```
    /// use tideorm::prelude::*;
    /// # #[tideorm::model(table = "users")]
    /// # struct User { #[tideorm(primary_key)] id: i64, nickname: Option<String> }
    /// User::query()
    ///     .where_col(User::NICKNAME.coalesce(Expression::value("-")).ne(Expression::value("-")))
    ///     .validate()
    ///     .unwrap();
    /// ```
    pub fn value(value: impl Into<crate::DbValue>) -> Self {
        Self(match comparable_value(value) {
            Ok(value) => ExpressionNode::Value(value),
            Err(reason) => ExpressionNode::Invalid(reason),
        })
    }

    /// A `CASE`: `then` for the rows `condition` keeps. Add further arms with
    /// [`when()`](CaseExpression::when), tried in order, and end with
    /// [`otherwise()`](CaseExpression::otherwise); without it the rows no arm
    /// keeps get NULL.
    ///
    /// `condition` adds filters that must all hold, as in
    /// [`where_all()`](crate::query::QueryBuilder::where_all).
    ///
    /// ```
    /// use tideorm::prelude::*;
    /// # #[tideorm::model(table = "users")]
    /// # struct User { #[tideorm(primary_key)] id: i64, age: i32, member: bool }
    /// let price = Expression::when(|user| user.where_lt(User::AGE, 12), 0)
    ///     .when(|user| user.where_eq(User::MEMBER, true), 5)
    ///     .otherwise(10);
    /// User::query().where_col(price.gt(4)).validate().unwrap();
    /// ```
    pub fn when(
        condition: impl FnOnce(OrGroup) -> OrGroup,
        then: impl IntoExpression,
    ) -> CaseExpression {
        CaseExpression { arms: Vec::new() }.when(condition, then)
    }

    /// This value, or `other` where it is NULL.
    ///
    /// ```
    /// use tideorm::prelude::*;
    /// # #[tideorm::model(table = "users")]
    /// # struct User { #[tideorm(primary_key)] id: i64, nickname: Option<String>, name: String }
    /// let shown = User::NICKNAME.coalesce(User::NAME);
    /// User::query().where_col(shown.eq(Expression::value("Ada"))).validate().unwrap();
    /// ```
    pub fn coalesce(self, other: impl IntoExpression) -> Self {
        let other = other.into_expression();
        Self(match self.0 {
            ExpressionNode::Coalesce(mut values) => {
                values.push(other);
                ExpressionNode::Coalesce(values)
            }
            node => ExpressionNode::Coalesce(vec![Self(node), other]),
        })
    }

    fn arithmetic(self, operator: &'static str, other: impl IntoExpression) -> Self {
        Self(ExpressionNode::Arithmetic(
            Box::new(self),
            operator,
            Box::new(other.into_expression()),
        ))
    }

    fn compare(self, operator: Operator, other: impl IntoExpression) -> ColumnCondition {
        WhereCondition {
            column: String::new(),
            operator,
            value: ConditionValue::Expression(ExpressionComparison {
                left: self,
                right: other.into_expression(),
            }),
        }
    }

    /// The column this is, when it is nothing else.
    pub(crate) fn lone_column(&self) -> Option<&str> {
        match &self.0 {
            ExpressionNode::Column(column) => Some(column),
            _ => None,
        }
    }

    /// The value this is, when it is nothing else.
    pub(crate) fn lone_value(&self) -> Option<&Value> {
        match &self.0 {
            ExpressionNode::Value(value) => Some(value),
            _ => None,
        }
    }

    /// The columns this expression reads outside its `CASE` conditions.
    pub(crate) fn columns(&self) -> Vec<&str> {
        let mut columns = Vec::new();
        self.visit(&mut |node| {
            if let ExpressionNode::Column(column) = node {
                columns.push(column.as_str());
            }
        });
        columns
    }

    /// Every column this expression reads, those of its `CASE` conditions
    /// included; `None` when one of those is SQL nothing here can read.
    pub(crate) fn reads(&self) -> Option<Vec<&str>> {
        let mut columns = self.columns();
        let mut conditions = Vec::new();
        self.collect_conditions(&mut conditions);
        for condition in conditions {
            if !condition.column.is_empty() {
                columns.push(&condition.column);
            }
            match &condition.value {
                ConditionValue::Column(other) => columns.push(other),
                ConditionValue::Expression(comparison) => {
                    columns.extend(comparison.left.columns());
                    columns.extend(comparison.right.columns());
                }
                ConditionValue::RawExpr(_)
                | ConditionValue::RawTemplate { .. }
                | ConditionValue::Subquery(_) => return None,
                _ => {}
            }
        }
        Some(columns)
    }

    /// Whether this value can differ from row to row, by a column it reads or
    /// a `CASE` condition that keeps some rows only; `is_vacuous` tells the
    /// conditions that keep every row.
    pub(crate) fn varies(&self, is_vacuous: &dyn Fn(&WhereCondition) -> bool) -> bool {
        let keeps_none = |condition: &WhereCondition| {
            matches!(
                (&condition.operator, &condition.value),
                (Operator::In, ConditionValue::List(values)) if values.is_empty()
            )
        };
        let mut varies = false;
        self.visit(&mut |node| {
            varies |= match node {
                ExpressionNode::Column(_) => true,
                ExpressionNode::Case { arms, .. } => arms.iter().any(|(condition, _)| {
                    let mut conditions = Vec::new();
                    condition.collect_conditions(&mut conditions);
                    condition.is_restrictive_with(&is_vacuous)
                        && !conditions.into_iter().all(keeps_none)
                }),
                _ => false,
            };
        });
        varies
    }

    /// Whether this value is always one of the booleans it is written with, or
    /// NULL, which SQLite and MySQL hand back as numbers.
    pub(crate) fn is_flag(&self) -> bool {
        let mut values = 0;
        let mut flags = 0;
        self.visit_typed(&mut |node| match node {
            ExpressionNode::Value(Value::Bool(_)) => flags += 1,
            ExpressionNode::Coalesce(_) | ExpressionNode::Case { .. } => {}
            _ => values += 1,
        });
        flags > 0 && values == 0
    }

    /// Whether this value is written without a column or a `CASE` condition,
    /// so that every row has the same one.
    pub(crate) fn is_constant(&self) -> bool {
        let mut constant = true;
        self.visit(&mut |node| {
            constant &= !matches!(
                node,
                ExpressionNode::Column(_) | ExpressionNode::Case { .. }
            );
        });
        constant
    }

    /// Call `visit` with every part of this expression, itself included; the
    /// conditions of a `CASE` are
    /// [`collect_conditions`](Self::collect_conditions)'.
    pub(crate) fn visit<'a>(&'a self, visit: &mut dyn FnMut(&'a ExpressionNode)) {
        visit(&self.0);
        if let ExpressionNode::Bucket { of, .. } = &self.0 {
            of.visit(visit);
        }
        for part in self.parts() {
            part.visit(visit);
        }
    }

    /// [`visit`](Self::visit) the parts that hold a value of this expression's
    /// own type: all but what a date bucket is taken of.
    pub(crate) fn visit_typed<'a>(&'a self, visit: &mut dyn FnMut(&'a ExpressionNode)) {
        visit(&self.0);
        for part in self.parts() {
            part.visit_typed(visit);
        }
    }

    /// The expressions whose value, or one computed from it, is this one's.
    fn parts(&self) -> Vec<&Expression> {
        match &self.0 {
            ExpressionNode::Column(_)
            | ExpressionNode::Value(_)
            | ExpressionNode::Invalid(_)
            | ExpressionNode::Bucket { .. }
            | ExpressionNode::One => Vec::new(),
            ExpressionNode::Arithmetic(left, _, right) => vec![&**left, &**right],
            ExpressionNode::Coalesce(values) => values.iter().collect(),
            ExpressionNode::Case { arms, otherwise } => arms
                .iter()
                .map(|(_, then)| then)
                .chain(otherwise.as_deref())
                .collect(),
        }
    }

    /// Add the conditions of every `CASE` in this expression to `conditions`,
    /// those of the expressions they compare included.
    pub(crate) fn collect_conditions<'a>(&'a self, conditions: &mut Vec<&'a WhereCondition>) {
        self.visit(&mut |node| {
            if let ExpressionNode::Case { arms, .. } = node {
                for (condition, _) in arms {
                    condition.collect_conditions(conditions);
                }
            }
        });
    }
}

macro_rules! expression_comparisons {
    ($($method:ident $operator:ident $doc:literal;)+) => {
        impl Expression {$(
            #[doc = concat!("Keep the rows where this value ", $doc, " `other`: a condition for `where_col()`.")]
            pub fn $method(self, other: impl IntoExpression) -> ColumnCondition {
                self.compare(Operator::$operator, other)
            }
        )+}
    };
}
expression_comparisons!(
    eq Eq "equals";
    ne NotEq "differs from";
    gt Gt "is greater than";
    gte Gte "is at least";
    lt Lt "is less than";
    lte Lte "is at most";
);

macro_rules! expression_arithmetic {
    ($($trait:ident $method:ident $operator:literal;)+) => {$(
        impl<R: IntoExpression> $trait<R> for Expression {
            type Output = Expression;
            fn $method(self, other: R) -> Expression {
                self.arithmetic($operator, other)
            }
        }

        impl<T, R: IntoExpression> $trait<R> for Column<T> {
            type Output = Expression;
            fn $method(self, other: R) -> Expression {
                Expression::column(self).arithmetic($operator, other)
            }
        }
    )+};
}
expression_arithmetic!(
    Add add "+";
    Sub sub "-";
    Mul mul "*";
);

impl<T> Column<T> {
    /// This column's value, or `other` where it is NULL: see [`Expression`].
    pub fn coalesce(self, other: impl IntoExpression) -> Expression {
        Expression::column(self).coalesce(other)
    }
}

/// A `CASE` being built, from [`Expression::when`]. It is an expression as it
/// stands, NULL for the rows no arm keeps.
#[derive(Debug, Clone)]
#[must_use = "an expression computes nothing until a query or an update takes it"]
pub struct CaseExpression {
    arms: Vec<(OrGroup, Expression)>,
}

impl CaseExpression {
    /// `then` for the rows `condition` keeps and no earlier arm did.
    pub fn when(
        mut self,
        condition: impl FnOnce(OrGroup) -> OrGroup,
        then: impl IntoExpression,
    ) -> Self {
        self.arms
            .push((condition(OrGroup::and_group()), then.into_expression()));
        self
    }

    /// `value` for the rows no arm keeps.
    pub fn otherwise(self, value: impl IntoExpression) -> Expression {
        self.ended(Some(Box::new(value.into_expression())))
    }

    fn ended(self, otherwise: Option<Box<Expression>>) -> Expression {
        Expression(ExpressionNode::Case {
            arms: self.arms,
            otherwise,
        })
    }
}

impl IntoExpression for CaseExpression {
    fn into_expression(self) -> Expression {
        self.ended(None)
    }
}

/// The two sides of a comparison of [`Expression`]s, as a condition holds
/// them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpressionComparison {
    pub(crate) left: Expression,
    pub(crate) right: Expression,
}

impl fmt::Display for ExpressionComparison {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "({}, {})", self.left, self.right)
    }
}

impl fmt::Display for Expression {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&QueryView::describe_expression(self, false))
    }
}

/// Two expressions are equal when they are written and bound alike, which is
/// what their hash covers.
impl PartialEq for Expression {
    fn eq(&self, other: &Self) -> bool {
        let digest = |expression: &Self| {
            let mut digest = crate::cache::KeyDigest::new();
            expression.hash(&mut digest);
            digest.hex()
        };
        digest(self) == digest(other)
    }
}

impl Eq for Expression {}

impl Hash for Expression {
    fn hash<H: Hasher>(&self, state: &mut H) {
        super::sql::execution::hash_expression(self, state);
    }
}

#[cfg(test)]
#[path = "../../tests/unit/query_expression_tests.rs"]
mod tests;
