//! The checks an [`Expression`] passes before a query or an update holding it
//! runs.

use super::*;
use crate::orm::ColumnType;
use crate::query::advanced::{Aggregate, GroupValue, HavingClause, OrderTerm};
use crate::query::expression::{Expression, ExpressionComparison, ExpressionNode};
use crate::query::sql::rendering::{is_document, wider};
use crate::query::structure::union_column_types_compatible;
use crate::query::{is_json_null, is_sql_null};

impl<'a> QueryView<'a> {
    /// Every expression the query holds outside its conditions, with the
    /// operation an error names.
    pub(in crate::query) fn held_expressions(&self) -> Vec<(&'a Expression, &'static str)> {
        self.clauses
            .order_terms
            .iter()
            .filter_map(|term| match term {
                OrderTerm::Expression(value) => Some((value, "ORDER BY")),
                _ => None,
            })
            .chain(
                self.clauses
                    .assigned
                    .iter()
                    .map(|value| (value, "set_from()")),
            )
            .chain(
                self.clauses
                    .group_by
                    .iter()
                    .filter(|group| group.lone_column().is_none())
                    .map(|group| (group, "GROUP BY")),
            )
            .chain(
                self.clauses
                    .having_conditions
                    .iter()
                    .filter_map(|having| match having {
                        HavingClause::Compared {
                            other: GroupValue::Expression(value),
                            ..
                        } => Some((value, "HAVING")),
                        _ => None,
                    }),
            )
            .chain(
                self.held_aggregates()
                    .into_iter()
                    .filter_map(Aggregate::computed_input),
            )
            .collect()
    }

    /// Refuse an expression reading a column the query does not know or an
    /// encrypted one, computing with something that is not a number, or mixing
    /// types. The conditions of its `CASE` arms are checked with the query's
    /// own ([`all_conditions`](Self::all_conditions)).
    pub(crate) fn check_expression(
        &self,
        expression: &Expression,
        operation: &str,
        known_qualifiers: Option<&BTreeSet<String>>,
    ) -> Result<()> {
        let mut nodes = Vec::new();
        expression.visit(&mut |node| nodes.push(node));
        for node in nodes {
            match node {
                ExpressionNode::Column(column) => {
                    if !self.is_column_reference(column) {
                        return Err(Error::query(format!(
                            "unsafe column '{column}' in {operation}: a string in an expression names a column; write a text value with Expression::value()"
                        )));
                    }
                    self.validate_where_reference("expression column", column, known_qualifiers)
                        .map_err(Error::query)?;
                    self.ensure_encrypted_input_is_comparable(column, operation)?;
                }
                ExpressionNode::Invalid(reason) => {
                    return Err(Error::query(format!("{operation}: {reason}")));
                }
                ExpressionNode::Arithmetic(left, _, right) => {
                    for side in [left, right] {
                        self.ensure_expression_is_numeric(side, operation)?;
                    }
                }
                ExpressionNode::Case { arms, .. } => {
                    if arms.iter().any(|(condition, _)| condition.is_empty()) {
                        return Err(Error::query(format!(
                            "{operation}: an arm of Expression::when() has no condition"
                        )));
                    }
                }
                ExpressionNode::Bucket { of, .. } => self.ensure_bucketable(of, operation)?,
                ExpressionNode::Value(_) | ExpressionNode::Coalesce(_) | ExpressionNode::One => {}
            }
        }
        match self.expression_type(expression) {
            Some(kind) => self.ensure_parts_fit(expression, &kind, operation),
            None => Ok(()),
        }
    }

    /// Refuse a part of `expression` that is not a value `kind` compares with:
    /// numbers go together whatever their type, and otherwise some databases
    /// convert one type to the other where the rest refuse it or order it as
    /// text.
    pub(crate) fn ensure_parts_fit(
        &self,
        expression: &Expression,
        kind: &ColumnType,
        operation: &str,
    ) -> Result<()> {
        use crate::internal::{is_numeric, value_fits};
        let mut nodes = Vec::new();
        expression.visit_typed(&mut |node| nodes.push(node));
        for node in nodes {
            match node {
                ExpressionNode::Column(column) => {
                    if let Some(other) = self.column_type(column)
                        && !(is_numeric(&other) && is_numeric(kind))
                        && !union_column_types_compatible(&other, kind)
                    {
                        return Err(Error::query(format!(
                            "{operation}: column '{column}' does not hold the type of value it stands beside"
                        )));
                    }
                }
                ExpressionNode::Bucket { .. } if *kind != ColumnType::Date => {
                    return Err(Error::query(format!(
                        "{operation}: a date bucket is a date, which what it stands beside does not hold"
                    )));
                }
                ExpressionNode::Value(_) if is_document(kind) => {
                    return Err(Error::query(format!(
                        "{operation}: a value cannot stand beside a JSON or array column in an expression"
                    )));
                }
                ExpressionNode::Value(value) if !value_fits(value, kind) => {
                    return Err(Error::query(format!(
                        "{operation}: a value is not of the type of the column beside it"
                    )));
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Refuse an `expression` the model's `column`, of type `kind`, cannot
    /// take as it is: one of another type, or a fraction for an integer
    /// column, which SQLite would store and the other databases round.
    pub(crate) fn ensure_assignable(
        &self,
        expression: &Expression,
        column: &str,
        kind: &ColumnType,
    ) -> Result<()> {
        use crate::internal::{column_value, is_integer, is_integer_value};
        let operation = format!("set_from() of {column}");
        self.ensure_parts_fit(expression, kind, &operation)?;
        if !is_integer(kind) {
            return Ok(());
        }
        let mut whole = true;
        expression.visit(&mut |node| {
            whole &= match node {
                ExpressionNode::Column(column) => self
                    .column_type(column)
                    .is_none_or(|kind| is_integer(&kind)),
                ExpressionNode::Value(value) => {
                    let read = column_value(value, Some(kind));
                    is_sql_null(&read) || is_integer_value(&read) || is_integer_value(value)
                }
                _ => true,
            };
        });
        if whole {
            return Ok(());
        }
        Err(Error::query(format!(
            "{operation}: an integer column takes a value computed from integers only; multiply() and divide() round what they compute"
        )))
    }

    /// Refuse a comparison of expressions that says the same of every row, or
    /// one the databases do not agree on.
    pub(super) fn check_expression_comparison(
        &self,
        comparison: &ExpressionComparison,
        known_qualifiers: Option<&BTreeSet<String>>,
    ) -> Result<()> {
        const OPERATION: &str = "a comparison of expressions";
        let sides = [&comparison.left, &comparison.right];
        for side in sides {
            self.check_expression(side, OPERATION, known_qualifiers)?;
            if side
                .lone_value()
                .is_some_and(|value| is_sql_null(value) || is_json_null(value))
            {
                return Err(Error::query(format!(
                    "{OPERATION} with NULL is never true: test a column with where_null() or where_not_null()"
                )));
            }
            if self.expression_type(side).as_ref().is_some_and(is_document) {
                return Err(Error::query(format!(
                    "{OPERATION} cannot read a JSON or array column: use the where_json_ and where_array_ filters"
                )));
            }
        }
        if sides.iter().all(|side| side.is_constant()) {
            return Err(Error::query(format!(
                "{OPERATION} reads no column, so it would keep every row or none"
            )));
        }
        let [left, right] = sides.map(|side| self.expression_type(side));
        if let Some(kind) = wider(left, right) {
            for side in sides {
                self.ensure_parts_fit(side, &kind, OPERATION)?;
            }
        }
        Ok(())
    }

    /// Refuse a computed `group_by()` value that forms no groups, a `SUM` or
    /// an `AVG` of what is not a number, and a HAVING comparison the databases
    /// do not agree on. The columns they read are checked with the query's
    /// other expressions.
    pub(super) fn check_groups(&self) -> Result<()> {
        for group in &self.clauses.group_by {
            if group.lone_column().is_some() {
                continue;
            }
            if group.is_constant() {
                return Err(Error::query(
                    "GROUP BY was given a value that reads no column, which makes one group of all the rows: name a column, or compute the value from one",
                ));
            }
            if self
                .expression_type(group)
                .as_ref()
                .is_some_and(is_document)
            {
                return Err(Error::query(
                    "GROUP BY of an expression cannot read a JSON or array column, which the databases do not group alike",
                ));
            }
        }
        for aggregate in self.held_aggregates() {
            if aggregate.adds()
                && let Some((input, operation)) = aggregate.computed_input()
            {
                self.ensure_expression_is_numeric(input, operation)?;
            }
        }
        for clause in &self.clauses.having_conditions {
            let HavingClause::Compared {
                aggregate, other, ..
            } = clause
            else {
                continue;
            };
            let other = match other {
                GroupValue::Aggregate(other) => self.aggregate_type(other),
                GroupValue::Expression(value) => {
                    self.ensure_reads_groups(value, "HAVING")?;
                    self.expression_type(value)
                }
            };
            if let (Some(left), Some(right)) = (self.aggregate_type(aggregate), other)
                && !(crate::internal::is_numeric(&left) && crate::internal::is_numeric(&right))
                && !union_column_types_compatible(&left, &right)
            {
                return Err(Error::query(format!(
                    "HAVING compares {} with a value of another type",
                    aggregate.describe()
                )));
            }
        }
        Ok(())
    }

    /// Refuse an `expression` a row per group cannot compute: one reading a
    /// column the rows of a group do not share, which some databases answer
    /// with any one row's value.
    pub(super) fn ensure_reads_groups(
        &self,
        expression: &Expression,
        operation: &str,
    ) -> Result<()> {
        let resolved = |column: &str| match self.simple_column_reference(column) {
            Some((qualifier, name)) => self.normalized_column_reference(qualifier, name),
            None => column.to_string(),
        };
        let groups: Vec<String> = self
            .clauses
            .group_by
            .iter()
            .filter_map(Expression::lone_column)
            .map(resolved)
            .collect();
        let ungrouped = expression
            .reads()
            .into_iter()
            .flatten()
            .find(|column| !groups.contains(&resolved(column)));
        match ungrouped {
            Some(column) => Err(Error::query(format!(
                "{operation} reads '{column}', which is not one of the group_by() columns, so a group holds no one value of it: group by it too, or read an aggregate of it"
            ))),
            None => Ok(()),
        }
    }

    /// Refuse a date bucket of anything but a date or a timestamp column.
    fn ensure_bucketable(&self, of: &Expression, operation: &str) -> Result<()> {
        if of.is_constant() {
            return Err(Error::query(format!(
                "{operation}: bucket() and bucket_in() take a date or timestamp column, not a value alone"
            )));
        }
        let Some(kind) = self.expression_type(of) else {
            return Ok(());
        };
        if !matches!(
            kind,
            ColumnType::Date
                | ColumnType::DateTime
                | ColumnType::Timestamp
                | ColumnType::TimestampWithTimeZone
        ) {
            return Err(Error::query(format!(
                "{operation}: bucket() and bucket_in() take a date or a timestamp, and {} is neither",
                QueryView::describe_expression(of, true)
            )));
        }
        self.ensure_parts_fit(of, &kind, operation)
    }

    /// Refuse arithmetic on `side` when it is known not to be a number: the
    /// databases would each make something else of it.
    fn ensure_expression_is_numeric(&self, side: &Expression, operation: &str) -> Result<()> {
        let mut numeric = true;
        side.visit_typed(&mut |node| {
            numeric &= match node {
                ExpressionNode::Column(column) => self
                    .column_type(column)
                    .as_ref()
                    .is_none_or(crate::internal::is_numeric),
                ExpressionNode::Value(value) => {
                    is_sql_null(value) || crate::internal::is_number(value)
                }
                ExpressionNode::Bucket { .. } => false,
                _ => true,
            };
        });
        if numeric {
            return Ok(());
        }
        Err(Error::query(format!(
            "{operation}: arithmetic takes numbers, and {} is not one",
            QueryView::describe_expression(side, true)
        )))
    }
}
