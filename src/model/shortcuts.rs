//! The bodies of `Model::find_many`, `Model::replicate` and
//! `Model::increment`/`decrement`.

use std::collections::HashMap;

use jiff::{Timestamp, tz::Offset};

use crate::DbValue;
use crate::error::{Error, Result};
use crate::orm::sql_builder::ValueKey;

use super::{Model, crud};

/// A primary key's values, compared by value: an integer whatever its width.
fn key_of<M: Model>(primary_key: &M::PrimaryKey) -> Vec<ValueKey> {
    M::primary_key_values(primary_key)
        .into_iter()
        .map(ValueKey::new)
        .collect()
}

/// Keys per query: a list of UUIDs binds one value each, and SQLite takes
/// 32,766, MySQL 65,535.
const KEYS_PER_QUERY: usize = 5_000;

/// Composite keys per query: each is an `AND` group in one `OR`, which SQLite
/// nests one level deeper per key, up to its expression depth limit of 1000.
const COMPOSITE_KEYS_PER_QUERY: usize = 250;

/// The rows `ids` name, in the order of the first id naming each.
pub(crate) async fn find_many<M: Model>(ids: Vec<M::PrimaryKey>) -> Result<Vec<M>> {
    let mut seen = std::collections::HashSet::new();
    let keys: Vec<_> = ids
        .iter()
        .map(M::primary_key_values)
        .filter(|key| seen.insert(key.iter().cloned().map(ValueKey::new).collect::<Vec<_>>()))
        .collect();
    if keys.is_empty() {
        return Ok(Vec::new());
    }
    // The ids bound the rows read, so `max_rows` holds against their count;
    // the key list itself is TideORM's own query.
    crate::rules::ensure_rows_allowed::<M>("find_many()", Some(keys.len() as u64))?;
    let query = || M::query().with_rule_scope(crate::rules::RuleScope::Internal);
    let names = M::primary_key_names();
    let per_query = match names {
        [_] => KEYS_PER_QUERY,
        _ => COMPOSITE_KEYS_PER_QUERY,
    };
    let mut rows = Vec::new();
    for chunk in keys.chunks(per_query) {
        let chunk_query = match names {
            [name] => query().where_in(*name, chunk.iter().map(|key| key[0].clone())),
            names => query().where_any(|group| {
                chunk.iter().fold(group, |group, key| {
                    group.nested_and(|all| {
                        names
                            .iter()
                            .zip(key)
                            .fold(all, |all, (name, value)| all.where_eq(*name, value.clone()))
                    })
                })
            }),
        };
        rows.extend(chunk_query.get().await?);
    }
    let mut by_key: HashMap<Vec<ValueKey>, usize> = HashMap::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        by_key
            .entry(key_of::<M>(&row.primary_key()))
            .or_insert(index);
    }
    let mut taken = vec![false; rows.len()];
    let mut order = Vec::with_capacity(rows.len());
    for id in &ids {
        if let Some(&index) = by_key.get(&key_of::<M>(id))
            && !std::mem::replace(&mut taken[index], true)
        {
            order.push(index);
        }
    }
    // A key the database matched under its collation but not byte for byte
    // (`'ADA'` for `'ada'`) still names a row the caller asked for: such rows
    // follow, in the order the database returned them.
    order.extend((0..rows.len()).filter(|&index| !taken[index]));
    let mut rows: Vec<Option<M>> = rows.into_iter().map(Some).collect();
    Ok(order
        .into_iter()
        .filter_map(|index| rows[index].take())
        .collect())
}

/// A copy of `model` for creating as a new row: its auto-increment key reset
/// to `0`, live when the original is soft-deleted, its relations unloaded.
pub(crate) fn replicate<M: Model>(model: &M) -> M {
    let mut copy = model.clone();
    if let ([name], true) = (M::primary_key_names(), M::primary_key_auto_increment()) {
        // An auto-increment key is an integer, which takes `0` at any width.
        let _ = copy.set_field_value(name, DbValue::BigInt(Some(0)));
    }
    if M::soft_delete_enabled() {
        let _ = copy.set_field_json(M::deleted_at_column(), serde_json::Value::Null);
    }
    // Wired to the copy's keys and holding none of the original's rows, even
    // where a key is copied (a UUID, a natural key) and a rebuild would keep
    // them.
    copy.__unload_relations();
    copy
}

/// `model`'s row with `column` moved by `by`, in one `UPDATE` that adds to
/// the stored value, read back.
pub(crate) async fn step<M: Model>(
    model: &M,
    column: &(dyn crate::columns::IntoColumnName + Sync),
    by: DbValue,
    down: bool,
) -> Result<M> {
    let stepped = M::own_column_name(column.column_name());
    if let Some(stepped) = stepped
        && M::primary_key_names()
            .iter()
            .any(|name| M::own_column_name(name) == Some(stepped))
    {
        // The row is read back by its key, which the step would have moved.
        return Err(Error::query(format!(
            "increment()/decrement() cannot move {}.{stepped}, a primary key column",
            M::table_name()
        )));
    }
    let primary_key = model.primary_key();
    let mut update = M::update_all().with_trashed();
    update = if down {
        update.decrement(column, by)
    } else {
        update.increment(column, by)
    };
    for (name, value) in M::primary_key_names()
        .iter()
        .zip(M::primary_key_values(&primary_key))
    {
        update = update.where_eq(*name, value);
    }
    let stepped = M::own_column_name(column.column_name());
    if let Some(now) = updated_at_now(model)
        && stepped != M::own_column_name("updated_at")
    {
        update = update.set("updated_at", now);
    }
    if update.execute().await? == 0 {
        return Err(Error::not_found(format!(
            "{} with {} no longer exists",
            M::table_name(),
            M::primary_key_display(&primary_key)
        )));
    }
    crud::reload_by_key::<M>(primary_key).await
}

/// The current time shaped as `model`'s managed `updated_at` holds it, which
/// a write sets: a `Timestamp` or a `DateTime`, optional or not.
/// `None` when the model has no such field.
fn updated_at_now<M: Model>(model: &M) -> Option<DbValue> {
    let now = Timestamp::now();
    match model.field_value("updated_at")? {
        DbValue::Timestamp(_) => Some(DbValue::from(now)),
        DbValue::DateTime(_) => Some(DbValue::from(Offset::UTC.to_datetime(now))),
        _ => None,
    }
}
