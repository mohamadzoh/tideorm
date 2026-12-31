//! `first_or_create()` and `update_or_create()`: the row a query matches, or
//! a new one that matches it.

use super::*;
use crate::orm::sql_builder::ArrayType;

/// What [`QueryBuilder::first_or_create`] and
/// [`QueryBuilder::update_or_create`] did: found a row the query matches,
/// or created one.
#[derive(Debug, Clone, PartialEq)]
#[must_use = "the model is inside: take it with `into_model()`"]
pub enum FoundOrCreated<M> {
    /// A row matched the query: as read by `first_or_create`, as updated by
    /// `update_or_create`.
    Found(M),
    /// No row matched, so the model was created: the row as stored.
    Created(M),
}

impl<M> FoundOrCreated<M> {
    /// The model, found or created.
    pub fn into_model(self) -> M {
        match self {
            Self::Found(model) | Self::Created(model) => model,
        }
    }

    /// The model, found or created, borrowed.
    pub fn model(&self) -> &M {
        match self {
            Self::Found(model) | Self::Created(model) => model,
        }
    }

    /// Whether the model was created rather than found.
    pub fn was_created(&self) -> bool {
        matches!(self, Self::Created(_))
    }
}

impl<M: Model> QueryBuilder<M> {
    /// The first row the query matches, or `model`, created, when it matches
    /// none.
    ///
    /// Each `where_eq` on one of the model's own columns is copied into
    /// `model` before it is created, so the new row matches the query and a
    /// second call finds it; a `where_null`, or a `where_eq` with `None`,
    /// leaves the field NULL, and is an error for a field that cannot hold
    /// NULL. A plain unique index lets any number of NULLs in, so two callers
    /// at once can still create two rows with a NULL unless the index says
    /// otherwise (a partial unique index, or PostgreSQL's
    /// `NULLS NOT DISTINCT`). The insert runs in a transaction of its own (a
    /// savepoint inside an enclosing one), so when another caller creates a
    /// matching row first and a unique index refuses this one, the row the
    /// other created is read and returned as found; without such an index two
    /// callers can both create one. `create()` runs the model's callbacks and
    /// validation as it always does.
    ///
    /// Inside a MySQL or MariaDB transaction that read takes a shared lock
    /// (`FOR UPDATE` on TiDB, which has no shared lock), as a plain read would
    /// see the transaction's snapshot, from before the other row was
    /// committed. MariaDB 11.6+ (with its default `innodb_snapshot_isolation`)
    /// reports the row changed: run such a call in a retried transaction
    /// there. A PostgreSQL `REPEATABLE READ`
    /// transaction, or YugabyteDB's snapshot isolation, cannot see the other
    /// row at all and returns the unique violation, which
    /// [`transaction_retrying`](crate::Database::transaction_retrying) does
    /// not retry (it may come from another unique key): retry such a
    /// transaction yourself when `is_unique_violation()`. A `SERIALIZABLE` one
    /// reports a serialization failure instead, which it does retry.
    ///
    /// A query with a `union()`, `group_by()` or `having()` is refused: its
    /// rows are not the model's. So is any filter the created row might not
    /// match, so that each call could create another: a filter other than
    /// `where_eq` or `where_null` on the model's own columns, one on a `created_at` or
    /// `updated_at` TideORM stamps itself, a join, an OR group, `offset()`,
    /// `skip_locked()` or `only_trashed()`.
    ///
    /// Run this example with the `sqlite` feature.
    ///
    /// ```
    /// # #[cfg(feature = "sqlite")]
    /// # {
    /// use tideorm::prelude::*;
    /// # #[tideorm::model(table = "users")]
    /// # struct User { #[tideorm(primary_key, auto_increment)] id: i64, email: String, name: String }
    /// # tokio::runtime::Runtime::new().unwrap().block_on(async {
    /// # TideConfig::init().database("sqlite::memory:").max_connections(1).models::<(User,)>().sync(true).connect().await?;
    /// let ada = User { id: 0, email: String::new(), name: "Ada".into() };
    /// let first = User::query()
    ///     .where_eq(User::EMAIL, "ada@example.com")
    ///     .first_or_create(ada.clone())
    ///     .await?;
    /// assert!(first.was_created());
    /// assert_eq!(first.model().email, "ada@example.com");
    /// let again = User::query()
    ///     .where_eq(User::EMAIL, "ada@example.com")
    ///     .first_or_create(ada)
    ///     .await?;
    /// assert!(!again.was_created());
    /// assert_eq!(again.into_model().id, first.into_model().id);
    /// # Ok::<(), tideorm::Error>(())
    /// # }).unwrap();
    /// # }
    /// ```
    pub async fn first_or_create(mut self, model: M) -> Result<FoundOrCreated<M>> {
        crate::model::__ensure_writable::<M>("first_or_create")?;
        self.ensure_lookup_reads_models("first_or_create()")?;
        // A cached row may be stale: what is found is updated or decides a create.
        self = self.no_cache();
        if let Some(found) = self.clone().first().await? {
            return Ok(FoundOrCreated::Found(found));
        }
        let model = self.matching_model(model)?;
        match self.create_on_own_level(model).await {
            Ok(created) => Ok(FoundOrCreated::Created(created)),
            Err(error) if error.is_unique_violation() => match self.current_match().await? {
                Some(found) => Ok(FoundOrCreated::Found(found)),
                None => Err(error),
            },
            Err(error) => Err(error),
        }
    }

    /// The first row the query matches with `apply`'s changes, updated, or
    /// `model` with them, created, when it matches none.
    ///
    /// `apply` makes the same changes either way, so it is the one place
    /// the values live; the update writes only the columns that changed. The
    /// creation follows [`first_or_create`](Self::first_or_create): the
    /// query's `where_eq` and `where_null` filters are copied into `model`, and a row another
    /// caller created first is found and updated instead. The read and the
    /// update are two statements, so two callers updating one row can both
    /// apply their change to the value they read: move a counter with
    /// [`Model::increment`] instead.
    ///
    /// Run this example with the `sqlite` feature.
    ///
    /// ```
    /// # #[cfg(feature = "sqlite")]
    /// # {
    /// use tideorm::prelude::*;
    /// # #[tideorm::model(table = "users")]
    /// # struct User { #[tideorm(primary_key, auto_increment)] id: i64, email: String, name: String }
    /// # tokio::runtime::Runtime::new().unwrap().block_on(async {
    /// # TideConfig::init().database("sqlite::memory:").max_connections(1).models::<(User,)>().sync(true).connect().await?;
    /// let blank = User { id: 0, email: String::new(), name: String::new() };
    /// let created = User::query()
    ///     .where_eq(User::EMAIL, "ada@example.com")
    ///     .update_or_create(blank.clone(), |user| user.name = "Ada".into())
    ///     .await?;
    /// assert!(created.was_created());
    /// let renamed = User::query()
    ///     .where_eq(User::EMAIL, "ada@example.com")
    ///     .update_or_create(blank, |user| user.name = "Ada Lovelace".into())
    ///     .await?;
    /// assert!(!renamed.was_created());
    /// assert_eq!(renamed.into_model().name, "Ada Lovelace");
    /// # Ok::<(), tideorm::Error>(())
    /// # }).unwrap();
    /// # }
    /// ```
    pub async fn update_or_create<F>(mut self, model: M, apply: F) -> Result<FoundOrCreated<M>>
    where
        F: Fn(&mut M) + Send + Sync,
    {
        crate::model::__ensure_writable::<M>("update_or_create")?;
        self.ensure_lookup_reads_models("update_or_create()")?;
        // A cached row may be stale: what is found is updated or decides a create.
        self = self.no_cache();
        if let Some(found) = self.clone().first().await? {
            return self.update_found(found, &apply).await;
        }
        let mut model = self.matching_model(model)?;
        apply(&mut model);
        match self.create_on_own_level(model).await {
            Ok(created) => Ok(FoundOrCreated::Created(created)),
            Err(error) if error.is_unique_violation() => match self.current_match().await? {
                Some(found) => self.update_found(found, &apply).await,
                None => Err(error),
            },
            Err(error) => Err(error),
        }
    }

    /// Refuse a lookup whose rows are not the model's own, or whose filters
    /// the created row could fail: only `where_eq` and `where_null` are copied into it,
    /// so any other filter could leave each call creating another row.
    fn ensure_lookup_reads_models(&self, terminal: &str) -> Result<()> {
        let modifier = if !self.clauses.unions.is_empty() {
            "union()"
        } else if !self.clauses.group_by.is_empty() {
            "group_by()"
        } else if !self.clauses.having_conditions.is_empty() {
            "having()"
        } else {
            return self.ensure_lookup_filters_are_copied(terminal);
        };
        Err(Error::query(format!(
            "{terminal} does not support {modifier}: its rows are not {} rows that could be found or created",
            M::table_name()
        )))
    }

    /// Whether an insert writes the current time to `column` over the value
    /// copied into it: a `created_at` or `updated_at`, by field or column
    /// name, of one of the two types the derive stamps.
    fn is_stamped(column: &str) -> bool {
        let Some(column) = M::own_column_name(column) else {
            return false;
        };
        [Some(column), M::canonical_field_name(column)]
            .into_iter()
            .flatten()
            .any(|name| matches!(name, "created_at" | "updated_at"))
            && M::column_from_str(column).is_some_and(|column| {
                matches!(
                    M::get_value_type(column),
                    ArrayType::ChronoDateTimeUtc | ArrayType::ChronoDateTime
                )
            })
    }

    /// Refuse a filter that `matching_model` cannot copy into the row it
    /// creates, which that row might then not match.
    fn ensure_lookup_filters_are_copied(&self, terminal: &str) -> Result<()> {
        let copied = |condition: &WhereCondition| {
            matches!(
                (&condition.operator, &condition.value),
                // `where_eq` with a `None` holds no value.
                (
                    Operator::Eq,
                    ConditionValue::Single(_) | ConditionValue::None
                ) | (Operator::IsNull, _)
            ) && M::own_column_name(&condition.column).is_some()
                && !Self::is_stamped(&condition.column)
        };
        let modifier = if self.clauses.only_trashed {
            "only_trashed(), whose rows a created row is never one of"
        } else if self.clauses.offset_value.is_some() {
            "offset(), which can skip the row it would find"
        } else if self.clauses.lock_behavior
            == Some(crate::orm::sql_builder::LockBehavior::SkipLocked)
        {
            "skip_locked(), which can skip the row it would find"
        } else if !self.clauses.joins.is_empty() {
            "a join"
        } else if !self.clauses.or_groups.is_empty() {
            "an OR group"
        } else if let Some(condition) = self.clauses.conditions.iter().find(|c| !copied(c)) {
            return Err(Error::query(format!(
                "{terminal} copies the query's where_eq and where_null filters on {table}'s own \
                 columns into the row it creates, and this query also filters on {column}, which that row might \
                 not match, so each call could create another: read the row with first() and \
                 create it yourself",
                table = M::table_name(),
                column = match (&condition.value, condition.column.as_str()) {
                    (ConditionValue::Expression(_), _) => "an expression",
                    (_, "") => "raw SQL",
                    (_, column) => column,
                },
            )));
        } else {
            return Ok(());
        };
        Err(Error::query(format!(
            "{terminal} does not support {modifier}: only where_eq and where_null filters on \
             {}'s own columns describe the row it would create",
            M::table_name()
        )))
    }

    /// The row the query matches now, read as it stands on the server: a
    /// MySQL-family transaction otherwise reads the snapshot its first read
    /// took, which cannot see the row a racing caller committed since. The
    /// lock is shared: the refused insert already holds one on the key, and
    /// two losers each upgrading theirs to `FOR UPDATE` would deadlock. A
    /// query's own `lock_for_update()` is kept, so two such losers can still
    /// deadlock, which `transaction_retrying` retries. TiDB refuses a shared
    /// lock, and its `FOR UPDATE` reads the latest row (pessimistic mode, its
    /// default), taking only exclusive locks, so there is no upgrade to deadlock on.
    async fn current_match(&self) -> Result<Option<M>> {
        let query = self.clone();
        let (in_transaction, tidb) = {
            let connection = self.current_db()?.__get_connection()?;
            (
                matches!(connection, crate::database::ConnectionRef::Transaction(..)),
                connection.server() == Some(crate::config::DatabaseServer::TiDb),
            )
        };
        match self.view().db_type_for_sql()? {
            DatabaseType::MySQL if in_transaction && tidb => query.lock_for_update().first().await,
            DatabaseType::MySQL | DatabaseType::MariaDB if in_transaction => {
                query.lock_for_share().first().await
            }
            _ => query.first().await,
        }
    }

    /// `model` with the value of each `where_eq` and `where_null` on one of
    /// its own columns, so the row it is created as matches the query.
    fn matching_model(&self, mut model: M) -> Result<M> {
        for condition in &self.clauses.conditions {
            let Some(column) = M::own_column_name(&condition.column) else {
                continue;
            };
            match (&condition.operator, &condition.value) {
                (Operator::IsNull, _) | (Operator::Eq, ConditionValue::None) => {
                    Self::set_null(&mut model, column)?;
                }
                (Operator::Eq, ConditionValue::Single(value)) => {
                    let json_null = crate::query::is_json_null(value);
                    if json_null && !self.view().is_json_column(column) {
                        Self::set_null(&mut model, column)?;
                    } else if json_null {
                        // The JSON `null` document, which is not SQL NULL.
                        model.set_field_value(column, value.clone())?;
                    } else {
                        let column_type = crate::internal::column_type_of::<M>(column);
                        let value = crate::internal::column_value(value, column_type.as_ref());
                        model.set_field_value(column, value)?;
                    }
                }
                _ => {}
            }
        }
        Ok(model)
    }

    /// Set the field of `column` to NULL, refusing one that cannot hold it,
    /// whose created row would never match the query.
    fn set_null(model: &mut M, column: &str) -> Result<()> {
        // Through JSON, as a typed NULL has to be of the field's exact type.
        let field = M::canonical_field_name(column).unwrap_or(column);
        let refused = model
            .set_field_json(field, serde_json::Value::Null)
            .is_err()
            || model
                .field_value(field)
                .is_some_and(|value| !crate::query::is_sql_null(&value));
        if refused {
            return Err(Error::query(format!(
                "cannot create a {table} row matching the NULL filter on {column}: its field \
                 cannot hold NULL",
                table = M::table_name()
            )));
        }
        Ok(())
    }

    /// Create `model` on the query's database in a transaction of its own,
    /// a savepoint inside an enclosing one, so a refused insert leaves an
    /// enclosing transaction usable for the read that follows.
    async fn create_on_own_level(&self, model: M) -> Result<M> {
        // Checked before the level of its own makes the create look enclosed.
        self.ensure_runs_in_transaction("insert")?;
        let db = self.current_db()?;
        db.transaction(async move |_| M::create(model).await).await
    }

    /// `found` with `apply`'s changes, updated on the query's database.
    async fn update_found<F>(&self, mut found: M, apply: &F) -> Result<FoundOrCreated<M>>
    where
        F: Fn(&mut M) + Send + Sync,
    {
        apply(&mut found);
        let db = self.current_db()?;
        let updated = db.scope(found.update()).await?;
        Ok(FoundOrCreated::Found(updated))
    }
}
