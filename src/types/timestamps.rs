use serde::{Deserialize, Serialize};
use std::fmt;

use super::Timestamp;

/// Unix timestamp as whole seconds since the epoch.
///
/// A value type for converting between `i64` epoch seconds and
/// `Timestamp`. It has no database column mapping, so a model stores
/// the `i64` (see [`UnixTimestamp::as_seconds`]) and converts at the edges.
/// Serializes as the bare integer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct UnixTimestamp(i64);

impl UnixTimestamp {
    /// Create a new Unix timestamp from seconds since epoch
    pub fn new(seconds: i64) -> Self {
        Self(seconds)
    }

    /// Get the current time as a Unix timestamp
    pub fn now() -> Self {
        Self::from_timestamp(Timestamp::now())
    }

    /// The whole second `timestamp` is in, rounded toward negative infinity
    pub fn from_timestamp(timestamp: Timestamp) -> Self {
        Self(floor(timestamp, 1_000_000_000))
    }

    /// Convert to a `Timestamp`; `None` past the range of one
    pub fn to_timestamp(self) -> Option<Timestamp> {
        Timestamp::from_second(self.0).ok()
    }

    /// Get the raw seconds value
    pub fn as_seconds(&self) -> i64 {
        self.0
    }
}

/// Unix timestamp as milliseconds since the epoch.
///
/// The sub-second counterpart of [`UnixTimestamp`], with the same caveat: it
/// has no database column mapping of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct UnixTimestampMillis(i64);

impl UnixTimestampMillis {
    /// Create a new Unix timestamp from milliseconds since epoch
    pub fn new(millis: i64) -> Self {
        Self(millis)
    }

    /// Get the current time as a Unix timestamp in milliseconds
    pub fn now() -> Self {
        Self::from_timestamp(Timestamp::now())
    }

    /// The whole millisecond `timestamp` is in, rounded toward negative infinity
    pub fn from_timestamp(timestamp: Timestamp) -> Self {
        Self(floor(timestamp, 1_000_000))
    }

    /// Convert to a `Timestamp`; `None` past the range of one
    pub fn to_timestamp(self) -> Option<Timestamp> {
        Timestamp::from_millisecond(self.0).ok()
    }

    /// Get the raw milliseconds value
    pub fn as_millis(&self) -> i64 {
        self.0
    }

    /// Get as seconds (losing millisecond precision)
    ///
    /// Rounds toward negative infinity so that pre-epoch values stay consistent with
    /// [`Self::to_timestamp`]: `-1500` milliseconds is `-2` seconds, not `-1`.
    pub fn as_seconds(&self) -> i64 {
        self.0.div_euclid(1000)
    }

    /// Convert to UnixTimestamp (seconds)
    ///
    /// Uses the same floor semantics as [`Self::as_seconds`].
    pub fn to_unix_timestamp(self) -> UnixTimestamp {
        UnixTimestamp(self.as_seconds())
    }
}

/// The whole units of `nanos` nanoseconds since the epoch: jiff's own counts
/// round toward it, which before 1970 is the next unit.
fn floor(timestamp: Timestamp, nanos: i128) -> i64 {
    // A `Timestamp` spans 20,000 years, which fit in an `i64` of either unit.
    timestamp.as_nanosecond().div_euclid(nanos) as i64
}

/// `From` cannot report failure, so seconds that do not fit in milliseconds saturate at
/// `i64::MIN`/`i64::MAX` instead of overflowing. Such values are ~292 million years from
/// the epoch and are not representable as a `Timestamp` either.
impl From<UnixTimestamp> for UnixTimestampMillis {
    fn from(ts: UnixTimestamp) -> Self {
        Self(ts.0.saturating_mul(1000))
    }
}

/// What both timestamp types share: `now()` as the default, the raw count as
/// an `i64`, a `Timestamp` in, and the date as their display.
macro_rules! unix_time_impls {
    ($name:ident, $display:literal) => {
        impl Default for $name {
            fn default() -> Self {
                Self::now()
            }
        }

        impl From<$name> for i64 {
            fn from(ts: $name) -> Self {
                ts.0
            }
        }

        impl From<Timestamp> for $name {
            fn from(timestamp: Timestamp) -> Self {
                Self::from_timestamp(timestamp)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                match self.to_timestamp() {
                    Some(timestamp) => write!(f, "{}", timestamp.strftime($display)),
                    None => write!(f, "{}", self.0),
                }
            }
        }
    };
}

unix_time_impls!(UnixTimestamp, "%Y-%m-%d %H:%M:%S UTC");
unix_time_impls!(UnixTimestampMillis, "%Y-%m-%d %H:%M:%S%.3f UTC");
