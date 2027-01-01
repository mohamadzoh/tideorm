//! Field value types.
//!
//! Re-exported value types (`Timestamp`, `Decimal`, `Uuid`, ...), column type
//! aliases (`Json`, `Text`, the PostgreSQL array aliases), the one-way
//! [`Hashed`] password type, [`Sometimes`] for fields a request may leave out,
//! and the Unix timestamp helpers.
//!
//! Column encryption is not a type: mark the field `#[tideorm(encrypted)]`
//! (feature `encrypted-fields`) and keep the plain Rust type. See the `encrypted`
//! module for the payload format.

mod aliases;
#[cfg(feature = "encrypted-fields")]
pub(crate) mod encrypted;
mod hashed;
mod sometimes;
mod timestamps;

pub use aliases::{
    BigIntArray, BoolArray, Date, DateTime, Decimal, FloatArray, IntArray, Json, JsonArray, Jsonb,
    Text, TextArray, Time, Timestamp, Uuid,
};
pub use hashed::Hashed;
pub use sometimes::Sometimes;
pub use timestamps::{UnixTimestamp, UnixTimestampMillis};

#[cfg(test)]
#[path = "../../tests/unit/types_tests.rs"]
mod tests;
