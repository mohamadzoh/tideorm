//! [`QueryBuilder::with_count`]: a query's models, each with how many rows
//! of related models it has, read in one statement.

use super::*;

use crate::columns::IntoColumnName;
use crate::orm::sql_builder::Alias;
use crate::query::Subquery;

/// How many related rows one model has, by the name each
/// [`with_count`](QueryBuilder::with_count) gave its count.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RelatedCounts(Vec<(String, u64)>);

impl RelatedCounts {
    /// The count named `name`, if the query counted one by that name.
    pub fn get(&self, name: &str) -> Option<u64> {
        self.0
            .iter()
            .find(|(counted, _)| counted == name)
            .map(|(_, count)| *count)
    }

    /// Every count, in the order the query asked for them.
    pub fn iter(&self) -> impl Iterator<Item = (&str, u64)> {
        self.0.iter().map(|(name, count)| (name.as_str(), *count))
    }
}

/// Serializes as a map of each count's name to the count:
/// `{"posts": 3, "comments": 12}`.
impl serde::Serialize for RelatedCounts {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.collect_map(self.iter())
    }
}

/// `counts["posts"]`: the count named `posts`.
///
/// # Panics
///
/// When the query counted nothing by that name.
impl std::ops::Index<&str> for RelatedCounts {
    type Output = u64;

    fn index(&self, name: &str) -> &u64 {
        self.0
            .iter()
            .find(|(counted, _)| counted == name)
            .map(|(_, count)| count)
            .unwrap_or_else(|| panic!("no related count named `{name}` was asked for"))
    }
}

/// A query whose models are read with counts of their related rows, as
/// [`QueryBuilder::with_count`] starts one. Add counts with
/// [`with_count`](Self::with_count) and read with [`get`](Self::get).
#[must_use = "a counting query reads nothing until `get` is awaited"]
pub struct CountingQuery<M: Model> {
    query: QueryBuilder<M>,
    counts: Vec<(String, Subquery)>,
}

impl<M: Model> QueryBuilder<M> {
    /// Read each model with how many related `R` rows `constrain` keeps for
    /// it, named `name`: `R`'s rows whose `foreign_key` holds this model's
    /// `local_key`, as [`where_has`](Self::where_has) relates them, with
    /// `R`'s soft-delete scope. The count is a correlated subquery of the
    /// one statement that reads the models, so a model with no related rows
    /// counts 0.
    ///
    /// Shape the query first: the [`CountingQuery`] it returns takes more
    /// counts and reads. To sort by a count, add
    /// [`order_by_related_count`](Self::order_by_related_count) with the
    /// same keys before it.
    ///
    /// Run this example with the `sqlite` feature.
    ///
    /// ```
    /// # #[cfg(feature = "sqlite")]
    /// # {
    /// use tideorm::prelude::*;
    /// # #[tideorm::model(table = "users")]
    /// # struct User { #[tideorm(primary_key)] id: i64, name: String }
    /// # #[tideorm::model(table = "posts")]
    /// # struct Post { #[tideorm(primary_key)] id: i64, user_id: i64, published: bool }
    /// # tokio::runtime::Runtime::new().unwrap().block_on(async {
    /// # TideConfig::init().database("sqlite::memory:").max_connections(1).models::<(User, Post)>().sync(true).connect().await?;
    /// # Database::execute("INSERT INTO users (id, name) VALUES (1, 'Ada'), (2, 'Grace')").await?;
    /// # Database::execute("INSERT INTO posts (id, user_id, published) VALUES (1, 1, true), (2, 1, false)").await?;
    /// let users = User::query()
    ///     .order_asc(User::ID)
    ///     .with_count::<Post>("posts", Post::USER_ID, User::ID, |posts| posts)
    ///     .with_count::<Post>("published", Post::USER_ID, User::ID, |posts| {
    ///         posts.where_eq(Post::PUBLISHED, true)
    ///     })
    ///     .get()
    ///     .await?;
    /// let (ada, counts) = &users[0];
    /// assert_eq!((ada.name.as_str(), counts["posts"], counts["published"]), ("Ada", 2, 1));
    /// assert_eq!(users[1].1["posts"], 0);
    /// # Ok::<(), tideorm::Error>(())
    /// # }).unwrap();
    /// # }
    /// ```
    pub fn with_count<R: Model>(
        self,
        name: &str,
        foreign_key: impl IntoColumnName,
        local_key: impl IntoColumnName,
        constrain: impl FnOnce(QueryBuilder<R>) -> QueryBuilder<R>,
    ) -> CountingQuery<M> {
        CountingQuery {
            query: self,
            counts: Vec::new(),
        }
        .with_count(name, foreign_key, local_key, constrain)
    }
}

impl<M: Model> CountingQuery<M> {
    /// Count another relation as well, as
    /// [`QueryBuilder::with_count`] counts one; each name once.
    pub fn with_count<R: Model>(
        mut self,
        name: &str,
        foreign_key: impl IntoColumnName,
        local_key: impl IntoColumnName,
        constrain: impl FnOnce(QueryBuilder<R>) -> QueryBuilder<R>,
    ) -> Self {
        if self.counts.iter().any(|(counted, _)| counted == name) {
            self.query.invalidate_query(format!(
                "with_count(): the name '{name}' is given to two counts; name each one differently"
            ));
            return self;
        }
        let related = constrain(self.query.related_query::<R>());
        if let Some(refusal) = related.raw_sql_refusal() {
            self.query
                .invalidate_query(format!("with_count(): {refusal}"));
        }
        if let Some(correlation) = self.query.counted_correlation(
            "with_count",
            foreign_key.column_name(),
            local_key.column_name(),
            &related,
        ) {
            self.counts
                .push((name.to_string(), Subquery::count(correlation, related)));
        }
        self
    }

    /// The matching models, each with its counts.
    pub async fn get(self) -> Result<Vec<(M, RelatedCounts)>> {
        let Self { query, counts } = self;
        query.view().ensure_query_is_executable()?;
        query.view().ensure_row_limit()?;
        query.view().ensure_projection_covers_model()?;
        if !query.clauses.unions.is_empty() || !query.clauses.group_by.is_empty() {
            return Err(Error::query(
                "with_count() reads model rows; a union() or group_by() query has none",
            ));
        }

        let db = query.current_db()?;
        let db_type = db.execution_backend();
        let mut select = query.view().select_statement(db_type)?;
        for (index, (_, subquery)) in counts.iter().enumerate() {
            let count: crate::orm::sql_builder::Expr = subquery.render(db_type)?.into();
            select.expr_as(count, Alias::new(count_alias(index)));
        }
        let (sql, params) = db_sql::built(db_type, &select)?;
        let rows = query
            .logged(
                &sql,
                db.fetch_rows_logged(&sql, params, EngineLog::Off),
                |rows| rows.len() as u64,
            )
            .await?;

        let mut models = Vec::with_capacity(rows.len());
        let mut tallies = Vec::with_capacity(rows.len());
        for row in rows {
            models.push(M::from_query_result(&row).map_err(crate::internal::translate_error)?);
            let mut counted = Vec::with_capacity(counts.len());
            for (index, (name, _)) in counts.iter().enumerate() {
                let count = row
                    .try_get::<i64>(&count_alias(index))
                    .map_err(crate::internal::translate_error)?;
                counted.push((name.clone(), u64::try_from(count).unwrap_or(0)));
            }
            tallies.push(RelatedCounts(counted));
        }
        let connection = db.__get_connection()?;
        let models = crate::internal::models_read_through(&connection, models);
        Ok(models.into_iter().zip(tallies).collect())
    }
}

/// The output name the count at `index` is read under, which no model
/// column takes.
fn count_alias(index: usize) -> String {
    format!("tideorm_related_count_{index}")
}
