//! How an [`Expression`] is written, its values bound in place.

use super::*;
use crate::orm::ColumnType;
use crate::orm::sql_builder::BucketInput;
use crate::query::expression::{Expression, ExpressionComparison, ExpressionNode};

impl<'a> QueryView<'a> {
    /// `expression` rendered for `db_type`; the model's own columns are
    /// written with its table when `qualify_own` is set.
    pub(crate) fn expression_bound(
        &self,
        db_type: DatabaseType,
        expression: &Expression,
        qualify_own: bool,
    ) -> Result<BoundSql> {
        self.expression_beside(db_type, expression, qualify_own, None)
    }

    /// [`expression_bound`](Self::expression_bound) beside something of type
    /// `beside`: a value is read as the wider of that type and the expression's.
    pub(crate) fn expression_beside(
        &self,
        db_type: DatabaseType,
        expression: &Expression,
        qualify_own: bool,
        beside: Option<&ColumnType>,
    ) -> Result<BoundSql> {
        let kind = wider(self.expression_type(expression), beside.cloned());
        let part = |expression: &Expression| {
            self.expression_beside(db_type, expression, qualify_own, kind.as_ref())
        };
        Ok(match &expression.0 {
            ExpressionNode::Column(column) => {
                BoundSql::sql(self.strict_column_sql(db_type, column, qualify_own))
            }
            ExpressionNode::Value(value) => {
                let value = crate::internal::column_value(value, kind.as_ref());
                let mut bound = BoundSql::default();
                bound.push(crate::internal::backend_number(&value, db_type));
                bound
            }
            ExpressionNode::Invalid(reason) => return Err(Error::query(reason.clone())),
            ExpressionNode::Arithmetic(left, operator, right) => {
                let mut bound = BoundSql::sql("(");
                bound
                    .push(part(left)?)
                    .push(format!(" {operator} "))
                    .push(part(right)?)
                    .push(")");
                bound
            }
            ExpressionNode::Coalesce(values) => {
                let values = values.iter().map(part).collect::<Result<Vec<_>>>()?;
                let mut bound = BoundSql::sql("COALESCE(");
                bound.push(BoundSql::join(values, ", ")).push(")");
                bound
            }
            ExpressionNode::Case { arms, otherwise } => {
                let mut bound = BoundSql::sql("CASE");
                for (group, then) in arms {
                    let condition = self.build_or_group_condition(group, db_type);
                    bound
                        .push(" WHEN ")
                        .push(Self::render_condition(db_type, &condition)?)
                        .push(" THEN ")
                        .push(part(then)?);
                }
                if let Some(otherwise) = otherwise {
                    bound.push(" ELSE ").push(part(otherwise)?);
                }
                bound.push(" END");
                bound
            }
            ExpressionNode::Bucket { of, unit, zone } => {
                let input = match self.expression_type(of) {
                    Some(ColumnType::Date) => BucketInput::Date,
                    Some(ColumnType::DateTime | ColumnType::Timestamp) => BucketInput::Utc,
                    _ => BucketInput::Zoned,
                };
                db_type
                    .dialect()
                    .date_bucket(
                        self.expression_bound(db_type, of, qualify_own)?,
                        input,
                        *unit,
                        zone,
                    )
                    .map_err(|error| Error::query(error.to_string()))?
            }
            ExpressionNode::One => BoundSql::sql("1"),
        })
    }

    /// `left <operator> right`, a value on one side read as the type of the
    /// other.
    pub(in crate::query::sql) fn comparison_bound(
        &self,
        db_type: DatabaseType,
        comparison: &ExpressionComparison,
        operator: ComparisonOperator,
    ) -> Result<BoundSql> {
        let qualify_own = self.qualifies_own();
        let ExpressionComparison { left, right } = comparison;
        let (left_type, right_type) = (self.expression_type(left), self.expression_type(right));
        let mut bound = self.expression_beside(db_type, left, qualify_own, right_type.as_ref())?;
        bound
            .push(format!(" {} ", operator.as_sql()))
            .push(self.expression_beside(db_type, right, qualify_own, left_type.as_ref())?);
        Ok(bound)
    }

    /// The type of `expression`'s value, the widest of the columns it is made
    /// of, a date for a bucket: `None` when no model declares one, and for
    /// values alone.
    pub(crate) fn expression_type(&self, expression: &Expression) -> Option<ColumnType> {
        let mut kind = None;
        expression.visit_typed(&mut |node| {
            let part = match node {
                ExpressionNode::Column(column) => self.column_type(column),
                ExpressionNode::Bucket { .. } => Some(ColumnType::Date),
                _ => None,
            };
            kind = wider(kind.take(), part);
        });
        kind
    }
}

/// The wider of two types, the first where neither is: a decimal over a float
/// over an integer.
pub(in crate::query) fn wider(
    first: Option<ColumnType>,
    second: Option<ColumnType>,
) -> Option<ColumnType> {
    let width = |kind: &ColumnType| match kind {
        ColumnType::Decimal(_) | ColumnType::Money(_) => 2,
        ColumnType::Float | ColumnType::Double => 1,
        _ => 0,
    };
    match (first, second) {
        (Some(first), Some(second)) if width(&second) > width(&first) => Some(second),
        (first, second) => first.or(second),
    }
}

/// Whether a column of type `kind` holds a document or a list, which no value
/// in an expression stands beside.
pub(in crate::query) fn is_document(kind: &ColumnType) -> bool {
    matches!(
        kind,
        ColumnType::Json | ColumnType::JsonBinary | ColumnType::Array(_)
    )
}
