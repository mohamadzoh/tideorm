use super::aggregations_unions::Comparand;
use super::*;

use std::hash::{Hash, Hasher};

use crate::config::DatabaseType;
use crate::internal::Value;
use crate::query::db_sql::BoundSql;

/// One HAVING condition, rendered with the statement for its backend.
#[derive(Debug, Clone)]
pub(crate) enum HavingClause {
    /// Trusted SQL whose `?` placeholders bind `values`.
    Raw { sql: String, values: Vec<Value> },
    /// An aggregate compared with `value`; `None` compares it with NULL.
    Aggregate {
        aggregate: Aggregate,
        operator: &'static str,
        value: Option<Value>,
    },
    /// An aggregate compared with another, or with a value of the group.
    Compared {
        aggregate: Aggregate,
        operator: &'static str,
        other: GroupValue,
    },
}

impl HavingClause {
    pub(crate) fn hash_into<H: Hasher>(&self, hasher: &mut H) {
        std::mem::discriminant(self).hash(hasher);
        match self {
            Self::Raw { sql, values } => {
                sql.hash(hasher);
                values.len().hash(hasher);
                for value in values {
                    value.hash_binding(hasher);
                }
            }
            Self::Aggregate {
                aggregate,
                operator,
                value,
            } => {
                aggregate.hash(hasher);
                operator.hash(hasher);
                value.is_some().hash(hasher);
                if let Some(value) = value {
                    value.hash_binding(hasher);
                }
            }
            Self::Compared {
                aggregate,
                operator,
                other,
            } => (aggregate, operator, other).hash(hasher),
        }
    }
}

/// The operand of a numeric HAVING comparison: a number as itself, numeric
/// text as an exact decimal, `None` for anything else.
fn numeric_operand(value: &Value) -> Option<Value> {
    let decimal = match value {
        Value::Json(Some(json)) if json.is_number() => {
            return Some(crate::internal::json_to_db_value(json));
        }
        Value::Json(Some(json)) => json.as_str()?.trim().parse().ok()?,
        Value::String(Some(text)) => text.trim().parse().ok()?,
        Value::Decimal(Some(decimal)) => *decimal,
        value
            if crate::internal::is_integer_value(value)
                || matches!(value, Value::Float(Some(_)) | Value::Double(Some(_))) =>
        {
            return Some(crate::internal::bindable_value(value.clone()));
        }
        _ => return None,
    };
    Some(Value::Decimal(Some(decimal)))
}

impl<M: Model> QueryBuilder<M> {
    /// Keep the groups that meet `condition`, an aggregate compared with a
    /// bound value, another aggregate or a value of the group (see
    /// [`AggregateOperand`]). Several `having` calls must all hold; a raw SQL
    /// condition goes through [`having_raw`](Self::having_raw).
    ///
    /// ```ignore
    /// Sale::query()
    ///     .select_raw("region, SUM(revenue) AS revenue")
    ///     .group_by("region")
    ///     .having(Aggregate::sum("revenue").gt(5_000))
    ///     .having(Aggregate::count().gte(3))
    ///     .get_json()
    ///     .await?;
    /// ```
    ///
    /// ```
    /// use tideorm::prelude::*;
    /// # #[tideorm::model(table = "users", soft_delete)]
    /// # struct User { #[tideorm(primary_key)] id: i64, name: String, active: bool, created_at: Option<chrono::DateTime<chrono::Utc>>, deleted_at: Option<chrono::DateTime<chrono::Utc>> }
    /// User::query().having(Aggregate::count().gt(1)).validate().unwrap();
    ///
    /// let repeated = Aggregate::count().gt(Aggregate::count_distinct(User::NAME));
    /// User::query().group_by(User::ACTIVE).having(repeated).validate().unwrap();
    /// ```
    pub fn having(mut self, condition: impl Into<HavingCondition>) -> Self {
        let condition = match condition.into() {
            HavingCondition::Aggregate(condition) => condition,
            HavingCondition::Raw(sql) => {
                self.clauses.having_conditions.push(HavingClause::Raw {
                    sql,
                    values: Vec::new(),
                });
                return self;
            }
        };
        let AggregateCondition {
            aggregate,
            operator,
            other,
        } = condition;
        // Checked against encrypted columns when the query is validated, once
        // every join this HAVING may read is known.
        let other_aggregate = match &other.0 {
            Comparand::Group(other) => other.aggregate(),
            Comparand::Value(_) => None,
        };
        self.clauses.having_comparisons.extend(
            [Some(&aggregate), other_aggregate]
                .into_iter()
                .flatten()
                .filter_map(Aggregate::compared_column)
                .map(|(column, operation)| (column.to_string(), operation)),
        );
        let value = match other.0 {
            Comparand::Value(value) => value,
            Comparand::Group(other) => {
                self.clauses.having_conditions.push(HavingClause::Compared {
                    aggregate,
                    operator,
                    other,
                });
                return self;
            }
        };
        let value = match &value {
            Err(reason) => {
                self.invalidate_query(format!("having(): {}", reason));
                return self;
            }
            Ok(value) if is_sql_null(value) || is_json_null(value) => {
                if !matches!(operator, "=" | "<>") {
                    self.invalidate_query(
                        "HAVING ordering comparisons cannot use NULL".to_string(),
                    );
                    return self;
                }
                None
            }
            // A count, a sum or an average is a number; a minimum or a
            // maximum compares as the column it reads, bound once the query's
            // joins are known.
            Ok(value) if aggregate.extreme_input().is_some() => Some(value.clone()),
            Ok(value) => match numeric_operand(value) {
                Some(value) => Some(value),
                None => {
                    self.invalidate_query(
                        "numeric HAVING comparisons require a number".to_string(),
                    );
                    return self;
                }
            },
        };
        self.clauses
            .having_conditions
            .push(HavingClause::Aggregate {
                aggregate,
                operator,
                value,
            });
        self
    }

    /// Add a raw HAVING condition.
    ///
    /// **Trusted SQL only**: it is checked for statement separators and
    /// comments, never escaped. Use [`having_raw_with`](Self::having_raw_with)
    /// to bind values.
    ///
    /// ```
    /// use tideorm::prelude::*;
    /// # #[tideorm::model(table = "users", soft_delete)]
    /// # struct User { #[tideorm(primary_key)] id: i64, name: String, active: bool, created_at: Option<chrono::DateTime<chrono::Utc>>, deleted_at: Option<chrono::DateTime<chrono::Utc>> }
    /// User::query().group_by("name").having_raw("COUNT(*) > 1").validate().unwrap();
    /// ```
    pub fn having_raw(self, raw_sql: &str) -> Self {
        self.having(HavingCondition::Raw(raw_sql.to_string()))
    }

    /// Add a raw HAVING condition whose `?` placeholders bind `params`, in
    /// order.
    ///
    /// The fragment is **trusted SQL**, checked as for
    /// [`having_raw`](Self::having_raw); the values are bound, never written
    /// into it, so they may come from a request. Write `?` on every backend.
    /// A count of placeholders other than the number of values fails the
    /// query.
    ///
    /// ```
    /// use tideorm::prelude::*;
    /// # #[tideorm::model(table = "users", soft_delete)]
    /// # struct User { #[tideorm(primary_key)] id: i64, name: String, active: bool, created_at: Option<chrono::DateTime<chrono::Utc>>, deleted_at: Option<chrono::DateTime<chrono::Utc>> }
    /// User::query().group_by("name").having_raw_with("COUNT(*) > ?", [2_i64.into()]).validate().unwrap();
    /// ```
    pub fn having_raw_with(
        mut self,
        raw_sql: &str,
        params: impl IntoIterator<Item = crate::internal::DbValue>,
    ) -> Self {
        let values = params
            .into_iter()
            .map(crate::internal::bindable_value)
            .collect();
        self.clauses.having_conditions.push(HavingClause::Raw {
            sql: raw_sql.to_string(),
            values,
        });
        self
    }
}

impl<'a> QueryView<'a> {
    /// `clause` rendered for `db_type`, its values bound in place.
    pub(in crate::query) fn having_bound(
        &self,
        db_type: DatabaseType,
        clause: &HavingClause,
    ) -> Result<BoundSql> {
        let qualified = QueryView {
            qualify_own: true,
            ..*self
        };
        let (aggregate, operator, value) = match clause {
            HavingClause::Raw { sql, values } => {
                return Ok(db_sql::template_bound(sql, values.clone()));
            }
            HavingClause::Compared {
                aggregate,
                operator,
                other,
            } => {
                let mut sql = qualified.aggregate_bound(db_type, aggregate)?;
                sql.push(format!(" {operator} "))
                    .push(qualified.group_value_bound(db_type, other)?);
                return Ok(sql);
            }
            HavingClause::Aggregate {
                aggregate,
                operator,
                value,
            } => (aggregate, *operator, value),
        };
        let mut sql = qualified.aggregate_bound(db_type, aggregate)?;
        match value {
            None if operator == "=" => sql.push(" IS NULL"),
            None => sql.push(" IS NOT NULL"),
            // `MIN`/`MAX` have no column affinity on SQLite, so a decimal
            // bound as text there would compare as text with the number.
            Some(value) => {
                let value = match aggregate.extreme_input() {
                    Some(input) => {
                        crate::internal::column_value(value, self.input_type(input).as_ref())
                    }
                    None => value.clone(),
                };
                sql.push(format!(" {operator} "))
                    .push(crate::internal::backend_number(&value, db_type))
            }
        };
        Ok(sql)
    }

    /// The type of what an aggregate reads for each row.
    fn input_type(&self, input: AggregateInput<'_>) -> Option<crate::orm::ColumnType> {
        match input {
            AggregateInput::Rows => None,
            AggregateInput::Column(column) => self.column_type(column),
            AggregateInput::Computed(input) => self.expression_type(input),
        }
    }

    /// The type a row per group holds `aggregate` in, a decimal standing for
    /// any count, sum or average.
    pub(in crate::query) fn aggregate_type(
        &self,
        aggregate: &Aggregate,
    ) -> Option<crate::orm::ColumnType> {
        match aggregate.extreme_input() {
            Some(input) => self.input_type(input),
            None => Some(crate::orm::ColumnType::Decimal(None)),
        }
    }
}
