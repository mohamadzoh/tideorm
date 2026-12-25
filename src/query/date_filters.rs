//! Filters on a date or timestamp column by calendar day, year or the
//! current moment, written as half-open ranges (`column >= start AND
//! column < end`) so they read the same on every backend and can use an
//! index on the column.

use chrono::{Datelike, NaiveDate, NaiveDateTime, Utc};

use super::{ConditionValue, Operator, QueryBuilder};
use crate::DbValue;
use crate::columns::{ConditionOwner, IntoColumnName};
use crate::model::Model;
use crate::orm::ColumnType;

impl<M: Model> QueryBuilder<M> {
    /// Match rows whose `column` falls on `date`, a UTC day for a timestamp
    /// column: `column >= date AND column < the next day`.
    ///
    /// Like every filter here it compares `column` with values of the type
    /// its model declares for it (a `DATE`, a timestamp without a zone, or
    /// one with a zone, read in UTC), so the query can use an index on the
    /// column. A column no model declares is compared with UTC timestamps.
    /// A column the model declares as another type is refused, and so is a
    /// joined table's column named before the `join()` that brings it in.
    /// These filters are the query builder's own: an `or_where_*` group has
    /// none of them.
    ///
    /// SQLite compares timestamps as text, in the form TideORM writes them,
    /// so a row another program wrote in another form (a `CURRENT_TIMESTAMP`
    /// default's `2026-12-07 10:00:00`) can fall outside the range there.
    ///
    /// ```
    /// use tideorm::prelude::*;
    /// # #[tideorm::model(table = "posts")]
    /// # struct Post { #[tideorm(primary_key)] id: i64, published_at: chrono::DateTime<chrono::Utc> }
    /// let day = chrono::NaiveDate::from_ymd_opt(2026, 12, 7).unwrap();
    /// Post::query().where_date(Post::PUBLISHED_AT, day).validate().unwrap();
    /// ```
    pub fn where_date(self, column: impl IntoColumnName, date: NaiveDate) -> Self {
        match date.succ_opt() {
            Some(next) => self.where_moments("where_date()", &column, date, next),
            None => self.refuse_dates("where_date()", &date.to_string()),
        }
    }

    /// Match rows whose `column` falls in `year`, by UTC for a timestamp
    /// column: `column >= January 1 AND column < January 1 of the next year`,
    /// typed as [`where_date`](Self::where_date) types them.
    ///
    /// ```
    /// use tideorm::prelude::*;
    /// # #[tideorm::model(table = "posts")]
    /// # struct Post { #[tideorm(primary_key)] id: i64, published_at: chrono::DateTime<chrono::Utc> }
    /// Post::query().where_year(Post::PUBLISHED_AT, 2026).validate().unwrap();
    /// ```
    pub fn where_year(self, column: impl IntoColumnName, year: i32) -> Self {
        let first = |year| NaiveDate::from_ymd_opt(year, 1, 1);
        match (first(year), year.checked_add(1).and_then(first)) {
            (Some(start), Some(end)) => self.where_moments("where_year()", &column, start, end),
            _ => self.refuse_dates("where_year()", &year.to_string()),
        }
    }

    /// Match rows whose `column` falls on the current UTC day, as
    /// [`where_date`](Self::where_date) matches a day.
    ///
    /// ```
    /// use tideorm::prelude::*;
    /// # #[tideorm::model(table = "posts")]
    /// # struct Post { #[tideorm(primary_key)] id: i64, published_at: chrono::DateTime<chrono::Utc> }
    /// Post::query().where_today(Post::PUBLISHED_AT).validate().unwrap();
    /// ```
    pub fn where_today(self, column: impl IntoColumnName) -> Self {
        self.where_date(column, Utc::now().date_naive())
    }

    /// Match rows whose `column` is before now: a timestamp before the
    /// current moment, a `DATE` before the current UTC day. A NULL column
    /// never matches.
    ///
    /// The moment is bound as the filter is added, so a query cached with
    /// [`cache()`](Self::cache) has a key of its own on each call and is never
    /// served from the cache: to cache it, compare with a moment that changes
    /// less often, such as `where_lt(column, the start of this minute)`.
    ///
    /// ```
    /// use tideorm::prelude::*;
    /// # #[tideorm::model(table = "posts")]
    /// # struct Post { #[tideorm(primary_key)] id: i64, published_at: chrono::DateTime<chrono::Utc> }
    /// Post::query().where_past(Post::PUBLISHED_AT).validate().unwrap();
    /// ```
    pub fn where_past(self, column: impl IntoColumnName) -> Self {
        self.where_now("where_past()", &column, Operator::Lt)
    }

    /// Match rows whose `column` is after now: a timestamp after the
    /// current moment, a `DATE` after the current UTC day. A NULL column
    /// never matches.
    ///
    /// As with [`where_past`](Self::where_past), a cached query never hits.
    ///
    /// ```
    /// use tideorm::prelude::*;
    /// # #[tideorm::model(table = "posts")]
    /// # struct Post { #[tideorm(primary_key)] id: i64, published_at: chrono::DateTime<chrono::Utc> }
    /// Post::query().where_future(Post::PUBLISHED_AT).validate().unwrap();
    /// ```
    pub fn where_future(self, column: impl IntoColumnName) -> Self {
        self.where_now("where_future()", &column, Operator::Gt)
    }

    /// `column >= start AND column < end`, each day's midnight typed as the
    /// column holds it.
    fn where_moments(
        self,
        method: &str,
        column: &impl IntoColumnName,
        start: NaiveDate,
        end: NaiveDate,
    ) -> Self {
        // chrono writes a year past 9999 as `+10000`, which SQLite's date text
        // sorts before every date and MySQL cannot hold: such a range ends at
        // the last moment of 9999 instead.
        let (operator, end) = match end.year() > 9999 {
            true => (Operator::Lte, Moment::LastOf(end.pred_opt().unwrap_or(end))),
            false => (Operator::Lt, Moment::Day(end)),
        };
        self.where_compared(method, column, Operator::Gte, Moment::Day(start))
            .where_compared(method, column, operator, end)
    }

    /// `column <operator> now`, now typed as the column holds it.
    fn where_now(self, method: &str, column: &impl IntoColumnName, operator: Operator) -> Self {
        let now = Moment::Now(Utc::now().naive_utc());
        self.where_compared(method, column, operator, now)
    }

    fn where_compared(
        mut self,
        method: &str,
        column: &impl IntoColumnName,
        operator: Operator,
        moment: Moment,
    ) -> Self {
        let reference = Self::condition(column, Operator::Eq, ConditionValue::None).column;
        match self.moment_value(&reference, moment) {
            Ok(value) => self.clauses.conditions.push(Self::condition(
                column,
                operator,
                ConditionValue::single(value),
            )),
            Err(reason) => self.invalidate_query(format!("{method} {reason}")),
        }
        self
    }

    /// `moment` as a value of the type the model declares for `column`.
    fn moment_value(&self, column: &str, moment: Moment) -> Result<DbValue, String> {
        let column_type = self.view().column_type(column);
        if column_type.is_none()
            && let Some((qualifier, _)) = column.rsplit_once('.')
            && qualifier != M::table_name()
            && self.view().join_named(qualifier).is_none()
        {
            return Err(format!(
                "cannot tell the type of {column}: call it after the join() that brings in \
                 {qualifier}, so its value is compared as that column's type"
            ));
        }
        Ok(match column_type {
            Some(ColumnType::Date) => moment.day().into(),
            Some(ColumnType::DateTime | ColumnType::Timestamp) => moment.at().into(),
            None | Some(ColumnType::TimestampWithTimeZone) => moment.at().and_utc().into(),
            Some(other) => {
                return Err(format!(
                    "filters a date or timestamp column, and {column} is {other:?}"
                ));
            }
        })
    }

    fn refuse_dates(mut self, method: &str, value: &str) -> Self {
        self.invalidate_query(format!(
            "{method} cannot match {value}: the range past it is outside the dates chrono represents"
        ));
        self
    }
}

/// A bound of a date filter: a day's midnight, the current moment, or the
/// last moment of a day.
#[derive(Clone, Copy)]
enum Moment {
    Day(NaiveDate),
    Now(NaiveDateTime),
    LastOf(NaiveDate),
}

impl Moment {
    fn at(self) -> NaiveDateTime {
        match self {
            Self::Day(day) => day.and_time(chrono::NaiveTime::MIN),
            Self::Now(now) => now,
            Self::LastOf(day) => day
                .and_hms_micro_opt(23, 59, 59, 999_999)
                .unwrap_or_else(|| day.and_time(chrono::NaiveTime::MIN)),
        }
    }

    fn day(self) -> NaiveDate {
        match self {
            Self::Day(day) | Self::LastOf(day) => day,
            Self::Now(now) => now.date(),
        }
    }
}
