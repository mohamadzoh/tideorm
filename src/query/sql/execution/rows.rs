//! Reads that hand back one row at a time, exactly one row, or a page that
//! counts nothing: [`QueryBuilder::stream`], [`QueryBuilder::sole`] and
//! [`QueryBuilder::simple_paginate`].

use super::*;

use std::collections::VecDeque;
use std::pin::Pin;
use std::task::{Context, Poll};

use futures_util::Stream;

/// The read of a stream's next batch, which hands the batches back with it.
type NextBatch<M> = Pin<Box<dyn Future<Output = (Chunks<M>, Result<Option<Vec<M>>>)> + Send>>;

/// A query's models one at a time, read in batches of the size
/// [`QueryBuilder::stream`] was given, so at most one batch is held in
/// memory and no connection is held between batches.
///
/// Read it with [`next()`](Self::next), or as a
/// [`Stream`](futures_util::Stream) of `Result<M>`. A read that fails ends
/// the stream after the error.
#[must_use = "a row stream reads nothing until `next()` is awaited or it is polled"]
pub struct RowStream<M: Model> {
    /// The batches still to read; `None` once they have run out or failed.
    batches: Option<Chunks<M>>,
    /// The rows of the last batch not handed out yet.
    rows: VecDeque<M>,
    /// The batch being read.
    reading: Option<NextBatch<M>>,
}

// Nothing in a `RowStream` is pinned in place: the batch being read is boxed.
impl<M: Model> Unpin for RowStream<M> {}

impl<M: Model + 'static> RowStream<M> {
    /// The next model, or `None` once the query has no more rows.
    pub async fn next(&mut self) -> Result<Option<M>> {
        std::future::poll_fn(|cx| Pin::new(&mut *self).poll_next(cx))
            .await
            .transpose()
    }
}

impl<M: Model + 'static> Stream for RowStream<M> {
    type Item = Result<M>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<M>>> {
        let this = &mut *self;
        loop {
            if let Some(row) = this.rows.pop_front() {
                return Poll::Ready(Some(Ok(row)));
            }
            if let Some(reading) = &mut this.reading {
                let (batches, read) = std::task::ready!(reading.as_mut().poll(cx));
                this.reading = None;
                match read {
                    Ok(Some(batch)) => {
                        this.rows.extend(batch);
                        this.batches = Some(batches);
                    }
                    Ok(None) => return Poll::Ready(None),
                    Err(error) => return Poll::Ready(Some(Err(error))),
                }
                continue;
            }
            let Some(mut batches) = this.batches.take() else {
                return Poll::Ready(None);
            };
            this.reading = Some(Box::pin(async move {
                let read = batches.next().await;
                (batches, read)
            }));
        }
    }
}

/// One page of a query's models with whether another follows, as
/// [`QueryBuilder::simple_paginate`] reads it: no count is taken. Serializes
/// as `{"items": [..], "page": .., "per_page": .., "has_more": ..}`.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct SimplePage<M> {
    /// The models on this page.
    pub items: Vec<M>,
    /// This page's 1-based number.
    pub page: u64,
    /// The most models a page holds.
    pub per_page: u64,
    /// Whether at least one row follows this page.
    pub has_more: bool,
}

impl<M> SimplePage<M> {
    /// Whether a page follows this one: [`has_more`](Self::has_more), named
    /// as [`Paginated::has_next_page`](crate::query::Paginated::has_next_page) names it.
    pub fn has_next_page(&self) -> bool {
        self.has_more
    }

    /// Whether a page precedes this one.
    pub fn has_previous_page(&self) -> bool {
        self.page > 1
    }

    /// This page with each item turned into another value, models into
    /// response types, say.
    pub fn map<U>(self, f: impl FnMut(M) -> U) -> SimplePage<U> {
        SimplePage {
            items: self.items.into_iter().map(f).collect(),
            page: self.page,
            per_page: self.per_page,
            has_more: self.has_more,
        }
    }
}

impl<M: Model> QueryBuilder<M> {
    /// The matching models one at a time, read `chunk_size` rows to a
    /// statement: what [`chunks()`](Self::chunks) reads, a row at a time.
    ///
    /// The rows are paged by the primary key, as `chunks()` pages them and
    /// with its rules, so rows written or deleted while the stream is read
    /// are neither repeated nor skipped. A query `chunks()` refuses is
    /// refused here, before any row is read.
    ///
    /// The stream reads the database of the scope it is made in, wherever it
    /// is polled, such as in a response body after the handler returns. Made
    /// inside a transaction, it joins that transaction while it is open and
    /// reads the pool once it has ended.
    ///
    /// Run this example with the `sqlite` feature.
    ///
    /// ```
    /// # #[cfg(feature = "sqlite")]
    /// # {
    /// use tideorm::prelude::*;
    /// # #[tideorm::model(table = "users")]
    /// # struct User { #[tideorm(primary_key)] id: i64, name: String }
    /// # tokio::runtime::Runtime::new().unwrap().block_on(async {
    /// # TideConfig::init().database("sqlite::memory:").max_connections(1).models::<(User,)>().sync(true).connect().await?;
    /// # Database::execute("INSERT INTO users (id, name) VALUES (1, 'Ada'), (2, 'Grace'), (3, 'Edsger')").await?;
    /// let mut users = User::query().stream(2)?;
    /// let mut names = Vec::new();
    /// while let Some(user) = users.next().await? {
    ///     names.push(user.name);
    /// }
    /// assert_eq!(names, ["Ada", "Grace", "Edsger"]);
    /// # Ok::<(), tideorm::Error>(())
    /// # }).unwrap();
    /// # }
    /// ```
    pub fn stream(mut self, chunk_size: u64) -> Result<RowStream<M>>
    where
        M: 'static,
    {
        if self.database.is_none() {
            self.database = Some(crate::database::__current_db()?.pool_handle()?);
        }
        Ok(RowStream {
            batches: Some(self.chunks(chunk_size)?),
            rows: VecDeque::new(),
            reading: None,
        })
    }

    /// The one row the query matches: a not-found error when it matches
    /// none, and a query error when it matches more than one, so a lookup
    /// that should be unique says when it is not.
    ///
    /// Reads at most two rows, within the query's own `limit()`.
    ///
    /// Run this example with the `sqlite` feature.
    ///
    /// ```
    /// # #[cfg(feature = "sqlite")]
    /// # {
    /// use tideorm::prelude::*;
    /// # #[tideorm::model(table = "users")]
    /// # struct User { #[tideorm(primary_key)] id: i64, name: String }
    /// # tokio::runtime::Runtime::new().unwrap().block_on(async {
    /// # TideConfig::init().database("sqlite::memory:").max_connections(1).models::<(User,)>().sync(true).connect().await?;
    /// # Database::execute("INSERT INTO users (id, name) VALUES (1, 'Ada'), (2, 'Ada')").await?;
    /// let ada = User::query().where_eq(User::ID, 1).sole().await?;
    /// assert_eq!(ada.name, "Ada");
    /// assert!(User::query().where_eq(User::NAME, "Ada").sole().await.is_err());
    /// # Ok::<(), tideorm::Error>(())
    /// # }).unwrap();
    /// # }
    /// ```
    pub async fn sole(mut self) -> Result<M> {
        let limit = self
            .clauses
            .limit_value
            .map_or(2, |limit| Ord::min(limit, 2));
        // It returns one row: the second only tells that the query names
        // more, so `max_rows = 1` holds it as one row.
        self = self.limit(1);
        self.view().ensure_query_is_executable()?;
        self.view().ensure_row_limit()?;
        if self.clauses.rule_scope == crate::rules::RuleScope::Developer {
            self.clauses.rule_scope = crate::rules::RuleScope::RowsChecked;
        }
        let mut rows = self.limit(limit).get().await?.into_iter();
        match (rows.next(), rows.next()) {
            (Some(model), None) => Ok(model),
            (None, _) => Err(Error::not_found(format!(
                "No {} found matching query",
                M::table_name()
            ))),
            (Some(_), Some(_)) => Err(Error::query(format!(
                "sole() expects exactly one {} row, and the query matches more than one; add a filter that names one row",
                M::table_name()
            ))),
        }
    }

    /// The models of page `page` (1-based) with `per_page` to a page, and
    /// whether another page follows: one statement, which reads one row past
    /// the page instead of counting every row as
    /// [`paginate()`](Self::paginate) does. Use it where a page needs only a
    /// "next" link.
    ///
    /// Give the query a unique order, as for [`page()`](Self::page). A zero
    /// page or page size is refused like `page()` refuses it, and the project
    /// rules' `max_rows` holds `per_page`.
    ///
    /// Run this example with the `sqlite` feature.
    ///
    /// ```
    /// # #[cfg(feature = "sqlite")]
    /// # {
    /// use tideorm::prelude::*;
    /// # #[tideorm::model(table = "users")]
    /// # struct User { #[tideorm(primary_key)] id: i64, name: String }
    /// # tokio::runtime::Runtime::new().unwrap().block_on(async {
    /// # TideConfig::init().database("sqlite::memory:").max_connections(1).models::<(User,)>().sync(true).connect().await?;
    /// # Database::execute("INSERT INTO users (id, name) VALUES (1, 'Ada'), (2, 'Grace'), (3, 'Edsger')").await?;
    /// let first = User::query().order_asc(User::ID).simple_paginate(1, 2).await?;
    /// assert_eq!(first.items.len(), 2);
    /// assert!(first.has_more);
    /// let last = User::query().order_asc(User::ID).simple_paginate(2, 2).await?;
    /// assert_eq!(last.items[0].name, "Edsger");
    /// assert!(!last.has_more);
    /// # Ok::<(), tideorm::Error>(())
    /// # }).unwrap();
    /// # }
    /// ```
    pub async fn simple_paginate(self, page: u64, per_page: u64) -> Result<SimplePage<M>> {
        let mut rows = self.page(page, per_page);
        // `page()` checks the numbers; its verdict comes before any statement.
        rows.view().ensure_query_is_executable()?;
        rows.view().ensure_row_limit()?;
        // The row past the page only tells whether another follows.
        if rows.clauses.rule_scope == crate::rules::RuleScope::Developer {
            rows.clauses.rule_scope = crate::rules::RuleScope::RowsChecked;
        }
        let past_the_page = Ord::min(per_page.saturating_add(1), i64::MAX as u64);
        let mut items = rows.limit(past_the_page).get().await?;
        let has_more = items.len() as u64 > per_page;
        items.truncate(usize::try_from(per_page).unwrap_or(usize::MAX));
        Ok(SimplePage {
            items,
            page,
            per_page,
            has_more,
        })
    }
}
