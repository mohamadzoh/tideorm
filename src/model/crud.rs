use crate::error::{Error, Result};

use super::Model;

pub(crate) async fn insert_all<M>(models: Vec<M>) -> Result<Vec<M>>
where
    M: Model,
{
    __ensure_writable::<M>("insert_all")?;
    if models.is_empty() {
        return Ok(Vec::new());
    }

    for (index, model) in models.iter().enumerate() {
        if let Err(errors) = model.validate() {
            let mut located = crate::validation::ValidationErrors::new();
            for (field, message) in errors.errors() {
                located.add(
                    field,
                    format!("{message} (the batch's model at index {index})"),
                );
            }
            return Err(located.into());
        }
    }

    crate::internal::QueryExecutor::insert_many::<M>(models).await
}

/// The connection a write of `active` runs on, once every value it writes is
/// one the driver can read back.
pub(super) fn writable_connection<M: Model>(
    active: &M::ActiveModel,
) -> Result<crate::database::ConnectionRef> {
    let connection = crate::database::__current_connection()?;
    let executor = connection.executor();
    crate::internal::ensure_active_values_storable::<M>(active, &executor)?;
    Ok(connection)
}

/// The model a write returned `row` for, read back through `connection`; a
/// write that supplied an auto-increment key moves the key's sequence past it.
pub(super) async fn stored_row<M: Model>(
    connection: &crate::database::ConnectionRef,
    executor: &crate::orm::DatabaseExecutor<'_>,
    row: Result<M>,
    explicit_key: bool,
) -> Result<M> {
    let model = row?.finish_load(connection);
    if explicit_key {
        crate::internal::advance_key_sequence::<M>(executor, std::slice::from_ref(&model)).await?;
    }
    Ok(model)
}

/// Refuse `operation`, any write, on a `read_only` model's rows. The derive
/// calls it before a write's callbacks run.
#[doc(hidden)]
pub fn __ensure_writable<M: crate::model::ModelMeta>(operation: &str) -> Result<()> {
    if M::read_only() {
        return Err(Error::query(format!(
            "{} is read_only: {operation} is refused",
            M::table_name()
        )));
    }
    Ok(())
}

/// Refuse `operation`, an update or delete, on an `append_only` or `read_only`
/// model's rows.
pub(crate) fn ensure_not_append_only<M: crate::model::ModelMeta>(operation: &str) -> Result<()> {
    __ensure_writable::<M>(operation)?;
    if M::append_only() {
        return Err(Error::query(format!(
            "{} is append_only: its rows are only inserted, so {operation} is refused",
            M::table_name()
        )));
    }
    Ok(())
}

/// Refuse `operation`, a write of a `read_only` model's rows, or of a
/// `transaction_only` model's unless `connection`, the one it runs on, is a
/// transaction's.
pub(crate) fn ensure_in_transaction<M: crate::model::ModelMeta>(
    connection: &crate::database::ConnectionRef,
    operation: &str,
) -> Result<()> {
    __ensure_writable::<M>(operation)?;
    if M::transaction_only()
        && !matches!(connection, crate::database::ConnectionRef::Transaction(..))
    {
        return Err(Error::query(format!(
            "{} is transaction_only: {operation} must run inside a transaction",
            M::table_name()
        )));
    }
    Ok(())
}

/// Refuse a delete of `M`'s rows that `append_only` or `transaction_only`
/// forbids here, before the model's `before_delete` runs for a delete that
/// cannot happen.
#[doc(hidden)]
pub fn __ensure_deletable<M: Model>() -> Result<()> {
    ensure_not_append_only::<M>("delete")?;
    if M::transaction_only() {
        ensure_in_transaction::<M>(&crate::database::__current_connection()?, "delete")?;
    }
    Ok(())
}

/// Insert `active` as a new row of `M` and return the row as stored, with no
/// callback: `create()` runs its own around it, and an upsert runs none.
#[doc(hidden)]
pub async fn __insert_row<M>(active: M::ActiveModel) -> Result<M>
where
    M: Model,
{
    use crate::internal::ActiveModelTrait;

    let connection = writable_connection::<M>(&active)?;
    ensure_in_transaction::<M>(&connection, "insert")?;
    let executor = connection.executor();
    let explicit_key = crate::internal::holds_auto_increment_key::<M>(&active);
    let row = connection
        .invalidating(crate::internal::run_statement(
            active.insert(&executor),
            || {
                crate::internal::model_error_context::<M>(format!(
                    "insert into {}",
                    M::table_name()
                ))
            },
        ))
        .await;
    stored_row::<M>(&connection, &executor, row, explicit_key).await
}

/// Write `active` over the row `primary_key` names and return the row as
/// stored, with no callback: `update()` runs its own around it.
#[doc(hidden)]
pub async fn __update_row<M>(active: M::ActiveModel, primary_key: &M::PrimaryKey) -> Result<M>
where
    M: Model,
{
    use crate::internal::ActiveModelTrait;

    let connection = writable_connection::<M>(&active)?;
    let executor = connection.executor();
    // With no column set the engine only reads the row back, which leaves
    // every cached read as it was.
    let writes = active.is_changed();
    if writes {
        ensure_not_append_only::<M>("update")?;
        ensure_in_transaction::<M>(&connection, "update")?;
    }
    let update = crate::internal::run_statement(active.update(&executor), || {
        crate::internal::primary_key_error_context::<M>(
            primary_key,
            format!("update where {}", M::primary_key_display(primary_key)),
        )
    });
    let row = if writes {
        connection.invalidating(update).await
    } else {
        update.await
    };
    stored_row::<M>(&connection, &executor, row, false).await
}

/// Remove `model`'s row for good and report how many rows went, with no
/// callback: `__force_delete()` runs its own around it.
#[doc(hidden)]
pub async fn __delete_row<M: Model>(model: &M) -> Result<u64> {
    use crate::internal::{EntityTrait, QueryFilter};

    __ensure_deletable::<M>()?;
    let primary_key = model.primary_key();
    let connection = crate::database::__current_connection()?;
    let executor = connection.executor();
    // The key condition binds a `u64` past `i64::MAX` as a decimal, which the
    // model's own value could not be bound as.
    let result = connection
        .invalidating(crate::internal::run_statement(
            M::Entity::delete_many()
                .filter(M::primary_key_condition(&primary_key))
                .exec(&executor),
            || {
                crate::internal::primary_key_error_context::<M>(
                    &primary_key,
                    format!("delete where {}", M::primary_key_display(&primary_key)),
                )
            },
        ))
        .await;
    if result.as_ref().is_ok_and(|result| result.rows_affected > 0) {
        connection.recording(|| super::dirty_tracking::forget_model(model));
    }
    Ok(result?.rows_affected)
}

/// The body of [`Model::save`].
pub(super) async fn save<M: Model>(model: M) -> Result<M> {
    __ensure_writable::<M>("save")?;
    if model.is_new() {
        return M::create(model).await;
    }
    let single_counter_key = M::primary_key_auto_increment() && M::primary_key_names().len() == 1;
    if single_counter_key {
        return model.update().await;
    }
    // The hooks run by what the write is, and an append-only model refuses
    // the probing `UPDATE`, so either asks for the row first. The probe
    // counts trashed rows: saving over one must update it, not insert into
    // a conflict with it.
    if model.__has_callbacks() || M::append_only() {
        return if super::exists_including_trashed::<M>(&model.primary_key()).await? {
            model.update().await
        } else {
            M::create(model).await
        };
    }
    // Otherwise the `UPDATE` by the key is the probe, one round trip: it
    // reaches a trashed row too, and one that matched no row is `NotFound`.
    match model.clone().update().await {
        Err(Error::NotFound { .. }) => M::create(model).await,
        saved => saved,
    }
}

pub(crate) async fn transaction<F, T>(f: F) -> Result<T>
where
    F: AsyncFnOnce(&crate::database::Transaction) -> Result<T>,
{
    crate::database::__current_db()?.transaction(f).await
}

/// The row `primary_key` names, trashed or not, as `reload()` and
/// `soft_delete()` read back the record in hand.
pub(crate) async fn reload_by_key<M>(primary_key: M::PrimaryKey) -> Result<M>
where
    M: Model,
{
    let connection = crate::database::__current_connection()?;
    crate::internal::find_by_primary_key::<M>(&connection, &primary_key, true, "reload")
        .await?
        .ok_or_else(|| {
            Error::not_found(format!(
                "{} with {} no longer exists",
                M::table_name(),
                M::primary_key_display(&primary_key)
            ))
        })
}

pub(crate) async fn reload<M>(model: &M) -> Result<M>
where
    M: Model,
{
    reload_by_key::<M>(model.primary_key()).await
}

pub(crate) fn is_new<M>(model: &M) -> bool
where
    M: Model,
{
    M::primary_key_is_new(&model.primary_key())
}

#[cfg(test)]
#[path = "../../tests/unit/model_crud_tests.rs"]
mod tests;
