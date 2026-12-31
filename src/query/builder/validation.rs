//! The checks a query's clauses pass before it runs.

use super::*;

impl<'a> QueryView<'a> {
    /// Normalize a split column reference to the `table.column` form the
    /// distinct-projection comparison uses.
    ///
    /// An unqualified reference belongs to the model's own table, and a
    /// reference into that table is resolved from its Rust field name to its
    /// database column name so the two spellings compare equal.
    pub(super) fn normalized_column_reference(&self, qualifier: &str, column: &str) -> String {
        let table = self.model.table_name();
        let qualifier = if qualifier.is_empty() {
            table
        } else {
            qualifier
        };
        let column = if qualifier == table {
            self.model.column_named(column)
        } else {
            column
        };

        format!("{}.{}", qualifier, column)
    }

    /// The column references a `SELECT DISTINCT` projection exposes, or `None`
    /// when the projection carries an expression this cannot analyse.
    ///
    /// Each SELECT alias is recorded under its bare name as well, because
    /// `ORDER BY <alias>` resolves against the projection rather than the table.
    pub(super) fn distinct_projection_references(&self) -> Option<BTreeSet<String>> {
        // A raw expression or a scalar subquery can project anything at all,
        // including the very column an ORDER BY term names, so once one is
        // present nothing can be proven missing.
        let has_opaque_projection = self.raw_projection().next().is_some()
            || !self.clauses.subquery_select_expressions.is_empty();

        if has_opaque_projection {
            return None;
        }

        let table = self.model.table_name();
        let mut references = BTreeSet::new();

        // An absent or empty column list renders as the `table.*` fallback,
        // which exposes every column of the model.
        let Some(columns) = self
            .clauses
            .select_columns
            .as_ref()
            .filter(|columns| !columns.is_empty())
        else {
            for column in self.model.column_names() {
                references.insert(format!("{}.{}", table, column));
            }
            return Some(references);
        };

        for column in columns {
            let (expression, alias) = Self::split_alias(column);

            if let Some(alias) = alias {
                references.insert(alias.to_string());
            }

            let (qualifier, name) = self.simple_column_reference(expression)?;
            references.insert(self.normalized_column_reference(qualifier, name));
        }

        Some(references)
    }

    /// Reject an ORDER BY term a `SELECT DISTINCT` cannot sort by.
    ///
    /// PostgreSQL requires every ORDER BY expression of a `SELECT DISTINCT` to
    /// appear in the select list and otherwise fails the statement with
    /// `for SELECT DISTINCT, ORDER BY expressions must appear in select list`.
    /// Checking it here turns that into a builder error that names the offending
    /// column on every backend, instead of an opaque server error on one of
    /// them. Terms added through `order_by_raw()` are trusted opaque SQL and
    /// stay the caller's responsibility, as does an ORDER BY on a query whose
    /// projection contains a raw expression.
    pub(super) fn validate_distinct_order_by(&self) -> std::result::Result<(), String> {
        let Some(projection) = self.distinct_projection_references() else {
            return Ok(());
        };

        for (column, _) in &self.clauses.order_by {
            if raw_order_by_expression(column).is_some() {
                continue;
            }
            if super::bound_order_index(column).is_some() {
                return Err(
                    "order_by() of an expression, in_order_of(), order_by_related_count(), order_by_aggregate(), order_nulls_last(), order_by_raw_with(), in_random_order() and a relation's latest/oldest order sort by a value a distinct() query does not select; drop distinct() or order by a selected column"
                        .to_string(),
                );
            }

            let Some((qualifier, name)) = self.simple_column_reference(order_reference(column))
            else {
                continue;
            };

            if projection.contains(&self.normalized_column_reference(qualifier, name))
                || (qualifier.is_empty() && projection.contains(name))
            {
                continue;
            }

            return Err(format!(
                "ORDER BY '{}' is not part of the distinct() projection of model '{}'; a SELECT DISTINCT can only be ordered by expressions it selects, so add the column to select() or drop distinct()",
                column.trim(),
                self.model.table_name()
            ));
        }

        Ok(())
    }

    pub(super) fn validate_condition(
        &self,
        condition: &WhereCondition,
        known_qualifiers: Option<&BTreeSet<String>>,
    ) -> std::result::Result<(), String> {
        match (&condition.operator, &condition.value) {
            (Operator::Raw, ConditionValue::RawExpr(raw_sql)) => {
                let kind = if condition.column.is_empty() {
                    "WHERE raw SQL"
                } else {
                    "WHERE raw column expression"
                };
                db_sql::validate_raw_sql_fragment(kind, raw_sql)
            }
            (Operator::Raw, ConditionValue::RawTemplate { sql, values }) => {
                db_sql::validate_raw_sql_fragment("WHERE raw SQL", sql)?;
                Self::validate_template("WHERE raw SQL", sql, values)
            }
            _ => Ok(()),
        }?;

        // The column slot is rendered as SQL, so it is an allowlist like ORDER BY:
        // anything but a plain or table-qualified column would be spliced in
        // verbatim, and `1=1 OR name` turns `where_eq(.., x)` into a filter that
        // matches every row.
        if !condition.column.is_empty() {
            if !self.is_column_reference(&condition.column) {
                return Err(format!(
                    "unsafe WHERE column '{}': expected a column or table.column reference; use where_raw() for trusted SQL expressions and never pass user input to it",
                    condition.column
                ));
            }
            self.validate_where_reference("WHERE column", &condition.column, known_qualifiers)?;
        }

        // The other column of a column comparison is rendered the same way.
        if let ConditionValue::Column(other) = &condition.value {
            if !self.is_column_reference(other) {
                return Err(format!(
                    "unsafe WHERE comparison column '{}': expected a column or table.column reference",
                    other
                ));
            }
            self.validate_where_reference("WHERE column", other, known_qualifiers)?;
        }

        Ok(())
    }

    /// A WHERE column, which inside `where_has` may also be an enclosing
    /// query's: one of its model is checked against that model.
    pub(super) fn validate_where_reference(
        &self,
        kind: &str,
        value: &str,
        known_qualifiers: Option<&BTreeSet<String>>,
    ) -> std::result::Result<(), String> {
        if let Some((table, _)) = self.simple_column_reference(value)
            && !table.is_empty()
            && !self.model.owns_table_reference(table)
            && let Some(model) = self.outer_table(table).and_then(|outer| outer.model)
        {
            return QueryView { model, ..*self }.validate_model_column_reference(kind, value, None);
        }
        self.validate_model_column_reference(kind, value, known_qualifiers)
    }

    /// Refuse a raw template whose `?` placeholders and values do not pair up,
    /// which would shift PostgreSQL's `$n` numbering or leave a marker unbound.
    fn validate_template(
        kind: &str,
        sql: &str,
        values: &[crate::internal::Value],
    ) -> std::result::Result<(), String> {
        let placeholders = db_sql::count_template_placeholders(sql);
        if placeholders == values.len() {
            return Ok(());
        }
        Err(format!(
            "{kind} '{sql}' has {placeholders} placeholder(s) but {} bound value(s)",
            values.len()
        ))
    }

    pub(in crate::query) fn validate_window_function(
        &self,
        window_function: &WindowFunction,
        known_qualifiers: Option<&BTreeSet<String>>,
    ) -> std::result::Result<(), String> {
        db_sql::validate_identifier("window alias", &window_function.alias)?;

        for column in &window_function.partition_by {
            self.validate_model_column_reference(
                "window PARTITION BY column",
                column,
                known_qualifiers,
            )?;
        }

        for (column, _) in &window_function.order_by {
            self.validate_model_column_reference(
                "window ORDER BY column",
                column,
                known_qualifiers,
            )?;
        }

        let function = &window_function.function;
        if let Some(column) = function.column() {
            self.validate_model_column_reference(
                "window function column",
                column,
                known_qualifiers,
            )?;
        }
        match function {
            WindowFunctionType::Lag(_, _, Some(default))
            | WindowFunctionType::Lead(_, _, Some(default)) => {
                db_sql::validate_raw_sql_fragment("LAG/LEAD default expression", default)?;
            }
            WindowFunctionType::Custom(expression) => {
                db_sql::validate_raw_sql_fragment("window function expression", expression)?;
            }
            _ => {}
        }

        Ok(())
    }

    pub(in crate::query) fn validate_cte_clause(cte: &CTE) -> std::result::Result<(), String> {
        db_sql::validate_identifier("CTE name", &cte.name)?;

        if let Some(columns) = &cte.columns {
            for column in columns {
                db_sql::validate_identifier("CTE column", column)?;
            }
        }

        // A CTE's body is parenthesized, so a UNION inside it stays inside it.
        match cte.query {
            Some(_) => Ok(()),
            None => db_sql::validate_compound_subquery_sql(&cte.query_sql),
        }
    }

    /// Refuse an embedded query (subquery, CTE, union operand) bound to another
    /// database or transaction than this one: it renders into this statement,
    /// so it would silently run here instead.
    pub(super) fn ensure_operands_share_connection(&self) -> Result<()> {
        if self.clauses.operand_databases.is_empty() {
            return Ok(());
        }
        let outer = self.current_db()?.__get_connection()?;
        for database in &self.clauses.operand_databases {
            if !database.__get_connection()?.is_same(&outer) {
                return Err(Error::query(
                    "query operand is bound to a different database or transaction",
                ));
            }
        }
        Ok(())
    }

    /// Check the bound ORDER BY term at `index`: a union's ORDER BY sorts
    /// its result rows by their output names, which such a term is not, and
    /// `in_order_of()` names a column as a filter does.
    fn validate_order_term(
        &self,
        index: usize,
        qualifiers: Option<&BTreeSet<String>>,
    ) -> Result<()> {
        if !self.clauses.unions.is_empty() {
            return Err(Error::query(
                "order_by() of an expression, in_order_of(), order_by_related_count(), order_by_aggregate(), order_nulls_last(), order_by_raw_with() and in_random_order() cannot order a union(), whose ORDER BY sorts its result rows by output name",
            ));
        }
        match self.clauses.order_terms.get(index) {
            Some(crate::query::advanced::OrderTerm::Position { column, .. }) => {
                self.ensure_encrypted_input_is_comparable(column, "in_order_of()")?;
                self.validate_order_or_group_value(
                    "in_order_of() column",
                    column,
                    false,
                    qualifiers,
                )
                .map_err(Error::query)
            }
            Some(crate::query::advanced::OrderTerm::Count(_))
                if !self.clauses.group_by.is_empty() =>
            {
                Err(Error::query(
                    "order_by_related_count() cannot order a group_by() query: its count is correlated with each row's key, which a group does not have",
                ))
            }
            Some(crate::query::advanced::OrderTerm::Aggregate(aggregate)) => {
                if self.clauses.group_by.is_empty() {
                    return Err(Error::query(
                        "order_by_aggregate() orders groups, and the query has no group_by(): name the columns whose values form each group",
                    ));
                }
                // A computed input was checked with the query's other expressions.
                let Some((column, operation)) = aggregate.compared_column() else {
                    return Ok(());
                };
                self.ensure_encrypted_input_is_comparable(column, operation)?;
                self.validate_order_or_group_value(
                    "order_by_aggregate() column",
                    column,
                    false,
                    qualifiers,
                )
                .map_err(Error::query)
            }
            // Its columns were checked with the query's other expressions.
            Some(crate::query::advanced::OrderTerm::Expression(value)) => {
                if !self.clauses.group_by.is_empty() && !self.clauses.group_by.contains(value) {
                    self.ensure_reads_groups(
                        value,
                        "ORDER BY of an expression group_by() was not given",
                    )?;
                }
                if value.is_constant() {
                    return Err(Error::query(
                        "ORDER BY was given a value that reads no column, which sorts nothing: name a column, or compute the value from one",
                    ));
                }
                if self
                    .expression_type(value)
                    .as_ref()
                    .is_some_and(crate::query::sql::rendering::is_document)
                {
                    return Err(Error::query(
                        "ORDER BY of an expression cannot read a JSON or array column, which the databases do not order alike",
                    ));
                }
                Ok(())
            }
            Some(crate::query::advanced::OrderTerm::Raw { sql, values }) => {
                db_sql::validate_raw_sql_fragment("ORDER BY raw SQL", sql)
                    .and_then(|()| Self::validate_template("ORDER BY raw SQL", sql, values))
                    .map_err(Error::query)
            }
            Some(
                crate::query::advanced::OrderTerm::Count(_)
                | crate::query::advanced::OrderTerm::NullRank(_)
                | crate::query::advanced::OrderTerm::Random,
            ) => Ok(()),
            None => Err(Error::internal(format!(
                "ORDER BY term {index} is missing from the query"
            ))),
        }
    }

    pub(super) fn validate_query_fragments(&self) -> Result<()> {
        self.ensure_operands_share_connection()?;
        let qualifiers = self.known_qualifiers();
        // Only WHERE conditions may name an enclosing query's tables.
        let mut condition_qualifiers = qualifiers.clone();
        condition_qualifiers.extend(self.clauses.outer.iter().map(|o| o.qualifier.clone()));
        let qualifiers = Some(&qualifiers);

        for condition in self.all_conditions() {
            self.validate_condition(condition, Some(&condition_qualifiers))
                .map_err(Error::query)?;
            if let ConditionValue::Column(other) = &condition.value {
                self.ensure_encrypted_input_is_comparable(other, "a column comparison")?;
            }
            if let ConditionValue::Expression(comparison) = &condition.value {
                self.check_expression_comparison(comparison, Some(&condition_qualifiers))?;
            }
            // An encrypted `None` is stored as NULL, so only NULL tests mean anything.
            if !condition.column.is_empty()
                && !matches!(
                    condition.operator,
                    Operator::IsNull | Operator::IsNotNull | Operator::Raw
                )
            {
                self.ensure_encrypted_input_is_comparable(
                    &condition.column,
                    "a filter other than where_null()/where_not_null()",
                )?;
            }
        }

        for (expression, operation) in self.held_expressions() {
            self.check_expression(expression, operation, qualifiers)?;
        }
        self.check_groups()?;

        for (column, _) in &self.clauses.order_by {
            if let Some(index) = super::bound_order_index(column) {
                self.validate_order_term(index, qualifiers)?;
                continue;
            }
            if raw_order_by_expression(column).is_none() {
                self.ensure_encrypted_input_is_comparable(order_reference(column), "ORDER BY")?;
            }
            self.validate_order_or_group_value("ORDER BY column", column, true, qualifiers)
                .map_err(Error::query)?;
        }

        for column in self
            .clauses
            .group_by
            .iter()
            .filter_map(crate::query::Expression::lone_column)
        {
            self.ensure_encrypted_input_is_comparable(column, "GROUP BY")?;
            self.validate_order_or_group_value("GROUP BY column", column, false, qualifiers)
                .map_err(Error::query)?;
        }

        for (column, operation) in &self.clauses.having_comparisons {
            self.ensure_encrypted_input_is_comparable(column, operation)?;
        }
        for clause in &self.clauses.having_conditions {
            let crate::query::HavingClause::Raw {
                sql: having,
                values: bindings,
            } = clause
            else {
                continue;
            };
            db_sql::validate_having_sql_fragment("HAVING raw SQL", having).map_err(Error::query)?;
            Self::validate_template("HAVING raw SQL", having, bindings).map_err(Error::query)?;
        }

        if let Some(columns) = &self.clauses.select_columns {
            for column in columns {
                self.validate_select_value(column, qualifiers)
                    .map_err(Error::query)?;
            }
        }
        self.validate_projection_names().map_err(Error::query)?;

        if self.is_distinct() {
            self.ensure_distinct_projection_is_comparable()?;
            self.validate_distinct_order_by().map_err(Error::query)?;
        }

        // A raw arm's SQL was checked when it was added, under its method's name.
        for union in &self.clauses.unions {
            if let crate::query::Operand::Sql {
                sql,
                values: Some(values),
            } = &union.operand
            {
                Self::validate_template("UNION raw SQL", sql, values).map_err(Error::query)?;
            }
        }
        self.ensure_union_projections_are_valid()?;

        for window_function in &self.clauses.window_functions {
            self.validate_window_function(window_function, qualifiers)
                .map_err(Error::query)?;
            // Window inputs refer to source columns, not SELECT aliases.
            let comparable = |column: &str, operation: &str| match self.column_source(column) {
                Some((table, column)) => {
                    self.ensure_encrypted_source_is_comparable(&table, &column, operation)
                }
                None => Ok(()),
            };
            match &window_function.function {
                WindowFunctionType::Min(column) | WindowFunctionType::Max(column) => {
                    comparable(column, "window MIN/MAX")?
                }
                WindowFunctionType::Sum(column) | WindowFunctionType::Avg(column) => {
                    comparable(column, "window SUM/AVG")?
                }
                _ => {}
            }
            for column in &window_function.partition_by {
                comparable(column, "window PARTITION BY")?;
            }
            for (column, _) in &window_function.order_by {
                comparable(column, "window ORDER BY")?;
            }
        }

        for cte in &self.clauses.ctes {
            Self::validate_cte_clause(cte).map_err(Error::query)?;
        }

        Ok(())
    }
}

impl<M: Model> QueryBuilder<M> {
    /// Fail this query when `operand`, a query it embeds through `method`,
    /// could not run on its own; `what` names the operand in the message. The
    /// tables `operand` reads become this query's cache dependencies too.
    pub(in crate::query) fn absorb_operand_error<N: Model>(
        &mut self,
        what: &str,
        method: &str,
        operand: &QueryBuilder<N>,
    ) {
        self.clauses
            .dependencies
            .extend(operand.view().cache_tables());
        self.clauses
            .operand_databases
            .extend(operand.database.iter().cloned());
        self.clauses
            .operand_databases
            .extend(operand.clauses.operand_databases.iter().cloned());
        if let Err(err) = operand.view().ensure_query_is_executable() {
            self.invalidate_query(format!("invalid {what} for {method}(): {err}"));
        }
    }
}
