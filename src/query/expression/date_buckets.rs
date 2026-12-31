//! Dates and timestamps cut to the day, month or year they fall in.

use super::{Expression, ExpressionNode};
use crate::columns::Column;
use crate::orm::sql_builder::{BucketZone, DateUnit};

impl Expression {
    /// The first day of the `unit` this date or timestamp falls in, by UTC:
    /// [`bucket_in`](Self::bucket_in) with no offset.
    ///
    /// ```
    /// use tideorm::prelude::*;
    /// # #[tideorm::model(table = "orders")]
    /// # struct Order { #[tideorm(primary_key)] id: i64, placed_at: chrono::DateTime<chrono::Utc> }
    /// let january = chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
    /// Order::query()
    ///     .where_col(Order::PLACED_AT.bucket(DateUnit::Month).eq(Expression::value(january)))
    ///     .validate()
    ///     .unwrap();
    /// ```
    pub fn bucket(self, unit: DateUnit) -> Self {
        self.bucketed(unit, Some(BucketZone::UTC), "UTC")
    }

    /// The first day of the `unit` this date or timestamp falls in, on the
    /// calendar of `zone`: a `DATE`, read as a `NaiveDate` on every backend,
    /// and NULL for a NULL. It is what
    /// [`group_by()`](crate::query::QueryBuilder::group_by) groups the rows of
    /// a day, a month or a year by.
    ///
    /// `zone` is `UTC`, an offset such as `+03:00` or `-05:30`, at most 14
    /// hours, or, on PostgreSQL, MySQL and MariaDB, an `Area/Location` name,
    /// which follows that place's daylight saving time. SQLite has no zone
    /// names and refuses one; MySQL and MariaDB know them only once the
    /// server's time zone tables are loaded, and the query fails until they
    /// are. They convert no moment past the range of their `TIMESTAMP` (2038 on
    /// older servers) to a named zone and leave it in UTC. Abbreviations such
    /// as `EST` are refused.
    ///
    /// A timestamp without a zone counts as UTC, and a date column, which has
    /// no time to shift, falls in the same bucket in every zone. A column of
    /// another type is refused; one no model declares is taken for a
    /// timestamp with a zone.
    ///
    /// ```
    /// use tideorm::prelude::*;
    /// # #[tideorm::model(table = "orders")]
    /// # struct Order { #[tideorm(primary_key)] id: i64, placed_at: chrono::DateTime<chrono::Utc> }
    /// let days = Order::query().group_by(Order::PLACED_AT.bucket_in(DateUnit::Day, "+03:00"));
    /// days.validate().unwrap();
    /// ```
    pub fn bucket_in(self, unit: DateUnit, zone: &str) -> Self {
        self.bucketed(unit, BucketZone::parse(zone), zone)
    }

    fn bucketed(self, unit: DateUnit, zone: Option<BucketZone>, written: &str) -> Self {
        Self(match zone {
            Some(zone) => ExpressionNode::Bucket {
                of: Box::new(self),
                unit,
                zone,
            },
            None => ExpressionNode::Invalid(format!(
                "bucket_in() cannot read the time zone {written:?}: give UTC, an offset of at \
                 most 14 hours such as '+03:00', or an Area/Location name"
            )),
        })
    }
}

impl<T> Column<T> {
    /// The first day of the `unit` this column's date or timestamp falls in,
    /// by UTC: see [`Expression::bucket`].
    pub fn bucket(self, unit: DateUnit) -> Expression {
        Expression::column(self).bucket(unit)
    }

    /// The first day of the `unit` this column's date or timestamp falls in,
    /// on the calendar of `zone`: see [`Expression::bucket_in`].
    pub fn bucket_in(self, unit: DateUnit, zone: &str) -> Expression {
        Expression::column(self).bucket_in(unit, zone)
    }
}
