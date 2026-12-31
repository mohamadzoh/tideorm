//! The SQL of bulk arithmetic (`increment`, `decrement`, `multiply`,
//! `divide`), whose result must stay readable by the model.

use super::*;

/// An SQLite expression that fails with "integer overflow" when evaluated. A
/// `CASE` that reaches it aborts the whole UPDATE, rows already changed
/// included, which is how bulk arithmetic refuses a result the model cannot read.
const SQLITE_ABORT: &str = "abs(-9223372036854775808)";

/// `factor` as the decimal it is written as (`0.1`, not the binary fraction
/// nearest to it), when a `Decimal` holds it.
fn exact_decimal(factor: f64) -> Option<rust_decimal::Decimal> {
    use std::str::FromStr;

    rust_decimal::Decimal::from_str(&factor.to_string())
        .ok()
        .map(|exact| exact.normalize())
}

/// `col` scaled by `factor` in SQLite's integer arithmetic: multiplied by the
/// factor's numerator and divided by its denominator (the other way round to
/// divide), with the quotient rounded half away from zero, as `ROUND` does.
///
/// The column is divided first, `(col / d) * n` plus its remainder's share
/// `(col % d) * n / d` rounded, so no intermediate product outgrows the
/// result: SQLite turns an integer overflow into a REAL, which would lose
/// the low digits of a large value. `None` when the remainder's share could
/// overflow on its own.
fn sqlite_integer_scale(
    col: &str,
    factor: rust_decimal::Decimal,
    divide: bool,
) -> Option<BoundSql> {
    let numerator = i64::try_from(factor.mantissa()).ok()?;
    let denominator = 10_i64.checked_pow(factor.scale())?;
    let common = i64::try_from(gcd(numerator.unsigned_abs(), denominator.unsigned_abs())).ok()?;
    let (numerator, denominator) = (numerator / common, denominator / common);
    let (times, over) = if divide {
        (denominator, numerator)
    } else {
        (numerator, denominator)
    };
    // The divisor stays positive, so its half rounds away from zero.
    let (times, over) = if over < 0 {
        (times.checked_neg()?, over.checked_neg()?)
    } else {
        (times, over)
    };

    // The remainder is smaller than the divisor, so its share stays within
    // `(over - 1) * |times| + over / 2`.
    (over - 1)
        .checked_mul(times.checked_abs()?)?
        .checked_add(over / 2)?;

    let integer = |value: i64| Value::BigInt(Some(value));
    let scaled = |mut operand: BoundSql| {
        if times != 1 {
            operand.push(" * ").push(integer(times));
        }
        operand
    };
    if over == 1 {
        return Some(scaled(BoundSql::sql(col)));
    }
    // `(col / over)` or `(col % over)`, scaled.
    let part = |operator: &str| {
        let mut part = BoundSql::sql(format!("({col} {operator} "));
        part.push(integer(over)).push(")");
        scaled(part)
    };
    // The remainder's share takes the sign of `col * times`, and its half
    // rounds away from zero.
    let half = over / 2;
    let (below_zero, otherwise) = if times < 0 {
        (half, -half)
    } else {
        (-half, half)
    };
    let mut sum = part("/");
    sum.push(" + (")
        .push(part("%"))
        .push(format!(" + CASE WHEN {col} < 0 THEN "))
        .push(integer(below_zero))
        .push(" ELSE ")
        .push(integer(otherwise))
        .push(" END) / ")
        .push(integer(over));
    Some(sum)
}

/// `col <operator> operand`, the operand bound.
fn applied(col: &str, operator: &str, operand: Value) -> BoundSql {
    let mut applied = BoundSql::sql(format!("{col} {operator} "));
    applied.push(operand);
    applied
}

/// A whole `increment`/`decrement` amount, bound as a 64-bit integer.
fn whole_step(by: i128) -> Result<Value> {
    i64::try_from(by)
        .map(|by| Value::BigInt(Some(by)))
        .map_err(|_| Error::query("increment and decrement take at most a 64-bit amount"))
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// Round a finite, in-range SQLite REAL to binary32, using ties-to-even.
/// Eight binary-search steps find its spacing (never below 2^-149), so no
/// SQLite math extension or per-connection function registration is required.
fn sqlite_f32_round(expression: BoundSql) -> BoundSql {
    let factors = (0..8)
        .map(|step| format!("WHEN {step} THEN {:e}", 2_f64.powi(128 >> step)))
        .collect::<Vec<_>>()
        .join(" ");
    let factor = format!("(CASE step {factors} END)");
    let minimum = 2_f64.powi(-149);
    let mut rounded = BoundSql::sql("(WITH RECURSIVE input(value) AS (SELECT ");
    rounded.push(expression).push(format!(
        "), \
         spacing(step, quantum) AS (VALUES(0, {minimum:e}) UNION ALL \
         SELECT step + 1, CASE WHEN abs(value) >= quantum * {factor} * 8388608.0 \
         THEN quantum * {factor} ELSE quantum END FROM spacing, input WHERE step < 8), \
         scaled(value, quantum, units) AS \
         (SELECT value, quantum, abs(value) / quantum FROM input, spacing WHERE step = 8), \
         parts(value, quantum, units, whole) AS \
         (SELECT value, quantum, units, CAST(units AS INTEGER) FROM scaled) \
         SELECT CASE WHEN value IS NULL THEN NULL ELSE \
         (CASE WHEN value < 0 THEN -1.0 ELSE 1.0 END) * quantum * \
         (whole + CASE WHEN units - whole > 0.5 OR \
         (units - whole = 0.5 AND whole % 2 = 1) THEN 1 ELSE 0 END) END FROM parts)"
    ));
    rounded
}

impl<M: Model> BatchUpdateBuilder<M> {
    /// The amount `increment`/`decrement` add or subtract, as a column of
    /// type `kind` takes it: a whole number as an integer, and a fraction,
    /// which an integer column refuses, as an exact decimal on a decimal
    /// column (an `f64` on SQLite, which has no decimal arithmetic) or as an
    /// `f64` on a float one.
    pub(super) fn step(
        kind: Option<&ColumnType>,
        db_type: DatabaseType,
        by: &Value,
    ) -> Result<Value> {
        use rust_decimal::prelude::ToPrimitive;

        if let Some(by) = crate::internal::integer_value(by) {
            return whole_step(by);
        }
        let (exact, float) = match *by {
            Value::Float(Some(by)) => (exact_decimal(by.into()), f64::from(by)),
            Value::Double(Some(by)) => (exact_decimal(by), by),
            Value::Decimal(Some(by)) => (Some(by), by.to_f64().unwrap_or(f64::NAN)),
            _ => {
                return Err(Error::query(
                    "increment and decrement take an integer, a float or a Decimal",
                ));
            }
        };
        if !float.is_finite() {
            return Err(Error::query("increment and decrement take a finite amount"));
        }
        if let Some(whole) = exact
            .filter(|exact| exact.fract().is_zero())
            .and_then(|exact| exact.to_i64())
        {
            return Ok(Value::BigInt(Some(whole)));
        }
        if kind.is_some_and(crate::internal::is_integer) {
            return Err(Error::query(
                "an integer column is incremented and decremented by a whole amount within 64 bits",
            ));
        }
        let decimal = matches!(kind, Some(ColumnType::Decimal(_) | ColumnType::Money(_)));
        Ok(match exact {
            Some(exact) if decimal && db_type != DatabaseType::SQLite => {
                Value::Decimal(Some(exact))
            }
            _ => Value::Double(Some(float)),
        })
    }

    /// The field's integer range within a signed 64-bit one: SQLite has one
    /// integer storage width, and PostgreSQL's columns are wider than some
    /// fields. `kind` is the column's type.
    pub(super) fn integer_bounds(column: &str, kind: Option<&ColumnType>) -> (i64, i64) {
        if let Some(bounds) = M::__sqlite_integer_bounds(column) {
            return bounds;
        }
        match kind {
            Some(ColumnType::TinyInteger) => (i8::MIN.into(), i8::MAX.into()),
            Some(ColumnType::SmallInteger) => (i16::MIN.into(), i16::MAX.into()),
            Some(ColumnType::Integer) => (i32::MIN.into(), i32::MAX.into()),
            Some(ColumnType::TinyUnsigned) => (0, u8::MAX.into()),
            Some(ColumnType::SmallUnsigned) => (0, u16::MAX.into()),
            Some(ColumnType::Unsigned) => (0, u32::MAX.into()),
            Some(ColumnType::BigUnsigned) => (0, i64::MAX),
            _ => (i64::MIN, i64::MAX),
        }
    }

    /// One SQLite integer expression, used three times, each binding values
    /// of its own, kept only when its result is an integer within the
    /// column's range. SQLite promotes overflowing integer arithmetic to
    /// REAL, and casting that REAL clamps it silently, so anything else fails
    /// the statement: abs(i64::MIN) raises SQLite's integer-overflow error and
    /// rolls back every row of this UPDATE.
    fn sqlite_integer_checked(
        column: &str,
        kind: Option<&ColumnType>,
        expression: BoundSql,
    ) -> BoundSql {
        let (min, max) = Self::integer_bounds(column, kind);
        let mut checked = BoundSql::sql("CASE WHEN typeof(");
        checked
            .push(expression.clone())
            .push(") IN ('integer', 'null') AND COALESCE((")
            .push(expression.clone())
            .push(format!(") BETWEEN {min} AND {max}, 1) THEN "))
            .push(expression)
            .push(format!(" ELSE {SQLITE_ABORT} END"));
        checked
    }

    /// Keep SQLite arithmetic within the model's readable Float/Double/Decimal range.
    /// SQLite otherwise accepts infinity (or a value too wide for f32), which
    /// cannot round-trip through JSON and typed reads. The error aborts the
    /// entire statement, including rows already updated; NULL stays NULL, as
    /// `expression` is where `nullable` is. `kind` is the column's type, and
    /// any other is left alone.
    fn sqlite_float_checked(
        kind: Option<&ColumnType>,
        nullable: BoundSql,
        expression: BoundSql,
    ) -> BoundSql {
        let maximum = match kind {
            Some(ColumnType::Float) => f64::from(f32::MAX),
            Some(ColumnType::Double) => f64::MAX,
            Some(ColumnType::Decimal(_) | ColumnType::Money(_)) => {
                crate::internal::SQLITE_DECIMAL_MAX
            }
            _ => return expression,
        };
        let mut checked = BoundSql::sql("CASE WHEN ");
        checked
            .push(nullable)
            .push(" IS NULL OR (")
            .push(expression.clone())
            .push(format!(") BETWEEN -{maximum:e} AND {maximum:e} THEN "))
            .push(expression)
            .push(format!(" ELSE {SQLITE_ABORT} END"));
        if maximum == f64::from(f32::MAX) {
            sqlite_f32_round(checked)
        } else {
            checked
        }
    }

    /// `expression`, NULL where `nullable` is, kept to what the model can read
    /// back from `column`: on SQLite within its float range, as
    /// [`sqlite_float_checked`](Self::sqlite_float_checked) keeps it, or an
    /// integer within its integer range, which PostgreSQL checks too. `kind`
    /// is the column's type.
    pub(super) fn checked(
        column: &str,
        kind: Option<&ColumnType>,
        db_type: DatabaseType,
        nullable: BoundSql,
        expression: BoundSql,
    ) -> BoundSql {
        match db_type {
            DatabaseType::SQLite if kind.is_some_and(crate::internal::is_integer) => {
                Self::sqlite_integer_checked(column, kind, expression)
            }
            DatabaseType::SQLite => Self::sqlite_float_checked(kind, nullable, expression),
            DatabaseType::Postgres => Self::postgres_integer_checked(column, kind, expression),
            _ => expression,
        }
    }

    /// `col` multiplied, or with `divide` divided, by `factor`.
    ///
    /// An integer column is scaled exactly and rounded half away from zero,
    /// since an `f64` holds integers exactly only up to 2^53: PostgreSQL,
    /// MySQL and MariaDB take the factor as a decimal, and SQLite, which has
    /// no decimal arithmetic, as a fraction of two integers. SQLite would
    /// otherwise store the REAL product, after which the model cannot read
    /// the row. A decimal column takes the factor as a decimal too, where the
    /// backend has one, and floating-point columns take an `f64`. On SQLite
    /// and PostgreSQL an integer result must stay within the field's range.
    /// `kind` is the column's type.
    pub(super) fn scaled(
        column: &str,
        kind: Option<&ColumnType>,
        col: &str,
        db_type: DatabaseType,
        factor: f64,
        divide: bool,
    ) -> Result<BoundSql> {
        if !factor.is_finite() || (divide && factor == 0.0) {
            return Err(Error::query(
                "bulk arithmetic requires a finite factor and a nonzero divisor",
            ));
        }
        let integral = kind.is_some_and(crate::internal::is_integer);
        let decimal = matches!(kind, Some(ColumnType::Decimal(_) | ColumnType::Money(_)));
        let operator = if divide { "/" } else { "*" };

        match (db_type, exact_decimal(factor)) {
            (DatabaseType::SQLite, Some(exact)) if integral => {
                if let Some(scaled) = sqlite_integer_scale(col, exact, divide) {
                    return Ok(Self::sqlite_integer_checked(column, kind, scaled));
                }
            }
            (DatabaseType::Postgres | DatabaseType::MySQL | DatabaseType::MariaDB, Some(exact))
                if integral || decimal =>
            {
                let scaled = applied(col, operator, Value::Decimal(Some(exact)));
                return Ok(if db_type == DatabaseType::Postgres {
                    Self::postgres_integer_checked(column, kind, scaled)
                } else {
                    scaled
                });
            }
            _ => {}
        }

        if integral && db_type == DatabaseType::SQLite {
            return Err(Error::query(
                "SQLite cannot scale this integer column exactly with the requested factor",
            ));
        }
        let scaled = applied(col, operator, Value::Double(Some(factor)));
        Ok(match db_type {
            DatabaseType::SQLite => Self::sqlite_float_checked(kind, BoundSql::sql(col), scaled),
            _ => scaled,
        })
    }

    /// `col` plus or minus `by`, as `operator` says, [`checked`](Self::checked)
    /// to stay readable by the model. `kind` is the column's type, and `by` is
    /// taken as [`step`](Self::step) reads it.
    pub(super) fn stepped(
        column: &str,
        kind: Option<&ColumnType>,
        col: &str,
        db_type: DatabaseType,
        operator: &str,
        by: &Value,
    ) -> Result<BoundSql> {
        let stepped = applied(col, operator, Self::step(kind, db_type, by)?);
        let col = BoundSql::sql(col);
        Ok(Self::checked(column, kind, db_type, col, stepped))
    }

    /// On PostgreSQL, which stores `i8`/`u8` in a SMALLINT, `u16` in an
    /// INT4 and `u32`/`u64` in a BIGINT, `expression` kept within the
    /// field's range, as the assignment rounds it, so the model can still read
    /// the row: anything else fails the whole statement, by casting text that
    /// names the column and the value to BIGINT. NULL stays NULL.
    fn postgres_integer_checked(
        column: &str,
        kind: Option<&ColumnType>,
        expression: BoundSql,
    ) -> BoundSql {
        use ColumnType::{BigUnsigned, SmallUnsigned, TinyInteger, TinyUnsigned, Unsigned};
        if !matches!(
            kind,
            Some(TinyInteger | TinyUnsigned | SmallUnsigned | Unsigned | BigUnsigned)
        ) {
            return expression;
        }
        let (min, max) = Self::integer_bounds(column, kind);
        let mut checked = BoundSql::sql("CASE WHEN ROUND(CAST((");
        checked
            .push(expression.clone())
            .push(format!(") AS NUMERIC)) BETWEEN {min} AND {max} THEN "))
            .push(expression.clone())
            .push(" ELSE CAST(")
            .push(Value::from(format!(
                "{column} is outside the model's integer range: "
            )))
            .push(" || CAST((")
            .push(expression)
            .push(") AS TEXT) AS BIGINT) END");
        checked
    }
}
