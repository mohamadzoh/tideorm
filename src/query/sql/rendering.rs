mod expression;
mod select;

pub(in crate::query) use expression::{is_document, wider};

use super::*;
use crate::orm::sql_builder::SelectStatement;

impl<'a> QueryView<'a> {
    /// `SELECT <projection>` over the query's table, joins and filters alone,
    /// for a count or an aggregate that no other clause shapes.
    pub(in crate::query) fn plain_select(
        &self,
        db_type: DatabaseType,
        projection: Vec<Expr>,
    ) -> Result<SelectStatement> {
        let mut select = SelectStatement::new();
        select.exprs(projection);
        self.add_tables_and_filter(&mut select, db_type)?;
        Ok(select)
    }

    /// What the running aggregate terminal selects, each output under its
    /// alias with its values bound in place.
    pub(in crate::query) fn terminal_outputs(&self, db_type: DatabaseType) -> Result<Vec<Expr>> {
        self.clauses
            .outputs
            .iter()
            .map(|(alias, output)| {
                let mut bound = self.group_value_bound(db_type, output)?;
                bound.push(format!(" AS {}", db_sql::quote_ident(db_type, alias)));
                Ok(Expr::from(bound))
            })
            .collect()
    }

    pub(crate) fn build_count_sql_with_params_for_db(
        &self,
        db_type: DatabaseType,
    ) -> Result<(String, Vec<Value>)> {
        let mut clauses = self.clauses.clone();
        clauses.order_by.clear();
        clauses.limit_value = None;
        clauses.offset_value = None;
        // A grouped query counts its groups, one row each, so the inner query
        // selects a constant unless the caller chose a projection: selecting
        // the grouping columns would name two of one name (`orders.status`,
        // `customers.status`) alike in the derived table, which MySQL refuses.
        if !clauses.group_by.is_empty() && !self.has_explicit_projection() {
            clauses.select_columns = None;
            clauses.raw_select_expressions = vec!["1".to_string()];
        }
        let count_query = QueryView {
            clauses: &clauses,
            ..*self
        };

        if count_query.clauses.unions.is_empty()
            && count_query.clauses.ctes.is_empty()
            && count_query.clauses.group_by.is_empty()
            && count_query.clauses.having_conditions.is_empty()
            && count_query.clauses.raw_select_expressions.is_empty()
            && count_query.clauses.lock.is_none()
        {
            return db_sql::built(
                db_type,
                &count_query.plain_select(db_type, vec![Expr::cust("COUNT(*) AS count")])?,
            );
        }

        let select = db_sql::select_from_derived(
            "COUNT(*) AS count",
            count_query.select_statement(db_type)?,
            "tideorm_count_subquery",
        );
        db_sql::built(db_type, &select)
    }

    pub(super) fn build_count_sql_with_params(&self) -> Result<(String, Vec<Value>)> {
        self.build_count_sql_with_params_for_db(self.db_type_for_sql()?)
    }

    pub(crate) fn build_exists_sql_with_params_for_db(
        &self,
        db_type: DatabaseType,
    ) -> Result<(String, Vec<Value>)> {
        let mut clauses = self.clauses.clone();
        clauses.order_by.clear();
        clauses.limit_value = None;
        clauses.offset_value = None;

        if clauses.unions.is_empty() {
            // Raw projections may aggregate empty input into one row. Keep
            // them without trying to recognize aggregate functions in SQL.
            // HAVING can also refer to aliases from an explicit projection.
            let preserve_projection = self.raw_projection().next().is_some()
                || (!clauses.having_conditions.is_empty() && self.has_explicit_projection());
            if !preserve_projection {
                clauses.select_columns = None;
                clauses.raw_select_expressions = vec!["1".to_string()];
                clauses.subquery_select_expressions.clear();
                clauses.window_functions.clear();
            }

            if clauses.ctes.is_empty() && clauses.lock.is_none() {
                let exists_query = QueryView {
                    clauses: &clauses,
                    ..*self
                };
                let mut inner = exists_query.select_statement(db_type)?;
                inner.limit(1);
                let mut select = SelectStatement::new();
                select.expr_as(Expr::exists(inner), "exists_result");
                return db_sql::built(db_type, &select);
            }
        }

        let exists_query = QueryView {
            clauses: &clauses,
            ..*self
        };
        let mut select = db_sql::select_from_derived(
            "1",
            exists_query.select_statement(db_type)?,
            "tideorm_exists_subquery",
        );
        select.limit(1);
        db_sql::built(db_type, &select)
    }

    pub(super) fn build_exists_sql_with_params(&self) -> Result<(String, Vec<Value>)> {
        self.build_exists_sql_with_params_for_db(self.db_type_for_sql()?)
    }
}
