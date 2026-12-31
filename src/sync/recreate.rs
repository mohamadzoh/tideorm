//! The drops of `force_sync`: every registered table that exists, each one
//! before the registered tables its foreign keys reference.

use std::collections::BTreeSet;

use crate::config::DatabaseType;
use crate::database::Database;
use crate::error::Result;
use crate::internal::OrmConnection;
use crate::schema::catalog;
use crate::{tide_debug, tide_warn};

use super::schema::{ModelSchema, execute_ddl, qualifying_schema, table_reference};

/// Refuse `force_sync` where `environment` (`TIDEORM_ENV`) is `production`,
/// in any case as the CLI reads it, unless `allowed`
/// (`TIDEORM_ALLOW_FORCE_SYNC`): it deletes every registered table's rows.
pub(super) fn refuse_in_production(environment: Option<&str>, allowed: bool) -> Result<()> {
    let production = environment.is_some_and(|name| name.trim().eq_ignore_ascii_case("production"));
    if production && !allowed {
        return Err(crate::Error::configuration(
            "force_sync drops and recreates every registered table, and TIDEORM_ENV is \
             production; set TIDEORM_ALLOW_FORCE_SYNC=true to run it anyway",
        ));
    }
    Ok(())
}

/// Drop the tables of `models` that exist, `existing[i]` saying whether
/// `models[i]`'s does.
///
/// A table a foreign key references cannot be dropped first on MySQL and
/// MariaDB, which report one. PostgreSQL's `CASCADE` drops the keys other
/// tables hold on a table (not those tables), so a reference cycle or an
/// unregistered referencing table is left to it; it drops the views reading a
/// table too. SQLite drops with foreign keys off, where a `DROP TABLE` would
/// otherwise delete or null the rows of the tables referencing it.
pub(super) async fn drop_tables(
    db: &Database,
    conn: &OrmConnection,
    backend: DatabaseType,
    models: &[ModelSchema],
    existing: &[bool],
) -> Result<()> {
    let tables: Vec<&ModelSchema> = models
        .iter()
        .zip(existing)
        .filter_map(|(model, &exists)| exists.then_some(model))
        .collect();
    let mut references = Vec::with_capacity(tables.len());
    for (index, model) in tables.iter().enumerate() {
        let referenced = catalog::referenced_tables(
            conn,
            backend,
            qualifying_schema(model, backend),
            &model.table_name,
        )
        .await?;
        let targets: Vec<usize> = (0..tables.len())
            .filter(|&other| {
                other != index
                    && referenced
                        .iter()
                        .any(|name| names_table(name, tables[other], backend))
            })
            .collect();
        references.push(targets);
    }

    let drops: Vec<&ModelSchema> = drop_order(&references)
        .into_iter()
        .map(|index| tables[index])
        .collect();
    match backend {
        DatabaseType::Postgres => warn_dependent_views(conn, &drops).await,
        #[cfg(feature = "sqlite")]
        DatabaseType::SQLite if !drops.is_empty() => {
            return drop_without_foreign_keys(db, conn, &drops).await;
        }
        _ => {}
    }
    #[cfg(not(feature = "sqlite"))]
    let _ = db;
    drop_each(conn, backend, &drops).await
}

async fn drop_each(
    conn: &OrmConnection,
    backend: DatabaseType,
    models: &[&ModelSchema],
) -> Result<()> {
    for model in models {
        let cascade = if backend == DatabaseType::Postgres {
            " CASCADE"
        } else {
            ""
        };
        let sql = format!(
            "DROP TABLE IF EXISTS {}{cascade}",
            table_reference(model, backend)
        );
        execute_ddl(conn, backend, model, sql).await?;
        tide_warn!("Dropped TideORM table: {}", model.table_name);
    }
    Ok(())
}

/// Name the views and materialized views `CASCADE` is about to drop with
/// `models`' tables. A server that cannot list them only loses the warning.
async fn warn_dependent_views(conn: &OrmConnection, models: &[&ModelSchema]) {
    const SQL: &str = "WITH RECURSIVE dependents(oid) AS (\
        SELECT to_regclass($1)::oid \
        UNION \
        SELECT r.ev_class FROM dependents t \
        JOIN pg_depend d ON d.refobjid = t.oid AND d.classid = 'pg_rewrite'::regclass \
            AND d.refclassid = 'pg_class'::regclass \
        JOIN pg_rewrite r ON r.oid = d.objid) \
        SELECT (n.nspname || '.' || c.relname)::text AS name FROM dependents t \
        JOIN pg_class c ON c.oid = t.oid AND c.relkind IN ('v', 'm') \
        JOIN pg_namespace n ON n.oid = c.relnamespace";
    let mut views = BTreeSet::new();
    for model in models {
        let table = table_reference(model, DatabaseType::Postgres);
        let read = async {
            catalog::query(conn, DatabaseType::Postgres, SQL, vec![table.into()])
                .await?
                .iter()
                .map(|row| catalog::get::<String>(row, "name"))
                .collect::<Result<Vec<_>>>()
        };
        match read.await {
            Ok(names) => views.extend(names),
            Err(error) => tide_debug!("Could not list the views CASCADE drops: {}", error),
        }
    }
    for view in views {
        tide_warn!("force_sync drops view {view} with the table it reads; create it again");
    }
}

/// Drop `models`' SQLite tables with foreign keys off, on a session of its
/// own: the pragma holds for one connection.
#[cfg(feature = "sqlite")]
async fn drop_without_foreign_keys(
    db: &Database,
    conn: &OrmConnection,
    models: &[&ModelSchema],
) -> Result<()> {
    // No session reaches a private database, so its one connection does.
    let private = conn
        .get_sqlite_connection_pool()
        .filter(|pool| pool.connect_options().is_connection_private());
    let Some(pool) = private else {
        let session = db.pin_session().await?;
        let dropped = async {
            let conn = session.__internal_connection()?;
            pragma(&conn, "PRAGMA foreign_keys = OFF").await?;
            drop_each(&conn, DatabaseType::SQLite, models).await
        }
        .await;
        let closed = session.close().await;
        return dropped.and(closed);
    };
    if pool.options().get_max_connections() != 1 {
        return Err(crate::Error::configuration(
            "force_sync turns SQLite's foreign keys off on one connection, and each connection \
             of a private database has its own: set max_connections(1)",
        ));
    }
    let enforced = match pragma(conn, "PRAGMA foreign_keys").await?.first() {
        Some(row) => catalog::get::<i64>(row, "foreign_keys")? != 0,
        None => false,
    };
    pragma(conn, "PRAGMA foreign_keys = OFF").await?;
    let dropped = drop_each(conn, DatabaseType::SQLite, models).await;
    // Back on also when a drop failed: the connection stays in the pool.
    let restored = if enforced {
        pragma(conn, "PRAGMA foreign_keys = ON").await.map(drop)
    } else {
        Ok(())
    };
    dropped.and(restored)
}

#[cfg(feature = "sqlite")]
async fn pragma(conn: &OrmConnection, sql: &str) -> Result<Vec<crate::internal::QueryResult>> {
    catalog::query(conn, DatabaseType::SQLite, sql, Vec::new()).await
}

/// Whether a referenced table, as the catalog writes it (`schema.name` on
/// PostgreSQL for a table outside the current schema), is `model`'s.
fn names_table(reference: &str, model: &ModelSchema, backend: DatabaseType) -> bool {
    match reference.rsplit_once('.') {
        Some((schema, name)) if backend == DatabaseType::Postgres => {
            schema == model.schema_name && name == model.table_name
        }
        _ if backend == DatabaseType::SQLite => reference.eq_ignore_ascii_case(&model.table_name),
        _ => reference == model.table_name,
    }
}

/// The order to drop tables in, given the tables each one references: a
/// table goes before every table it references. The members of a reference
/// cycle keep their order and go last.
fn drop_order(references: &[Vec<usize>]) -> Vec<usize> {
    let mut referenced_by = vec![0_usize; references.len()];
    for &target in references.iter().flatten() {
        referenced_by[target] += 1;
    }
    let mut dropped = vec![false; references.len()];
    let mut order = Vec::with_capacity(references.len());
    while let Some(next) =
        (0..references.len()).find(|&table| !dropped[table] && referenced_by[table] == 0)
    {
        dropped[next] = true;
        order.push(next);
        for &target in &references[next] {
            referenced_by[target] -= 1;
        }
    }
    order.extend((0..references.len()).filter(|&table| !dropped[table]));
    order
}

#[cfg(test)]
#[path = "../../tests/unit/sync_recreate_tests.rs"]
mod tests;
