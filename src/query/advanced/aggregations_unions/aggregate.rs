//! [`Aggregate`], what it reads, and the conditions [`QueryBuilder::having`]
//! takes.

use super::*;
use crate::columns::Column;
use crate::query::db_sql::BoundSql;
use crate::query::expression::{CaseExpression, Expression, ExpressionNode, IntoExpression};

/// One aggregate that [`QueryBuilder::aggregates`] computes over all the
/// rows, or [`QueryBuilder::aggregates_per_group`] for each group.
///
/// The constructors take a column name or a typed column, as the
/// single-aggregate terminals do, or an [`Expression`], and
/// [`filter`](Self::filter) keeps some of the rows only.
///
/// ```
/// use tideorm::prelude::*;
/// # #[tideorm::model(table = "sales")]
/// # struct Sale { #[tideorm(primary_key)] id: i64, region: String, price: i64, quantity: i64, status: String }
/// let revenue = Aggregate::sum(Sale::PRICE * Sale::QUANTITY);
/// let refunds = Aggregate::count().filter(|sale| sale.where_eq(Sale::STATUS, "refunded"));
/// Sale::query()
///     .group_by(Sale::REGION)
///     .having(revenue.gt(5_000))
///     .having(refunds.lt(10))
///     .validate()
///     .unwrap();
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[must_use = "an aggregate computes nothing until `aggregates()`, `aggregates_per_group()` or `having()` takes it"]
pub enum Aggregate {
    /// `COUNT(*)`: the number of rows.
    Count,
    /// `COUNT(DISTINCT column)`.
    CountDistinct(String),
    /// `SUM(column)`.
    Sum(String),
    /// `AVG(column)`.
    Avg(String),
    /// `MIN(column)`.
    Min(String),
    /// `MAX(column)`.
    Max(String),
    /// An aggregate of a computed value, or of the rows
    /// [`filter`](Self::filter) keeps.
    Computed(ComputedAggregate),
}

/// What [`Aggregate::Computed`] computes. The constructors of [`Aggregate`]
/// and [`Aggregate::filter`] make one.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ComputedAggregate {
    function: AggregateFunction,
    input: Expression,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum AggregateFunction {
    Count,
    CountDistinct,
    Sum,
    Avg,
    Min,
    Max,
}

impl AggregateFunction {
    /// What is written around the input; the sum of no rows is 0, not NULL.
    pub(super) fn around(self) -> (&'static str, &'static str) {
        match self {
            Self::Count => ("COUNT(", ")"),
            Self::CountDistinct => ("COUNT(DISTINCT ", ")"),
            Self::Sum => ("COALESCE(SUM(", "), 0)"),
            Self::Avg => ("AVG(", ")"),
            Self::Min => ("MIN(", ")"),
            Self::Max => ("MAX(", ")"),
        }
    }

    /// The operation an error names, for a function that compares or adds its
    /// input's values.
    fn operation(self) -> &'static str {
        match self {
            Self::Count => "COUNT",
            Self::CountDistinct => "DISTINCT",
            Self::Sum | Self::Avg => "SUM/AVG",
            Self::Min | Self::Max => "MIN/MAX",
        }
    }
}

/// What an [`Aggregate`] reads.
#[derive(Clone, Copy)]
pub(crate) enum AggregateInput<'a> {
    /// The rows themselves: `COUNT(*)`.
    Rows,
    Column(&'a str),
    Computed(&'a Expression),
}

impl<'a> AggregateInput<'a> {
    /// The column whose values these are, every one of them or those
    /// [`Aggregate::filter`] keeps.
    pub(super) fn column(self) -> Option<&'a str> {
        let mut input = match self {
            Self::Rows => return None,
            Self::Column(column) => return Some(column),
            Self::Computed(input) => input,
        };
        while let ExpressionNode::Case {
            arms,
            otherwise: None,
        } = &input.0
            && let [(_, kept)] = arms.as_slice()
        {
            input = kept;
        }
        input.lone_column()
    }
}

impl Aggregate {
    /// `COUNT(*)`: the number of rows.
    pub fn count() -> Self {
        Self::Count
    }

    /// `COUNT(DISTINCT input)`.
    pub fn count_distinct(input: impl IntoExpression) -> Self {
        Self::of(AggregateFunction::CountDistinct, Self::CountDistinct, input)
    }

    /// `SUM(input)`, 0 over no rows.
    ///
    /// The database computes the input for each row in the type of its
    /// columns, so on PostgreSQL, MySQL and MariaDB a product past that type
    /// is an error even when the sum's type would hold it.
    pub fn sum(input: impl IntoExpression) -> Self {
        Self::of(AggregateFunction::Sum, Self::Sum, input)
    }

    /// `AVG(input)`.
    pub fn avg(input: impl IntoExpression) -> Self {
        Self::of(AggregateFunction::Avg, Self::Avg, input)
    }

    /// `MIN(input)`.
    pub fn min(input: impl IntoExpression) -> Self {
        Self::of(AggregateFunction::Min, Self::Min, input)
    }

    /// `MAX(input)`.
    pub fn max(input: impl IntoExpression) -> Self {
        Self::of(AggregateFunction::Max, Self::Max, input)
    }

    fn of(
        function: AggregateFunction,
        plain: fn(String) -> Self,
        input: impl IntoExpression,
    ) -> Self {
        match input.into_expression() {
            Expression(ExpressionNode::Column(column)) => plain(column),
            input => Self::Computed(ComputedAggregate { function, input }),
        }
    }

    /// Compute the aggregate over the rows `condition` keeps only, so one
    /// query can count or add up several parts of its rows. A second `filter`
    /// keeps the rows both keep.
    ///
    /// A count or a sum over no kept row is 0, and an `AVG`, `MIN` or `MAX`
    /// is NULL.
    ///
    /// ```
    /// use tideorm::prelude::*;
    /// # #[tideorm::model(table = "sales")]
    /// # struct Sale { #[tideorm(primary_key)] id: i64, region: String, price: i64, status: String }
    /// let refunded = Aggregate::sum(Sale::PRICE)
    ///     .filter(|sale| sale.where_eq(Sale::STATUS, "refunded").where_gt(Sale::PRICE, 0));
    /// Sale::query().group_by(Sale::REGION).having(refunded.gt(100)).validate().unwrap();
    /// ```
    pub fn filter(self, condition: impl FnOnce(OrGroup) -> OrGroup) -> Self {
        let (function, input) = self.parts();
        let input = match input {
            AggregateInput::Rows => Expression(ExpressionNode::One),
            AggregateInput::Column(column) => {
                Expression(ExpressionNode::Column(column.to_string()))
            }
            AggregateInput::Computed(input) => input.clone(),
        };
        let kept = condition(OrGroup::and_group());
        let input = if kept.is_empty() {
            Expression(ExpressionNode::Invalid(
                "Aggregate::filter() was given no condition".to_string(),
            ))
        } else {
            Expression::when(|_| kept, input).into_expression()
        };
        Self::Computed(ComputedAggregate { function, input })
    }

    /// Keep the groups where this aggregate is greater than `other`, a value
    /// or anything [`AggregateOperand`] takes, in [`QueryBuilder::having`]:
    /// `.having(Aggregate::sum("revenue").gt(5_000))`.
    pub fn gt(self, other: impl Into<AggregateOperand>) -> AggregateCondition {
        self.compare(">", other)
    }

    /// Keep the groups where this aggregate is at least `other`.
    pub fn gte(self, other: impl Into<AggregateOperand>) -> AggregateCondition {
        self.compare(">=", other)
    }

    /// Keep the groups where this aggregate is less than `other`.
    pub fn lt(self, other: impl Into<AggregateOperand>) -> AggregateCondition {
        self.compare("<", other)
    }

    /// Keep the groups where this aggregate is at most `other`.
    pub fn lte(self, other: impl Into<AggregateOperand>) -> AggregateCondition {
        self.compare("<=", other)
    }

    /// Keep the groups where this aggregate equals `other`.
    pub fn eq(self, other: impl Into<AggregateOperand>) -> AggregateCondition {
        self.compare("=", other)
    }

    /// Keep the groups where this aggregate differs from `other`.
    pub fn ne(self, other: impl Into<AggregateOperand>) -> AggregateCondition {
        self.compare("<>", other)
    }

    fn compare(
        self,
        operator: &'static str,
        other: impl Into<AggregateOperand>,
    ) -> AggregateCondition {
        AggregateCondition {
            aggregate: self,
            operator,
            other: other.into(),
        }
    }

    /// The function and what it reads.
    pub(super) fn parts(&self) -> (AggregateFunction, AggregateInput<'_>) {
        match self {
            Self::Count => (AggregateFunction::Count, AggregateInput::Rows),
            Self::CountDistinct(column) => (
                AggregateFunction::CountDistinct,
                AggregateInput::Column(column),
            ),
            Self::Sum(column) => (AggregateFunction::Sum, AggregateInput::Column(column)),
            Self::Avg(column) => (AggregateFunction::Avg, AggregateInput::Column(column)),
            Self::Min(column) => (AggregateFunction::Min, AggregateInput::Column(column)),
            Self::Max(column) => (AggregateFunction::Max, AggregateInput::Column(column)),
            Self::Computed(computed) => {
                (computed.function, AggregateInput::Computed(&computed.input))
            }
        }
    }

    /// What a `MIN` or `MAX` reads, whose type its result shares; `None` for
    /// an aggregate that is a number whatever it reads.
    pub(crate) fn extreme_input(&self) -> Option<AggregateInput<'_>> {
        match self.parts() {
            (AggregateFunction::Min | AggregateFunction::Max, input) => Some(input),
            _ => None,
        }
    }

    /// The column this aggregate compares values of, with the operation an
    /// error names: randomized ciphertext cannot be ordered, summed or
    /// deduplicated, so none of these may read an encrypted column.
    pub(crate) fn compared_column(&self) -> Option<(&str, &'static str)> {
        match self.parts() {
            (function, AggregateInput::Column(column)) => Some((column, function.operation())),
            _ => None,
        }
    }

    /// The value this aggregate computes for each row, with the operation an
    /// error names.
    pub(crate) fn computed_input(&self) -> Option<(&Expression, &'static str)> {
        match self.parts() {
            (function, AggregateInput::Computed(input)) => Some((input, function.operation())),
            _ => None,
        }
    }

    /// Whether this adds its input's values up, which takes numbers.
    pub(crate) fn adds(&self) -> bool {
        matches!(
            self.parts().0,
            AggregateFunction::Sum | AggregateFunction::Avg
        )
    }

    /// The aggregate as a description shows it, its values left out.
    pub(crate) fn describe(&self) -> String {
        let (function, input) = self.parts();
        let (open, close) = function.around();
        let input = match input {
            AggregateInput::Rows => "*".to_string(),
            AggregateInput::Column(column) => column.to_string(),
            AggregateInput::Computed(input) => QueryView::describe_expression(input, true),
        };
        format!("{open}{input}{close}")
    }
}

/// A value a row per group holds or is kept by.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum GroupValue {
    /// One the group's rows share, or an aggregate's input.
    Expression(Expression),
    Aggregate(Aggregate),
}

/// What an [`Aggregate`] is compared with in [`QueryBuilder::having`]: a
/// value, which is bound, another aggregate, or an [`Expression`] of the
/// `group_by()` columns.
///
/// Text is a text value here, not a column name: name a column by its typed
/// column or with [`Expression::column`].
///
/// ```
/// use tideorm::prelude::*;
/// # #[tideorm::model(table = "sales")]
/// # struct Sale { #[tideorm(primary_key)] id: i64, shop: i64, target: i64, revenue: i64, cost: i64 }
/// Sale::query()
///     .group_by(Sale::SHOP)
///     .group_by(Sale::TARGET)
///     .having(Aggregate::count().gte(3))
///     .having(Aggregate::sum(Sale::REVENUE).gt(Aggregate::sum(Sale::COST)))
///     .having(Aggregate::sum(Sale::REVENUE).gte(Sale::TARGET * 2))
///     .validate()
///     .unwrap();
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct AggregateOperand(pub(in crate::query::advanced) Comparand);

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Comparand {
    /// A value, or why it cannot be compared.
    Value(std::result::Result<Value, String>),
    Group(GroupValue),
}

impl<T: Into<crate::DbValue>> From<T> for AggregateOperand {
    fn from(value: T) -> Self {
        Self(Comparand::Value(comparable_value(value)))
    }
}

impl From<Aggregate> for AggregateOperand {
    fn from(aggregate: Aggregate) -> Self {
        Self(Comparand::Group(GroupValue::Aggregate(aggregate)))
    }
}

impl From<Expression> for AggregateOperand {
    fn from(expression: Expression) -> Self {
        Self(match expression.0 {
            ExpressionNode::Value(value) => Comparand::Value(Ok(value)),
            ExpressionNode::Invalid(reason) => Comparand::Value(Err(reason)),
            node => Comparand::Group(GroupValue::Expression(Expression(node))),
        })
    }
}

impl From<CaseExpression> for AggregateOperand {
    fn from(case: CaseExpression) -> Self {
        case.into_expression().into()
    }
}

impl<T> From<Column<T>> for AggregateOperand {
    fn from(column: Column<T>) -> Self {
        Expression::column(column).into()
    }
}

/// An aggregate compared with a value, another aggregate or a value of the
/// group, which [`QueryBuilder::having`] keeps the groups by; built with
/// [`Aggregate::gt`] and its siblings. Values are bound, so they may come from
/// a request.
#[derive(Debug, Clone, PartialEq)]
#[must_use = "a HAVING condition filters nothing until `having()` takes it"]
pub struct AggregateCondition {
    pub(in crate::query::advanced) aggregate: Aggregate,
    pub(in crate::query::advanced) operator: &'static str,
    pub(in crate::query::advanced) other: AggregateOperand,
}

/// What [`QueryBuilder::having`] keeps a group by: a comparison of an
/// aggregate, or a raw SQL condition, which
/// [`having_raw`](QueryBuilder::having_raw) adds by name.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum HavingCondition {
    /// An aggregate compared with a value, another aggregate or a value of the
    /// group.
    Aggregate(AggregateCondition),
    /// A raw SQL condition. **Trusted SQL only**: it is checked for statement
    /// separators and comments, never escaped.
    Raw(String),
}

impl From<AggregateCondition> for HavingCondition {
    fn from(condition: AggregateCondition) -> Self {
        Self::Aggregate(condition)
    }
}

impl<'a> QueryView<'a> {
    /// `value` rendered for `db_type`.
    pub(in crate::query) fn group_value_bound(
        &self,
        db_type: DatabaseType,
        value: &GroupValue,
    ) -> Result<BoundSql> {
        match value {
            GroupValue::Expression(expression) => {
                self.expression_bound(db_type, expression, self.qualifies_own())
            }
            GroupValue::Aggregate(aggregate) => self.aggregate_bound(db_type, aggregate),
        }
    }

    /// `aggregate` rendered for `db_type`.
    pub(in crate::query) fn aggregate_bound(
        &self,
        db_type: DatabaseType,
        aggregate: &Aggregate,
    ) -> Result<BoundSql> {
        let (function, input) = aggregate.parts();
        let (open, close) = function.around();
        let mut bound = BoundSql::sql(open);
        match input {
            AggregateInput::Rows => bound.push("*"),
            AggregateInput::Column(column) => {
                bound.push(self.strict_column_sql(db_type, column, self.qualifies_own()))
            }
            AggregateInput::Computed(input) => {
                bound.push(self.expression_bound(db_type, input, self.qualifies_own())?)
            }
        };
        bound.push(close);
        Ok(bound)
    }

    /// The alias a terminal selects `value`, a computed `group_by()` value,
    /// under: what GROUP BY and ORDER BY name it by.
    pub(in crate::query) fn group_alias(&self, value: &Expression) -> Option<&'a str> {
        let clauses = self.clauses;
        clauses.outputs.iter().find_map(|(alias, output)| {
            matches!(output, GroupValue::Expression(group) if group == value)
                .then_some(alias.as_str())
        })
    }

    /// Every aggregate the query holds.
    pub(in crate::query) fn held_aggregates(&self) -> Vec<&'a Aggregate> {
        let clauses = self.clauses;
        let outputs = clauses.outputs.iter().map(|(_, output)| output);
        let mut held: Vec<_> = outputs.filter_map(GroupValue::aggregate).collect();
        for having in &clauses.having_conditions {
            match having {
                HavingClause::Raw { .. } => {}
                HavingClause::Aggregate { aggregate, .. } => held.push(aggregate),
                HavingClause::Compared {
                    aggregate, other, ..
                } => held.extend([Some(aggregate), other.aggregate()].into_iter().flatten()),
            }
        }
        held.extend(clauses.order_terms.iter().filter_map(|term| match term {
            OrderTerm::Aggregate(aggregate) => Some(aggregate),
            _ => None,
        }));
        held
    }
}

impl GroupValue {
    pub(crate) fn aggregate(&self) -> Option<&Aggregate> {
        match self {
            Self::Aggregate(aggregate) => Some(aggregate),
            Self::Expression(_) => None,
        }
    }
}
