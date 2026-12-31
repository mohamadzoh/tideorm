//! The statement behind `insert_or_update()`, `on_conflict(..).insert()` and
//! `on_conflict(..).insert_if_absent()`.

#[cfg(feature = "mysql")]
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(feature = "mysql")]
use crate::config::DatabaseType;
#[cfg(feature = "mysql")]
use crate::error::DbFailureKind;
use crate::error::{Error, Result};
#[cfg(feature = "mysql")]
use crate::internal::ConnectionTrait;
use crate::internal::{ActiveModelTrait, ColumnTrait, EntityTrait, OnConflict, QueryFilter};
#[cfg(feature = "mysql")]
use crate::orm::QuerySelect;
use crate::orm::sql_builder::Expr;

use super::{Model, OnConflictBuilder};

/// Insert `model`, or update the stored row it collides with on `builder`'s
/// conflict columns, and return the row as stored. No callback runs, as none
/// does for any upsert. `managed_created_at` names the model's managed
/// `created_at` columns, which an update keeps unless it names them.
#[doc(hidden)]
pub async fn __upsert<M>(
    model: M,
    builder: OnConflictBuilder<M>,
    managed_created_at: &[&str],
) -> Result<M>
where
    M: Model,
{
    write::<M>(model, builder, managed_created_at, false)
        .await?
        .ok_or_else(|| Error::query("an upsert returned no row"))
}

/// Insert `model` unless a row holds `builder`'s conflict columns, which is
/// left as it is: the inserted row, or `None`. No callback runs.
#[doc(hidden)]
pub async fn __insert_if_absent<M>(model: M, builder: OnConflictBuilder<M>) -> Result<Option<M>>
where
    M: Model,
{
    write::<M>(model, builder, &[], true).await
}

/// The shared body; `None` only with `if_absent`, whose update list is empty.
async fn write<M>(
    model: M,
    builder: OnConflictBuilder<M>,
    managed_created_at: &[&str],
    if_absent: bool,
) -> Result<Option<M>>
where
    M: Model,
{
    super::__ensure_writable::<M>(if if_absent {
        "insert_if_absent"
    } else {
        "an upsert"
    })?;
    crate::validation::Validate::validate(&model).map_err(Error::from)?;
    let table = M::table_name();
    let operation = if if_absent {
        "insert_if_absent"
    } else {
        "insert_or_update"
    };

    for column in &builder.conflict_columns {
        // Compared as the column it names, as the conflict target is.
        if super::__encrypted_column::<M>(column).is_some() {
            return Err(Error::query(format!(
                "encrypted field '{}' cannot be used as an {} conflict column for {}; encrypted fields use randomized ciphertext, so use a plaintext unique key instead",
                column, operation, table
            )));
        }
    }
    // The column lists take field or column names; they are compared as
    // column names.
    let conflict_cols: Vec<String> = builder
        .conflict_columns
        .into_iter()
        .map(|column| M::canonical_column_name(&column).map_or(column, str::to_string))
        .collect();
    if conflict_cols.is_empty() {
        return Err(Error::query("upsert requires at least one conflict column"));
    }
    let is_key_column = |column: &str| M::primary_key_names().contains(&column);
    let auto_increment = M::primary_key_auto_increment();

    // A key the database has not numbered yet conflicts with no row: keyed by
    // it alone the upsert inserts the row, and otherwise the database numbers
    // it as an insert would, rather than storing its placeholder `0`.
    let key_is_new = auto_increment && model.is_new();
    let include_pk = !key_is_new
        && (conflict_cols.iter().any(|column| is_key_column(column)) || !auto_increment);

    let resolve = |column: &str, role: &str| {
        M::column_from_str(column)
            .ok_or_else(|| Error::query(format!("unknown {role} column '{column}' for {table}")))
    };
    let conflict_columns = conflict_cols
        .iter()
        .map(|column| resolve(column, "conflict"))
        .collect::<Result<Vec<_>>>()?;

    // The values the row is looked up by afterwards, before the write
    // encrypts any: a conflict column is never encrypted, and a key never is.
    let lookup = model.clone();
    let mut active = model.try_into_active_model()?;
    // The insert half stamps managed timestamps like `create()` does; a
    // conflict on the key needs the key in the insert as well, and any other
    // conflict leaves an auto-increment key to the database.
    if auto_increment {
        for &key in M::primary_key_columns() {
            if include_pk {
                active.set(key, lookup.get(key));
            } else {
                active.not_set(key);
            }
        }
    }

    let update_cols = update_column_names::<M>(
        builder.update_columns,
        builder.exclude_columns,
        &conflict_cols,
        managed_created_at,
    )?;
    let update_columns = update_cols
        .iter()
        .map(|column| resolve(column, "update"))
        .collect::<Result<Vec<_>>>()?;

    // Validate the column lists even when a generated key makes this an insert.
    if key_is_new && conflict_cols.iter().all(|column| is_key_column(column)) {
        return super::__insert_row::<M>(active).await.map(Some);
    }
    if !update_columns.is_empty() {
        super::crud::ensure_not_append_only::<M>("an upsert that updates the existing row")?;
    }

    let error_context = move || {
        crate::internal::model_error_context::<M>(format!(
            "{} into {} on conflict ({})",
            operation,
            table,
            conflict_cols.join(", ")
        ))
    };
    let connection = super::crud::writable_connection::<M>(&active)?;
    // Checked before the MySQL family's upsert opens a transaction of its own.
    super::crud::ensure_in_transaction::<M>(&connection, "upsert")?;
    let executor = connection.executor();

    // Only the `mysql` feature builds a MySQL-family driver, so without it the
    // emulation would be compiled for every model and never run.
    #[cfg(feature = "mysql")]
    if matches!(
        executor.get_database_backend(),
        DatabaseType::MySQL | DatabaseType::MariaDB
    ) {
        if update_cols.iter().any(|column| is_key_column(column)) {
            return Err(Error::query(
                "MySQL upsert update_columns() cannot update a primary key; omit primary-key columns from the update list",
            ));
        }
        return upsert_mysql::<M>(
            lookup,
            active,
            conflict_columns,
            update_columns,
            if_absent,
            error_context,
        )
        .await;
    }

    // `ON CONFLICT` names its target, so a conflict on another unique key
    // fails the statement instead of updating a row the target does not name,
    // and `RETURNING` hands back the row the statement wrote, inserted or
    // updated. Whether a NULL conflict value conflicts is the constraint's to
    // say (`NULLS NOT DISTINCT`), so it goes to the database too. With nothing
    // to overwrite, the conflict columns are set to themselves: the stored
    // row is kept, and still returned.
    let mut on_conflict = OnConflict::columns(conflict_columns.iter().copied());
    if update_columns.is_empty() && (if_absent || M::append_only()) {
        // An append-only table may refuse every UPDATE (a trigger, a revoked
        // privilege), which the self-assignment below is: the conflict does
        // nothing instead, and the kept row is read back unless only an
        // insert is wanted.
        on_conflict.do_nothing();
        let explicit_key = crate::internal::holds_auto_increment_key::<M>(&active);
        let mut inserted = connection
            .invalidating(crate::internal::run_statement(
                M::Entity::insert(active)
                    .on_conflict(on_conflict)
                    .exec_with_returning_many(&executor),
                &error_context,
            ))
            .await?;
        if let Some(row) = inserted.pop() {
            return super::crud::stored_row::<M>(&connection, &executor, Ok(row), explicit_key)
                .await
                .map(Some);
        }
        if if_absent {
            return Ok(None);
        }
        let finder = conflict_columns
            .iter()
            .fold(M::Entity::find(), |finder, column| {
                let value = lookup.get(*column);
                if crate::query::is_sql_null(&value) {
                    finder.filter(column.is_null())
                } else {
                    finder.filter(column.eq(value))
                }
            });
        return match crate::internal::run_statement(finder.one(&executor), &error_context).await? {
            Some(row) => Ok(Some(row.finish_load(&connection))),
            None => Err(Error::query(format!(
                "the row of {table} an upsert kept on its conflict is not visible to this \
                 transaction's snapshot; retry the transaction"
            ))),
        };
    }
    if update_columns.is_empty() {
        for column in &conflict_columns {
            on_conflict.value(*column, Expr::col((M::Entity::default(), *column)));
        }
    } else {
        on_conflict.update_columns(update_columns);
    }
    let explicit_key = crate::internal::holds_auto_increment_key::<M>(&active);
    let row = connection
        .invalidating(crate::internal::run_statement(
            M::Entity::insert(active)
                .on_conflict(on_conflict)
                .exec_with_returning(&executor),
            error_context,
        ))
        .await;
    super::crud::stored_row::<M>(&connection, &executor, row, explicit_key)
        .await
        .map(Some)
}

/// The columns an upsert overwrites on a conflict, as column names: those
/// `update_columns` names, or else every column but those `exclude_columns`
/// names, the key, the conflict columns and a managed `created_at`.
fn update_column_names<M: Model>(
    update_columns: Option<Vec<String>>,
    exclude_columns: Option<Vec<String>>,
    conflict_cols: &[String],
    managed_created_at: &[&str],
) -> Result<Vec<&'static str>> {
    let table = M::table_name();
    if let Some(columns) = update_columns {
        return columns
            .iter()
            .map(|column| {
                M::canonical_column_name(column).ok_or_else(|| {
                    Error::query(format!("unknown update column '{column}' for {table}"))
                })
            })
            .collect();
    }
    let exclude = exclude_columns
        .unwrap_or_default()
        .iter()
        .map(|name| {
            M::canonical_column_name(name).ok_or_else(|| {
                Error::query(format!(
                    "unknown column '{name}' in update_all_except() for {table}"
                ))
            })
        })
        .collect::<Result<Vec<&str>>>()?;
    // The key and the conflict columns are what matched the stored row, so
    // they stay as they are; so does a managed `created_at`, unless named.
    Ok(M::column_names()
        .iter()
        .copied()
        .filter(|column| {
            !exclude.contains(column)
                && !managed_created_at.contains(column)
                && !M::primary_key_names().contains(column)
                && !conflict_cols.iter().any(|conflict| conflict == column)
        })
        .collect())
}

/// How often an upsert that began its own transaction runs it when it
/// deadlocks with another.
#[cfg(feature = "mysql")]
const UPSERT_ATTEMPTS: u32 = 5;

/// The MySQL-family upsert, `None` when `if_absent` found the row. `ON DUPLICATE KEY UPDATE` fires on a conflict
/// with any unique key, not only the conflict columns, so it can update a row
/// they do not name. Instead, one transaction locks the row the conflict
/// columns name and updates it, or inserts the model when there is none, where
/// a conflict on another unique key fails as the duplicate it is and writes
/// nothing. A NULL conflict value matches no row: MySQL's unique keys never
/// treat NULLs as equal.
///
/// The row is looked for without a lock first: locking a key no row has locks
/// the gap around it, which two upserts can both hold, and then neither can
/// insert into it. An insert another upsert beat is refused in its savepoint,
/// and the row that won is updated instead. Two so refused both hold a shared
/// lock on that row, so one of them can still deadlock; it runs again, locking
/// first.
///
/// That look runs before the transaction, whose snapshot it would take: MariaDB
/// 11.6+ refuses to lock a row changed since the snapshot (error 1020). Inside
/// a caller's transaction there is no before, so MariaDB locks first there.
#[cfg(feature = "mysql")]
async fn upsert_mysql<M>(
    lookup: M,
    active: M::ActiveModel,
    conflict_columns: Vec<<M::Entity as EntityTrait>::Column>,
    update_columns: Vec<<M::Entity as EntityTrait>::Column>,
    if_absent: bool,
    error_context: impl Fn() -> crate::error::ErrorContext + Clone + Send + Sync + 'static,
) -> Result<Option<M>>
where
    M: Model,
{
    let deadlocked = |error: &Error| {
        matches!(
            error.failure_kind(),
            DbFailureKind::Deadlock | DbFailureKind::SerializationFailure
        )
    };
    let connection = crate::database::__current_connection()?;
    validate_mysql_conflict_target::<M>(&connection, &conflict_columns).await?;
    let conflicts = !conflict_columns
        .iter()
        .any(|column| crate::query::is_sql_null(&lookup.get(*column)));
    let locks_first = conflicts
        && (connection.record().is_some()
            && connection.executor().get_database_backend() == DatabaseType::MariaDB
            || conflicting_row(
                &connection,
                &lookup,
                &conflict_columns,
                false,
                &error_context,
            )
            .await?
            .is_some());
    drop(connection);
    let locks_first = std::sync::Arc::new(AtomicBool::new(locks_first));
    crate::database::__current_db()?
        .retry_transaction(
            Default::default(),
            UPSERT_ATTEMPTS,
            deadlocked,
            async move |_| {
                if !conflicts {
                    return super::__insert_row::<M>(active).await.map(Some);
                }
                let connection = crate::database::__current_connection()?;
                let find = || {
                    conflicting_row(
                        &connection,
                        &lookup,
                        &conflict_columns,
                        true,
                        &error_context,
                    )
                };
                // An attempt that failed met another upsert's row.
                let existing = if locks_first.swap(true, Ordering::Relaxed) {
                    find().await?
                } else {
                    None
                };
                let row = match existing {
                    Some(row) => row,
                    None => {
                        let insert = active.clone();
                        let inserted = crate::database::__current_db()?
                            .transaction(async move |_| super::__insert_row::<M>(insert).await)
                            .await;
                        match inserted {
                            // No row then: another unique key refused the insert.
                            Err(error) if error.is_unique_violation() => {
                                find().await?.ok_or(error)?
                            }
                            outcome => return outcome.map(Some),
                        }
                    }
                };

                if update_columns.is_empty() {
                    return Ok((!if_absent).then(|| row.finish_load(&connection)));
                }
                let primary_key = row.primary_key();
                let mut update = row.into_active_model();
                for column in update_columns {
                    if let Some(value) = active.get(column).into_value() {
                        update.set(column, value);
                    }
                }
                let executor = connection.executor();
                connection
                    .invalidating(crate::internal::run_statement(
                        M::Entity::update(update).exec_without_returning(&executor),
                        &error_context,
                    ))
                    .await?;
                // A locking read sees the latest row. A plain one reads this
                // transaction's snapshot, which can predate the row, unless the
                // update changed something in it.
                let written = crate::internal::run_statement(
                    M::Entity::find()
                        .filter(M::primary_key_condition(&primary_key))
                        .lock_exclusive()
                        .one(&executor),
                    &error_context,
                )
                .await?;
                match written {
                    Some(row) => Ok(Some(row.finish_load(&connection))),
                    None => {
                        Err(Error::query("the updated row is gone").with_context(error_context()))
                    }
                }
            },
        )
        .await
}

/// The row whose `columns` hold `lookup`'s values, locked for an update with
/// `lock`.
#[cfg(feature = "mysql")]
async fn conflicting_row<M: Model>(
    connection: &crate::database::ConnectionRef,
    lookup: &M,
    columns: &[<M::Entity as EntityTrait>::Column],
    lock: bool,
    error_context: &(impl Fn() -> crate::error::ErrorContext + Sync),
) -> Result<Option<M>> {
    let mut finder = columns.iter().fold(M::Entity::find(), |finder, column| {
        finder.filter(column.eq(lookup.get(*column)))
    });
    if lock {
        finder = finder.lock_exclusive();
    }
    let mut rows =
        crate::internal::run_statement(finder.all(&connection.executor()), error_context).await?;
    // The target was checked unique, but a key dropped since lets several rows
    // match; updating one of them would be a guess.
    if rows.len() > 1 {
        return Err(Error::query(format!(
            "upsert conflict columns match {} rows of {}; they no longer form a unique key",
            rows.len(),
            M::table_name()
        )));
    }
    Ok(rows.pop())
}

/// MySQL's emulation must have the same full unique-key target as ON
/// CONFLICT: a unique index whose key parts are the conflict columns, whole.
/// A target found valid is remembered per pool; were its key dropped later,
/// [`upsert_mysql`] refuses a conflict that matches several rows.
#[cfg(feature = "mysql")]
async fn validate_mysql_conflict_target<M: Model>(
    connection: &crate::database::ConnectionRef,
    columns: &[<M::Entity as EntityTrait>::Column],
) -> Result<()> {
    use crate::orm::sql_builder::Iden;
    use std::collections::{BTreeSet, HashSet};
    type Target = (u64, Option<&'static str>, &'static str, BTreeSet<String>);
    const MAX_VALID_TARGETS: usize = 1024;
    static VALID: std::sync::LazyLock<parking_lot::Mutex<HashSet<Target>>> =
        std::sync::LazyLock::new(Default::default);

    let target: BTreeSet<String> = columns.iter().map(Iden::to_string).collect();
    let key = (
        connection.identity(),
        M::schema_name(),
        M::table_name(),
        target,
    );
    if VALID.lock().contains(&key) {
        return Ok(());
    }
    let executor = connection.executor();
    let indexes = crate::schema::catalog::table_indexes(
        &executor,
        executor.get_database_backend(),
        key.1,
        key.2,
    )
    .await?;
    let target = &key.3;
    let valid = target.len() == columns.len()
        && indexes.iter().any(|index| {
            index.unique
                && index.whole_columns
                && index.columns.len() == target.len()
                && index.columns.iter().all(|column| target.contains(column))
        });
    if !valid {
        return Err(Error::query(format!(
            "upsert conflict columns ({}) must match a complete unique index on {}",
            target.iter().cloned().collect::<Vec<_>>().join(", "),
            M::table_name()
        )));
    }
    let mut valid = VALID.lock();
    // Pools come and go, and a target checked again costs one catalog read.
    if valid.len() >= MAX_VALID_TARGETS {
        valid.clear();
    }
    valid.insert(key);
    Ok(())
}
