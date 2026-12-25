//! `aggregates_per_group()`: one row per group, its group columns and its
//! aggregates read as `aggregates()` reads them.

use super::*;

use crate::orm::sql_builder::LockType;

/// The terminal the errors below name.
const TERMINAL: &str = "aggregates_per_group()";

impl<M: Model> QueryBuilder<M> {
    /// Compute aggregates for each group of rows: one row per group, holding
    /// the [`group_by()`](Self::group_by) columns in the order they were
    /// added, then the aggregates in the order of `aggregates`.
    ///
    /// Each row is read into `T` by position: a tuple, a struct (serde reads
    /// one from a sequence, field by field) or a `serde_json::Value`, which
    /// holds the row as an array. Every value is read as
    /// [`aggregates()`](Self::aggregates) reads it: a `SUM` is never read
    /// through a float, so an integer total past 2^53 or a `Decimal` total
    /// stays exact (SQLite, which has no decimal arithmetic, adds a decimal
    /// column as floats), and a group column, a `MIN` and a `MAX` read as their
    /// column does, a date as a date, a joined model's column (`"users.name"`)
    /// included. An enum column of the model's own read into its enum type
    /// reads as its variant, even one stored as its `string_value`; read into
    /// a `String` or a `serde_json::Value`, or from a joined model, it is the
    /// value stored. An `AVG`, `MIN` or `MAX` over only NULL values is NULL, and
    /// the rows whose group column is NULL form one group, whose column is
    /// NULL: read those as `Option`s.
    ///
    /// ```ignore
    /// let regions: Vec<(String, Decimal, u64)> = Order::query()
    ///     .where_eq(Order::PAID, true)
    ///     .group_by(Order::REGION)
    ///     .having(Aggregate::sum(Order::TOTAL).gt(5_000))
    ///     .order_asc(Order::REGION)
    ///     .limit(10)
    ///     .aggregates_per_group(&[Aggregate::sum(Order::TOTAL), Aggregate::count()])
    ///     .await?;
    /// ```
    ///
    /// Filters, joins, the soft-delete scope, [`having()`](Self::having),
    /// CTEs and the ordering apply, and `limit()` and `offset()` count groups,
    /// not the rows they are made of. Order by group columns: the outputs
    /// carry generated names. The group columns and aggregates replace any
    /// `select()`, `select_raw()` or `distinct()`. With no aggregates, each
    /// row holds the group columns alone.
    ///
    /// Without `group_by()` the query fails (read one row over all the rows
    /// with [`aggregates()`](Self::aggregates)), and so it does with a
    /// `union()`, a `window()` or a row lock. An encrypted column is refused
    /// as a group column and as the input of any aggregate but
    /// [`Aggregate::Count`], since equal values have different ciphertexts.
    ///
    /// Run this example with the `sqlite` feature.
    ///
    /// ```
    /// # #[cfg(feature = "sqlite")]
    /// # {
    /// use tideorm::prelude::*;
    /// # #[tideorm::model(table = "users", soft_delete)]
    /// # struct User { #[tideorm(primary_key)] id: i64, name: String, active: bool, created_at: Option<chrono::DateTime<chrono::Utc>>, deleted_at: Option<chrono::DateTime<chrono::Utc>> }
    /// # tokio::runtime::Runtime::new().unwrap().block_on(async {
    /// # TideConfig::init().database("sqlite::memory:").max_connections(1).models::<(User,)>().sync(true).connect().await?;
    /// # Database::execute("INSERT INTO users (id, name, active) VALUES (1, 'Ada', 1), (2, 'Bo', 0), (3, 'Cy', 1)").await?;
    /// let per_state: Vec<(bool, u64, Option<i64>)> = User::query()
    ///     .group_by(User::ACTIVE)
    ///     .order_asc(User::ACTIVE)
    ///     .aggregates_per_group(&[Aggregate::count(), Aggregate::max(User::ID)])
    ///     .await?;
    /// assert_eq!(per_state, [(false, 1, Some(2)), (true, 2, Some(3))]);
    /// # Ok::<(), tideorm::Error>(())
    /// # }).unwrap();
    /// # }
    /// ```
    pub async fn aggregates_per_group<T: serde::de::DeserializeOwned>(
        self,
        aggregates: &[Aggregate],
    ) -> Result<Vec<T>> {
        let query = self.into_grouped_query()?;
        query.view().ensure_query_is_executable()?;
        query.view().ensure_row_limit()?;
        for (column, operation) in aggregates.iter().filter_map(Aggregate::compared_column) {
            if let Some(reason) = query.aggregate_column_refusal(column) {
                return Err(Error::query(reason));
            }
            query
                .view()
                .ensure_encrypted_column_is_comparable(column, operation)?;
        }

        let db_type = query.view().db_type_for_sql()?;
        let aliases = query.grouped_output_aliases(aggregates.len());
        let (sql, params) = query.grouped_aggregate_sql(db_type, aggregates, &aliases)?;
        // Every group column, and every MIN or MAX, reads as its column.
        let columns = query
            .clauses
            .group_by
            .iter()
            .map(|column| Some(column.as_str()))
            .chain(aggregates.iter().map(Aggregate::extreme_column));
        let (output_types, sources) = query.view().extreme_outputs(
            aliases
                .iter()
                .zip(columns)
                .filter_map(|(alias, column)| Some((alias.as_str(), column?))),
        );
        let rows = query
            .fetch_aggregate_json(&sql, params, &output_types, &sources)
            .await?;
        rows.iter()
            .map(|row| {
                query.decode_aggregate_row(Some(row), &aliases, &output_types, &sources, TERMINAL)
            })
            .collect()
    }

    /// This query, ready to read one row per group: refused without
    /// `group_by()` and with a modifier a grouped row cannot carry, and
    /// without its projection, which the generated one replaces.
    fn into_grouped_query(mut self) -> Result<Self> {
        if self.clauses.group_by.is_empty() {
            return Err(Error::query(format!(
                "{TERMINAL} needs group_by(): name the columns whose values form each group, or read one row over all the rows with aggregates()"
            )));
        }
        let lock = match self.clauses.lock {
            Some(LockType::Update) => Some("lock_for_update()"),
            Some(_) => Some("lock_for_share()"),
            None => None,
        };
        let refusal = if !self.clauses.unions.is_empty() {
            Some((
                "union()",
                "the other queries of a union keep their own projection, which the group columns and aggregates would not line up with; read each query's groups on its own",
            ))
        } else if !self.clauses.window_functions.is_empty() {
            Some((
                "window()",
                "a window function gives each input row a value, which a row per group has no place for; read those rows with get_json() or get_as()",
            ))
        } else {
            lock.map(|lock| {
                (
                    lock,
                    "a group is not one stored row that could be locked, and PostgreSQL refuses a lock beside GROUP BY; lock the rows with get() in the same transaction",
                )
            })
        };
        if let Some((modifier, reason)) = refusal {
            return Err(Error::query(format!(
                "{TERMINAL} does not support {modifier}: {reason}"
            )));
        }

        self.clauses.select_columns = None;
        // The `distinct()` marker goes with the projection: every row of a
        // grouped read holds its group columns, so no two rows are alike.
        self.clauses.raw_select_expressions.clear();
        self.clauses.subquery_select_expressions.clear();
        Ok(self)
    }

    /// A name of its own for each output: `tideorm_group_<n>` for each group
    /// column, then `tideorm_aggregate_<n>` for each aggregate.
    ///
    /// Two group columns may share a name (`orders.status`,
    /// `customers.status`), which would name two outputs alike, and an output
    /// named as one of the query's columns would be what a bare name in
    /// ORDER BY or HAVING reads. Names are compared without case, as MySQL
    /// and SQLite compare them.
    fn grouped_output_aliases(&self, aggregates: usize) -> Vec<String> {
        let groups = (0..self.clauses.group_by.len()).map(|index| format!("tideorm_group_{index}"));
        let values = (0..aggregates).map(|index| format!("tideorm_aggregate_{index}"));
        let joined: Vec<&str> = self
            .clauses
            .joins
            .iter()
            .flat_map(|join| self.view().joined_column_names(join).iter().copied())
            .collect();
        let mut aliases: Vec<String> = Vec::with_capacity(self.clauses.group_by.len() + aggregates);
        for base in groups.chain(values) {
            let alias = db_sql::unused_name(&base, |name| {
                aliases
                    .iter()
                    .map(String::as_str)
                    .chain(M::column_names().iter().copied())
                    .chain(joined.iter().copied())
                    .any(|taken| taken.eq_ignore_ascii_case(name))
            });
            aliases.push(alias);
        }
        aliases
    }

    /// `SELECT <group columns>, <aggregates>`, each under its alias, as the
    /// statement [`get()`](Self::get) runs, so the filters, the joins, the
    /// soft-delete scope, GROUP BY and HAVING, the CTEs, the ordering, the
    /// limit and the offset all apply, the limit and offset to the groups.
    fn grouped_aggregate_sql(
        &self,
        db_type: DatabaseType,
        aggregates: &[Aggregate],
        aliases: &[String],
    ) -> Result<(String, Vec<Value>)> {
        let format_column = |column: &str| self.format_aggregate_column(db_type, column);
        // A group column is written as GROUP BY writes it.
        let outputs = self
            .clauses
            .group_by
            .iter()
            .map(|column| self.view().format_column_for_db(db_type, column))
            .chain(
                aggregates
                    .iter()
                    .map(|aggregate| aggregate.render(&format_column)),
            );
        let mut grouped = self.clone();
        grouped.clauses.raw_select_expressions = outputs
            .zip(aliases)
            .map(|(expression, alias)| {
                format!("{} AS {}", expression, db_sql::quote_ident(db_type, alias))
            })
            .collect();
        db_sql::built(db_type, &grouped.view().select_statement(db_type)?)
    }
}
