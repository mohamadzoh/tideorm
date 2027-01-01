//! Filters on a date or timestamp column by calendar day, year or the
//! current moment, written as half-open ranges (`column >= start AND
//! column < end`) so they read the same on every backend and can use an
//! index on the column.

use jiff::Timestamp;
use jiff::civil::{Date, DateTime, Time};
use jiff::tz::Offset;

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
    /// # struct Post { #[tideorm(primary_key)] id: i64, published_at: tideorm::Timestamp }
    /// let day = jiff::civil::date(2026, 12, 7);
    /// Post::query().where_date(Post::PUBLISHED_AT, day).validate().unwrap();
    /// ```
    pub fn where_date(self, column: impl IntoColumnName, date: Date) -> Self {
        self.where_days("where_date()", &column, date, date)
    }

    /// Match rows whose `column` falls in `year`, by UTC for a timestamp
    /// column: `column >= January 1 AND column < January 1 of the next year`,
    /// typed as [`where_date`](Self::where_date) types them.
    ///
    /// ```
    /// use tideorm::prelude::*;
    /// # #[tideorm::model(table = "posts")]
    /// # struct Post { #[tideorm(primary_key)] id: i64, published_at: tideorm::Timestamp }
    /// Post::query().where_year(Post::PUBLISHED_AT, 2026).validate().unwrap();
    /// ```
    pub fn where_year(mut self, column: impl IntoColumnName, year: i32) -> Self {
        let january = i16::try_from(year)
            .ok()
            .and_then(|year| Date::new(year, 1, 1).ok());
        match january {
            Some(first) => self.where_days("where_year()", &column, first, first.last_of_year()),
            None => {
                self.invalidate_query(format!("where_year() cannot match {year}: {OUT_OF_RANGE}"));
                self
            }
        }
    }

    /// Match rows whose `column` falls on the current UTC day, as
    /// [`where_date`](Self::where_date) matches a day.
    ///
    /// ```
    /// use tideorm::prelude::*;
    /// # #[tideorm::model(table = "posts")]
    /// # struct Post { #[tideorm(primary_key)] id: i64, published_at: tideorm::Timestamp }
    /// Post::query().where_today(Post::PUBLISHED_AT).validate().unwrap();
    /// ```
    pub fn where_today(self, column: impl IntoColumnName) -> Self {
        self.where_date(column, Offset::UTC.to_datetime(Timestamp::now()).date())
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
    /// # struct Post { #[tideorm(primary_key)] id: i64, published_at: tideorm::Timestamp }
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
    /// # struct Post { #[tideorm(primary_key)] id: i64, published_at: tideorm::Timestamp }
    /// Post::query().where_future(Post::PUBLISHED_AT).validate().unwrap();
    /// ```
    pub fn where_future(self, column: impl IntoColumnName) -> Self {
        self.where_now("where_future()", &column, Operator::Gt)
    }

    /// The days `first` to `last`: `column >= first AND column < the day after
    /// last`, each day's midnight typed as the column holds it.
    fn where_days(
        self,
        method: &str,
        column: &impl IntoColumnName,
        first: Date,
        last: Date,
    ) -> Self {
        // No date follows the year 9999: a range up to its end stops at its
        // last moment instead.
        let (operator, end) = match last.tomorrow() {
            Ok(next) => (Operator::Lt, Moment::Day(next)),
            Err(_) => (Operator::Lte, Moment::LastOf(last)),
        };
        self.where_compared(method, column, Operator::Gte, Moment::Day(first))
            .where_compared(method, column, operator, end)
    }

    /// `column <operator> now`, now typed as the column holds it.
    fn where_now(self, method: &str, column: &impl IntoColumnName, operator: Operator) -> Self {
        let now = Moment::Now(Offset::UTC.to_datetime(Timestamp::now()));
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
            None | Some(ColumnType::TimestampWithTimeZone) => Offset::UTC
                .to_timestamp(moment.at())
                .map_err(|_| {
                    format!(
                        "cannot compare {column} with {}: {OUT_OF_RANGE}",
                        moment.at()
                    )
                })?
                .into(),
            Some(other) => {
                return Err(format!(
                    "filters a date or timestamp column, and {column} is {other:?}"
                ));
            }
        })
    }
}

/// Why a day or year has no range: a `Timestamp` ends a day before the dates do.
const OUT_OF_RANGE: &str = "it is outside the dates jiff represents, which for a column with a time \
                            zone end at 9999-12-30 22:00 UTC";

/// A bound of a date filter: a day's midnight, the current moment, or the
/// last moment of a day.
#[derive(Clone, Copy)]
enum Moment {
    Day(Date),
    Now(DateTime),
    LastOf(Date),
}

impl Moment {
    fn at(self) -> DateTime {
        match self {
            Self::Day(day) => day.to_datetime(Time::midnight()),
            Self::Now(now) => now,
            Self::LastOf(day) => day.at(23, 59, 59, 999_999_000),
        }
    }

    fn day(self) -> Date {
        match self {
            Self::Day(day) | Self::LastOf(day) => day,
            Self::Now(now) => now.date(),
        }
    }
}
