//! A migration whose `transactional()` is false runs outside a transaction,
//! where SQLite runs statements it refuses inside one.

use tideorm::prelude::*;

/// Runs `up` statement by statement, in a transaction unless `transactional`
/// is false; `foreign_keys_off` as given.
struct Raw {
    version: &'static str,
    up: &'static [&'static str],
    transactional: bool,
    foreign_keys_off: bool,
}

#[tideorm::async_trait::async_trait]
impl Migration for Raw {
    fn version(&self) -> &str {
        self.version
    }
    fn name(&self) -> &str {
        "raw"
    }
    fn transactional(&self) -> bool {
        self.transactional
    }
    fn foreign_keys_off(&self) -> bool {
        self.foreign_keys_off
    }
    async fn up(&self, schema: &mut Schema) -> tideorm::Result<()> {
        for statement in self.up {
            schema.raw(statement).await?;
        }
        Ok(())
    }
    async fn down(&self, _schema: &mut Schema) -> tideorm::Result<()> {
        Ok(())
    }
}

fn raw(version: &'static str, up: &'static [&'static str], transactional: bool) -> Raw {
    Raw {
        version,
        up,
        transactional,
        foreign_keys_off: false,
    }
}

async fn tables(db: &Database) -> Vec<String> {
    db.query_raw_json(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name LIKE 'raw_%' ORDER BY name",
    )
    .await
    .unwrap()
    .into_iter()
    .map(|row| row["name"].as_str().unwrap().to_string())
    .collect()
}

#[tokio::test]
async fn a_statement_sqlite_refuses_in_a_transaction_runs_outside_one() {
    let db = crate::fixtures::memory_database("").await;
    const VACUUM: &[&str] = &["CREATE TABLE raw_kept(id INTEGER)", "VACUUM"];
    let refused = Migrator::new()
        .database(&db)
        .add(raw("001", VACUUM, true))
        .run()
        .await
        .map_err(|failure| failure.error);
    assert!(refused.is_err(), "VACUUM cannot run inside a transaction");
    assert!(
        tables(&db).await.is_empty(),
        "the transaction rolled the table back"
    );

    let applied = Migrator::new()
        .database(&db)
        .add(raw("001", VACUUM, false))
        .run()
        .await
        .map_err(|failure| failure.error)
        .unwrap();
    assert_eq!(applied.applied.len(), 1);
    assert_eq!(tables(&db).await, ["raw_kept"]);
}

/// Outside a transaction nothing undoes the statements before a failure:
/// they stay, and the migration is not recorded, so it runs again.
#[tokio::test]
async fn a_failure_leaves_the_earlier_statements_and_records_nothing() {
    let db = crate::fixtures::memory_database("").await;
    const HALF: &[&str] = &[
        "CREATE TABLE raw_first(id INTEGER)",
        "CREATE TABLE raw_first(id INTEGER)",
    ];
    let failed = Migrator::new()
        .database(&db)
        .add(raw("001", HALF, false))
        .run()
        .await;
    assert!(failed.is_err());
    assert_eq!(tables(&db).await, ["raw_first"]);
    let status = Migrator::new()
        .database(&db)
        .add(raw("001", HALF, false))
        .status()
        .await
        .unwrap();
    assert!(
        status.iter().all(|migration| !migration.applied),
        "{status:?}"
    );
}

#[tokio::test]
async fn a_migration_cannot_be_both_untransacted_and_run_with_foreign_keys_off() {
    let db = crate::fixtures::memory_database("").await;
    let error = Migrator::new()
        .database(&db)
        .add(Raw {
            foreign_keys_off: true,
            ..raw("001", &["CREATE TABLE raw_never(id INTEGER)"], false)
        })
        .run()
        .await
        .map_err(|failure| failure.error)
        .unwrap_err()
        .to_string();
    assert!(error.contains("choose one"), "{error}");
    assert!(tables(&db).await.is_empty());
}
