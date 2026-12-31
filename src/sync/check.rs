//! `Database::check_schema`: whether the database has what the models read,
//! without changing it.

use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap};

use crate::config::DatabaseType;
use crate::database::Database;
use crate::error::{Error, Result};
use crate::internal::ConnectionTrait;
use crate::schema::catalog;

use super::schema::{ModelSchema, qualifying_schema, unqualified_schema};
use super::{CompiledModelRegistration, RegisterModels};

impl Database {
    /// Check that the database has the table and every column each compiled
    /// model reads, without creating or changing anything: every
    /// `#[tideorm::model]` linked into the program, `read_only` ones against
    /// their view.
    ///
    /// Only names are compared, not column types, nullability, keys or
    /// indexes. The [`Error::Configuration`] lists everything missing.
    ///
    /// ```no_run
    /// # async fn example(db: &tideorm::Database) -> tideorm::Result<()> {
    /// db.check_schema().await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn check_schema(&self) -> Result<()> {
        let models = inventory::iter::<CompiledModelRegistration>
            .into_iter()
            .map(|model| ((model.type_name)(), (model.sync_schema)()))
            .collect();
        check(self, models).await
    }

    /// [`check_schema`](Self::check_schema) for the models named, one or a
    /// tuple of them, as `TideConfig::models` takes them.
    ///
    /// ```no_run
    /// # #[tideorm::model(table = "users")]
    /// # struct User { #[tideorm(primary_key)] id: i64 }
    /// # #[tideorm::model(table = "posts")]
    /// # struct Post { #[tideorm(primary_key)] id: i64 }
    /// # async fn example(db: &tideorm::Database) -> tideorm::Result<()> {
    /// db.check_schema_for::<(User, Post)>().await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn check_schema_for<T: RegisterModels>(&self) -> Result<()> {
        let models = T::__schemas().ok_or_else(|| {
            Error::configuration(
                "check_schema_for() takes models and tuples of them, not an implementation \
                 of RegisterModels of your own",
            )
        })?;
        check(self, models).await
    }
}

/// Report what `models`, each with its type name, read and `db` lacks.
async fn check(db: &Database, models: Vec<(&str, ModelSchema)>) -> Result<()> {
    let connection = db.__get_connection()?;
    let executor = connection.executor();
    let backend = executor.get_database_backend();
    // The columns of each table by declared schema and name, read once.
    let mut tables = HashMap::<(String, String), Vec<String>>::new();
    // A missing table has no column, and so sorts before its columns.
    let mut missing = BTreeSet::<(String, Option<String>, &str)>::new();

    for (type_name, mut model) in models {
        let name = type_name.rsplit("::").next().unwrap_or(type_name);
        let key = (model.schema_name.clone(), model.table_name.clone());
        let table = match key.0.as_str() {
            "" => format!("\"{}\"", key.1),
            schema => format!("\"{schema}\".\"{}\"", key.1),
        };
        if let Entry::Vacant(slot) = tables.entry(key.clone()) {
            if backend == DatabaseType::Postgres && model.schema_name.is_empty() {
                model.schema_name = unqualified_schema(&executor, &model.table_name).await?;
            }
            let schema = qualifying_schema(&model, backend);
            let columns =
                catalog::column_names(&executor, backend, schema, &model.table_name).await?;
            slot.insert(columns);
        }
        let existing = &tables[&key];
        if existing.is_empty() {
            missing.insert((table, None, name));
            continue;
        }
        for column in &model.columns {
            // PostgreSQL tells quoted names apart by case; the others do not.
            let found = existing.iter().any(|stored| match backend {
                DatabaseType::Postgres => *stored == column.name,
                _ => stored.eq_ignore_ascii_case(&column.name),
            });
            if !found {
                missing.insert((table.clone(), Some(column.name.clone()), name));
            }
        }
    }

    if missing.is_empty() {
        return Ok(());
    }
    let list: Vec<String> = missing
        .into_iter()
        .map(|(table, column, model)| match column {
            Some(column) => format!("column {table}.\"{column}\" ({model})"),
            None => format!("table {table} ({model})"),
        })
        .collect();
    Err(Error::configuration(format!(
        "the database lacks what the models read: {}",
        list.join("; ")
    )))
}
