//! Migration locking and foreign-key guards, column alterations, schema sync
//! and schema export on SQLite.

use tideorm::prelude::*;

#[path = "migrations/partial_indexes.rs"]
mod partial_indexes;
#[path = "migrations/runner.rs"]
mod runner;
#[path = "migrations/schema_check.rs"]
mod schema_check;
#[path = "migrations/sync.rs"]
mod sync;
#[path = "migrations/transactional.rs"]
mod transactional;

#[tokio::test]
async fn schema_export_ignores_shadow_names_in_other_schemas() {
    for schema in ["aux", "temp"] {
        let db = crate::fixtures::global_memory_database(
            "CREATE TABLE search_data(id INTEGER, name TEXT); \
             CREATE UNIQUE INDEX important_unique ON search_data(name); \
             CREATE TRIGGER important_trigger AFTER INSERT ON search_data \
             BEGIN UPDATE search_data SET id=10 WHERE rowid=NEW.rowid; END; \
             CREATE VIRTUAL TABLE main.own_search USING fts5(body); \
             ATTACH DATABASE ':memory:' AS aux",
        )
        .await;
        db.exec_raw(&format!(
            "CREATE VIRTUAL TABLE {schema}.search USING fts5(body)"
        ))
        .await
        .unwrap();
        let file = crate::fixtures::TempFile::new("shadow-export", "sql");
        SchemaWriter::write_schema(&*file).await.unwrap();
        let sql = std::fs::read_to_string(&*file).unwrap();
        assert!(sql.contains("important_unique"), "{schema}: {sql}");
        assert!(sql.contains("important_trigger"), "{schema}: {sql}");
        // Main's virtual table recreates its own shadow tables during replay.
        assert!(!sql.contains("CREATE TABLE 'own_search_data'"), "{sql}");
        let restored = crate::fixtures::memory_database(&sql).await;
        restored
            .exec_raw("INSERT INTO search_data VALUES(1, 'same')")
            .await
            .unwrap();
        assert_eq!(
            restored
                .query_raw_json("SELECT id FROM search_data")
                .await
                .unwrap()[0]["id"],
            10
        );
        assert!(
            restored
                .exec_raw("INSERT INTO search_data VALUES(2, 'same')")
                .await
                .is_err()
        );
        restored
            .exec_raw("INSERT INTO own_search(body) VALUES('restored')")
            .await
            .unwrap();
        Database::reset_global();
    }
}

#[tokio::test]
async fn whole_migration_operations_exclude_concurrent_runners() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use std::time::Duration;
    use tideorm::migration::{Migration, Migrator, Schema};
    use tokio::sync::Notify;

    #[derive(Default)]
    struct Gate {
        entered: Notify,
        release: Notify,
        downs: AtomicUsize,
    }
    struct Step(&'static str, Arc<Gate>);
    #[tideorm::async_trait::async_trait]
    impl Migration for Step {
        fn version(&self) -> &str {
            self.0
        }
        fn name(&self) -> &str {
            self.0
        }
        async fn up(&self, schema: &mut Schema) -> tideorm::Result<()> {
            schema
                .raw(&format!("CREATE TABLE step_{}(id INTEGER)", self.0))
                .await
        }
        async fn down(&self, schema: &mut Schema) -> tideorm::Result<()> {
            if self.0 == "02" && self.1.downs.fetch_add(1, Ordering::SeqCst) == 0 {
                self.1.entered.notify_one();
                self.1.release.notified().await;
            }
            schema.raw(&format!("DROP TABLE step_{}", self.0)).await
        }
    }

    tokio::time::timeout(Duration::from_secs(10), async {
        for operation in ["reset", "steps", "refresh"] {
            let db = Database::builder()
                .url("sqlite::memory:")
                .max_connections(3)
                .build()
                .await
                .unwrap();
            Database::set_global(db).unwrap();
            let gate = Arc::new(Gate::default());
            let migrator = Arc::new(
                Migrator::new()
                    .add(Step("01", gate.clone()))
                    .add(Step("02", gate.clone())),
            );
            migrator.run().await.unwrap();
            let rollback = migrator.clone();
            let rollback = tokio::spawn(async move {
                match operation {
                    "reset" => rollback.reset().await,
                    "steps" => rollback.rollback_steps(2).await,
                    _ => rollback.refresh().await,
                }
            });
            gate.entered.notified().await;
            let runner = tokio::spawn(async move { migrator.run().await });
            // Give the other runner time to queue while the first down() is held.
            tokio::time::sleep(Duration::from_millis(100)).await;
            gate.release.notify_one();
            let rolled_back = rollback.await.unwrap().unwrap();
            let ran = runner.await.unwrap().unwrap();
            assert_eq!(
                rolled_back
                    .rolled_back
                    .iter()
                    .map(|m| m.version.as_str())
                    .collect::<Vec<_>>(),
                ["02", "01"],
                "{operation}"
            );
            if operation == "refresh" {
                assert_eq!(rolled_back.applied.len(), 2);
                assert_eq!(ran.skipped.len(), 2);
            } else {
                assert_eq!(ran.applied.len(), 2);
            }
            Database::reset_global();
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn concurrent_sqlite_migrators_apply_once() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use tideorm::migration::{Migration, Migrator, Schema};
    struct Once(Arc<AtomicUsize>);
    #[tideorm::async_trait::async_trait]
    impl Migration for Once {
        fn version(&self) -> &str {
            "audit_once"
        }
        fn name(&self) -> &str {
            "audit_once"
        }
        async fn up(&self, schema: &mut Schema) -> tideorm::Result<()> {
            self.0.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            schema
                .raw("CREATE TABLE audit_migration(id INTEGER PRIMARY KEY)")
                .await
        }
        async fn down(&self, schema: &mut Schema) -> tideorm::Result<()> {
            schema.raw("DROP TABLE audit_migration").await
        }
    }
    let db = Database::builder()
        .url("sqlite::memory:")
        .max_connections(2)
        .build()
        .await
        .unwrap();
    Database::set_global(db).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let a = Migrator::new().add(Once(calls.clone()));
    let b = Migrator::new().add(Once(calls.clone()));
    let (a, b) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::join!(a.run(), b.run())
    })
    .await
    .unwrap();
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(a.applied.len() + b.applied.len(), 1);
    assert_eq!(a.skipped.len() + b.skipped.len(), 1);
}

#[tokio::test]
async fn sqlite_export_keeps_names_similar_to_reserved_prefix() {
    crate::fixtures::global_memory_database(
        "CREATE TABLE sqlitex_items(id INTEGER PRIMARY KEY, name TEXT); \
         CREATE TABLE normal(id INTEGER); \
         CREATE INDEX sqlitex_name ON sqlitex_items(name); \
         CREATE TRIGGER sqlitex_insert AFTER INSERT ON sqlitex_items \
         BEGIN INSERT INTO normal VALUES(NEW.id); END",
    )
    .await;
    let path = crate::fixtures::TempFile::new("prefix", "sql");
    SchemaWriter::write_schema(&*path).await.unwrap();
    let script = std::fs::read_to_string(&*path).unwrap();
    let restored = crate::fixtures::memory_database(&script).await;
    restored
        .exec_raw("INSERT INTO sqlitex_items VALUES(7,'kept')")
        .await
        .unwrap();
    assert_eq!(
        restored
            .query_raw_json("SELECT id FROM normal")
            .await
            .unwrap()[0]["id"],
        7
    );
    assert_eq!(
        restored
            .query_raw_json(
                "SELECT count(*) AS n FROM sqlite_master WHERE type='index' AND name='sqlitex_name'"
            )
            .await
            .unwrap()[0]["n"],
        1
    );
    Database::reset_global();
}

/// A migrator run inside a transaction on a one-connection pool finds the
/// lock without asking the pool for the connection the transaction holds.
#[tokio::test]
async fn migrator_runs_inside_a_transaction_on_a_one_connection_pool() {
    use tideorm::migration::{Migration, Migrator, Schema};
    struct CreateTable;
    #[tideorm::async_trait::async_trait]
    impl Migration for CreateTable {
        fn version(&self) -> &str {
            "in_transaction"
        }
        fn name(&self) -> &str {
            "in_transaction"
        }
        async fn up(&self, schema: &mut Schema) -> tideorm::Result<()> {
            schema
                .raw("CREATE TABLE migrated_in_transaction(id INTEGER PRIMARY KEY)")
                .await
        }
        async fn down(&self, schema: &mut Schema) -> tideorm::Result<()> {
            schema.raw("DROP TABLE migrated_in_transaction").await
        }
    }
    let db = crate::fixtures::global_memory_database("").await;
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        db.transaction(async |_| Ok(Migrator::new().add(CreateTable).run().await?)),
    )
    .await
    .expect("the migrator waited for a second connection");
    assert_eq!(result.unwrap().applied.len(), 1);
    assert_eq!(
        db.query_raw_json(
            "SELECT count(*) AS n FROM sqlite_master WHERE name = 'migrated_in_transaction'"
        )
        .await
        .unwrap()[0]["n"],
        1
    );
    Database::reset_global();
}

/// SQLite refuses `ADD COLUMN .. UNIQUE`, so a unique column added to a table
/// that has rows comes with a unique index that enforces it instead.
#[tokio::test]
async fn sqlite_adds_a_unique_column_through_a_unique_index() {
    use tideorm::config::DatabaseType;
    use tideorm::migration::{ColumnType, Schema};
    let db = crate::fixtures::global_memory_database(
        "CREATE TABLE unique_additions(id INTEGER PRIMARY KEY); \
         INSERT INTO unique_additions VALUES (1), (2)",
    )
    .await;
    Schema::new(DatabaseType::SQLite)
        .alter_table("unique_additions", |table| {
            table.add_column("email", ColumnType::Text).unique();
        })
        .await
        .unwrap();
    db.exec_raw("UPDATE unique_additions SET email = 'a@x' WHERE id = 1")
        .await
        .unwrap();
    assert!(
        db.exec_raw("UPDATE unique_additions SET email = 'a@x' WHERE id = 2")
            .await
            .is_err()
    );
    // The rollback drops the index with the column.
    Schema::new(DatabaseType::SQLite)
        .alter_table("unique_additions", |table| {
            table.drop_column("email");
        })
        .await
        .unwrap();
    Database::reset_global();
}

/// Dropping a column on SQLite drops the unique index TideORM gave it there
/// and no other: `user_roles`' index on `email` has the name a unique
/// `roles_email` column of `user` would get, and keeps enforcing.
#[tokio::test]
async fn sqlite_drop_column_leaves_another_tables_index_of_the_same_name() {
    use tideorm::config::DatabaseType;
    use tideorm::migration::Schema;
    let db = crate::fixtures::global_memory_database(
        "CREATE TABLE user(id INTEGER PRIMARY KEY, roles_email TEXT); \
         CREATE TABLE user_roles(id INTEGER PRIMARY KEY, email TEXT); \
         CREATE UNIQUE INDEX idx_user_roles_email_unique ON user_roles(email); \
         INSERT INTO user_roles VALUES (1, 'a@x')",
    )
    .await;
    Schema::new(DatabaseType::SQLite)
        .alter_table("user", |table| {
            table.drop_column("roles_email");
        })
        .await
        .unwrap();
    assert!(
        db.exec_raw("INSERT INTO user_roles VALUES (2, 'a@x')")
            .await
            .is_err(),
        "user_roles.email lost its unique index"
    );
    Database::reset_global();
}

#[tokio::test]
async fn dropping_a_renamed_unique_column_removes_its_original_index() {
    use tideorm::config::DatabaseType;
    use tideorm::migration::{ColumnType, Schema};
    let db = crate::fixtures::global_memory_database(
        "CREATE TABLE renamed_unique(id INTEGER PRIMARY KEY, keep TEXT); \
         CREATE INDEX keep_index ON renamed_unique(keep); \
         INSERT INTO renamed_unique VALUES(1,'preserved')",
    )
    .await;
    let mut schema = Schema::new(DatabaseType::SQLite);
    schema
        .alter_table("renamed_unique", |table| {
            table
                .add_column("code", ColumnType::string(None))
                .nullable()
                .unique();
        })
        .await
        .unwrap();
    schema
        .alter_table("renamed_unique", |table| {
            table.rename_column("code", "renamed");
        })
        .await
        .unwrap();
    schema
        .rename_table("renamed_unique", "renamed_table")
        .await
        .unwrap();
    schema
        .alter_table("renamed_table", |table| {
            table.drop_column("renamed");
        })
        .await
        .unwrap();
    // Renames in the same alteration must track both catalog indexes and
    // indexes created by earlier operations of that alteration.
    for added_in_same_call in [false, true] {
        if !added_in_same_call {
            schema
                .alter_table("renamed_table", |table| {
                    table
                        .add_column("code", ColumnType::string(None))
                        .nullable()
                        .unique();
                })
                .await
                .unwrap();
        }
        schema
            .alter_table("renamed_table", |table| {
                if added_in_same_call {
                    table
                        .add_column("code", ColumnType::string(None))
                        .nullable()
                        .unique();
                }
                table.rename_column("code", "intermediate");
                table.rename_column("intermediate", "renamed");
                table.drop_column("renamed");
            })
            .await
            .unwrap();
    }
    assert_eq!(
        db.query_raw_json("SELECT * FROM renamed_table")
            .await
            .unwrap(),
        vec![serde_json::json!({"id":1,"keep":"preserved"})]
    );
    let indexes = db
        .query_raw_json("SELECT name FROM pragma_index_list('renamed_table')")
        .await
        .unwrap();
    assert_eq!(indexes, vec![serde_json::json!({"name":"keep_index"})]);
    Database::reset_global();
}

#[tokio::test]
async fn schema_sync_rejects_index_names_owned_by_another_table() {
    use tideorm::model::IndexDefinition;
    use tideorm::sync::{ColumnDef, ModelSchema, SyncRegistry, sync_database};
    for preexisting in [false, true] {
        let db = crate::fixtures::memory_database("").await;
        if preexisting {
            db.exec_raw(
                "CREATE TABLE collision_first(id INTEGER PRIMARY KEY, code TEXT); \
                 CREATE TABLE collision_second(id INTEGER PRIMARY KEY, code TEXT)",
            )
            .await
            .unwrap();
        }
        SyncRegistry::clear();
        for table in ["collision_first", "collision_second"] {
            SyncRegistry::register_schema(
                ModelSchema::new(table)
                    .column(ColumnDef::new("id", ColumnType::BigInteger).primary_key())
                    .column(ColumnDef::new("code", ColumnType::Text))
                    .indexes(vec![IndexDefinition {
                        name: "shared_unique".into(),
                        columns: vec!["code".into()],
                        unique: true,
                    }]),
            );
        }
        let error = sync_database(&db).await.unwrap_err().to_string();
        assert!(
            error.contains("shared_unique") && error.contains("collision_first"),
            "{error}"
        );
        // A repeated sync must report the same collision on the now-existing tables.
        assert!(sync_database(&db).await.is_err());
        assert!(
            db.exec_raw("INSERT INTO collision_first VALUES(1,'same'),(2,'same')")
                .await
                .is_err()
        );
        SyncRegistry::clear();
    }
}

/// A migration rebuilding a table runs with SQLite's foreign keys off when it
/// asks to, through `Migration::foreign_keys_off`, so the rows pointing at the
/// table keep pointing at it, where the `DROP TABLE` deleted them. Without
/// asking, the pragma is refused rather than ignored, in any spelling (the
/// spellings are unit-tested with `disables_foreign_keys`), and so it is
/// outside a migration, where it would hold for one pooled connection only.
/// A migration leaving a foreign key pointing nowhere is rolled back.
#[tokio::test]
async fn a_table_rebuild_with_foreign_keys_off_keeps_the_rows_pointing_at_it() {
    use tideorm::config::DatabaseType;
    use tideorm::migration::{Migration, Migrator, Schema};

    const REBUILD: [&str; 4] = [
        "CREATE TABLE parents_new(id INTEGER PRIMARY KEY, name TEXT NOT NULL)",
        "INSERT INTO parents_new SELECT id, name FROM parents",
        "DROP TABLE parents",
        "ALTER TABLE parents_new RENAME TO parents",
    ];
    const OFF: &str = "PRAGMA foreign_keys = OFF";

    struct Rebuild {
        version: &'static str,
        pragma: &'static str,
        off: bool,
        orphan: bool,
    }

    #[tideorm::async_trait::async_trait]
    impl Migration for Rebuild {
        fn version(&self) -> &str {
            self.version
        }

        fn name(&self) -> &str {
            self.version
        }

        async fn up(&self, schema: &mut Schema) -> tideorm::Result<()> {
            schema.raw(self.pragma).await?;
            for sql in REBUILD {
                schema.raw(sql).await?;
            }
            if self.orphan {
                schema.raw("DELETE FROM parents").await?;
            }
            schema.raw("PRAGMA foreign_keys = ON").await
        }

        async fn down(&self, _schema: &mut Schema) -> tideorm::Result<()> {
            Ok(())
        }

        fn foreign_keys_off(&self) -> bool {
            self.off
        }
    }

    let (db, _file) = crate::fixtures::file_database("rebuild").await;
    db.exec_raw(
        "CREATE TABLE parents(id INTEGER PRIMARY KEY, name TEXT); \
         CREATE TABLE children(id INTEGER PRIMARY KEY, \
             parent_id INTEGER REFERENCES parents(id) ON DELETE CASCADE); \
         INSERT INTO parents VALUES (1, 'p'); INSERT INTO children VALUES (1, 1)",
    )
    .await
    .unwrap();
    Database::set_global(db.clone()).unwrap();
    let count = |table: &'static str| {
        let db = db.clone();
        async move {
            db.query_raw_json(&format!("SELECT id FROM {table}"))
                .await
                .unwrap()
                .len()
        }
    };
    let run = |version, pragma, off, orphan| async move {
        Migrator::new()
            .add(Rebuild {
                version,
                pragma,
                off,
                orphan,
            })
            .run()
            .await
            .map(drop)
    };

    // A pragma leaving foreign keys on is the caller's to run.
    Schema::new(DatabaseType::SQLite)
        .raw("PRAGMA foreign_keys = 257")
        .await
        .unwrap();
    for pragma in [
        OFF,
        "PRAGMA foreign_keys(OFF)",
        "PRAGMA foreign_keys = ON; PRAGMA foreign_keys = OFF;",
    ] {
        let refused = Schema::new(DatabaseType::SQLite)
            .raw(pragma)
            .await
            .unwrap_err()
            .to_string();
        assert!(
            refused.contains("one connection of a pool"),
            "{pragma}: {refused}"
        );
        let refused = run("refused", pragma, false, false)
            .await
            .unwrap_err()
            .to_string();
        assert!(refused.contains("foreign_keys_off"), "{pragma}: {refused}");
    }
    assert_eq!(count("children").await, 1);
    let orphaned = run("orphan", OFF, true, true)
        .await
        .unwrap_err()
        .to_string();
    assert!(orphaned.contains("matches no row"), "{orphaned}");
    assert_eq!(count("parents").await, 1);
    run("rebuild", OFF, true, false).await.unwrap();
    assert_eq!(count("children").await, 1);

    // The pool's own connections still enforce foreign keys.
    assert!(
        db.exec_raw("INSERT INTO children VALUES (2, 99)")
            .await
            .is_err()
    );

    // A row that already pointed nowhere is the database's, not the migration's,
    // and is reported before the migration runs.
    db.exec_raw(
        "PRAGMA foreign_keys = OFF; INSERT INTO children VALUES (3, 77); PRAGMA foreign_keys = ON",
    )
    .await
    .unwrap();
    let existing = run("existing", OFF, true, false)
        .await
        .unwrap_err()
        .to_string();
    assert!(
        existing.contains("already has 1 row(s) whose foreign key matches no row"),
        "{existing}"
    );

    Database::reset_global();
    drop(db);
}

#[tokio::test]
async fn sqlite_drop_column_uses_the_index_owners_schema() {
    use tideorm::migration::Schema;
    for owner in ["main", "temp", "aux"] {
        let db = crate::fixtures::global_memory_database("").await;
        db.exec_raw(&format!(
            "ATTACH DATABASE ':memory:' AS aux;
            CREATE TABLE {owner}.items(id INTEGER PRIMARY KEY, code TEXT);
            CREATE UNIQUE INDEX {owner}.collision ON items(code);
            INSERT INTO {owner}.items VALUES(1,'keep');"
        ))
        .await
        .unwrap();
        for other in ["main", "temp", "aux"].into_iter().filter(|s| *s != owner) {
            db.exec_raw(&format!(
                "CREATE TABLE {other}.staging(other_code TEXT);
                CREATE UNIQUE INDEX {other}.collision ON staging(other_code);
                INSERT INTO {other}.staging VALUES('unique');"
            ))
            .await
            .unwrap();
        }
        let mut schema = Schema::new(DatabaseType::SQLite);
        schema
            .alter_table("items", |table| {
                table.drop_column("code");
            })
            .await
            .unwrap();
        assert_eq!(
            db.query_raw_json(&format!("SELECT * FROM {owner}.items"))
                .await
                .unwrap(),
            vec![serde_json::json!({"id":1})]
        );
        for other in ["main", "temp", "aux"].into_iter().filter(|s| *s != owner) {
            assert!(
                db.exec_raw(&format!("INSERT INTO {other}.staging VALUES('unique')"))
                    .await
                    .is_err()
            );
        }
        let distractor_schema = if owner == "temp" { "main" } else { "temp" };
        db.exec_raw(&format!(
            "CREATE TABLE {distractor_schema}.distractor(code TEXT);
            CREATE UNIQUE INDEX {distractor_schema}.idx_items_added_unique ON distractor(code);
            INSERT INTO {distractor_schema}.distractor VALUES('unique');"
        ))
        .await
        .unwrap();
        schema
            .alter_table("items", |table| {
                table
                    .add_column("added", ColumnType::Text)
                    .nullable()
                    .unique();
                table.rename_column("added", "renamed");
                table.drop_column("renamed");
            })
            .await
            .unwrap();
        assert!(
            db.exec_raw("INSERT INTO distractor VALUES('unique')")
                .await
                .is_err()
        );
        Database::reset_global();
    }
}

/// SQLite's schema file recreates what `PRAGMA` metadata leaves out: a
/// generated column, an index's collation, and `AUTOINCREMENT`, which keeps
/// a deleted row's id from coming back. Rebuilt from the pragmas, the table
/// lost the column, the unique index took "alice" beside "Alice", and ids
/// were reused.
#[tokio::test]
async fn write_schema_keeps_what_sqlite_pragmas_leave_out() {
    let _db = crate::fixtures::global_memory_database(
        "CREATE TABLE exported_kinds (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, \
         base INTEGER, doubled INTEGER GENERATED ALWAYS AS (base * 2)); \
         CREATE UNIQUE INDEX exported_kinds_name ON exported_kinds (name COLLATE NOCASE)",
    )
    .await;
    let path = crate::fixtures::TempFile::new("pragmas", "sql");
    SchemaWriter::write_schema(&*path).await.unwrap();
    let script = std::fs::read_to_string(&*path).unwrap();
    let restored = crate::fixtures::memory_database(&script).await;

    restored
        .exec_raw("INSERT INTO exported_kinds (name, base) VALUES ('Alice', 2)")
        .await
        .unwrap();
    let rows = restored
        .query_raw_json("SELECT id, doubled FROM exported_kinds")
        .await
        .unwrap();
    assert_eq!(rows[0]["doubled"], serde_json::json!(4), "{script}");
    assert!(
        restored
            .exec_raw("INSERT INTO exported_kinds (name) VALUES ('alice')")
            .await
            .is_err(),
        "the index lost its collation:\n{script}"
    );

    let first = rows[0]["id"].as_i64().unwrap();
    restored
        .exec_raw("DELETE FROM exported_kinds")
        .await
        .unwrap();
    restored
        .exec_raw("INSERT INTO exported_kinds (name) VALUES ('Bob')")
        .await
        .unwrap();
    let rows = restored
        .query_raw_json("SELECT id FROM exported_kinds")
        .await
        .unwrap();
    assert!(
        rows[0]["id"].as_i64().unwrap() > first,
        "a deleted id came back:\n{script}"
    );
}

/// A recorded migration the migrator no longer registers stops a rollback, a
/// multi-step rollback and a reset instead of being skipped, and the
/// registered one stays applied.
#[tokio::test]
async fn rolling_back_past_an_unregistered_migration_is_an_error() {
    struct Probe;
    #[tideorm::async_trait::async_trait]
    impl Migration for Probe {
        fn version(&self) -> &str {
            "001"
        }
        fn name(&self) -> &str {
            "probe"
        }
        async fn up(&self, _: &mut Schema) -> tideorm::Result<()> {
            Ok(())
        }
        async fn down(&self, _: &mut Schema) -> tideorm::Result<()> {
            Ok(())
        }
    }

    let _db = crate::fixtures::global_memory_database("").await;
    let migrator = Migrator::new().add(Probe);
    let pending = migrator.status().await.unwrap();
    assert!(!pending[0].applied);
    assert_eq!(pending[0].applied_at, None);
    migrator.run().await.unwrap();
    Database::execute("INSERT INTO _migrations (version, name) VALUES ('002', 'missing')")
        .await
        .unwrap();

    let error = migrator.rollback().await.unwrap_err().to_string();
    assert!(
        error.contains("002") && error.contains("not registered"),
        "{error}"
    );
    assert!(migrator.rollback_steps(2).await.is_err());
    assert!(migrator.reset().await.is_err());
    let status = migrator.status().await.unwrap();
    assert!(status[0].applied);
    let applied_at = status[0]
        .applied_at
        .expect("an applied migration says when");
    assert_eq!(
        Some(applied_at),
        migrator
            .applied()
            .await
            .unwrap()
            .into_iter()
            .find(|migration| migration.version == status[0].version)
            .map(|migration| migration.applied_at)
    );
}

/// Creates `teams` and `players`, a key from one to the other, and checks
/// what the scope's connection holds along the way.
struct CreatePlayers;

#[tideorm::async_trait::async_trait]
impl Migration for CreatePlayers {
    fn version(&self) -> &str {
        "001"
    }
    fn name(&self) -> &str {
        "create_players"
    }
    async fn up(&self, schema: &mut Schema) -> tideorm::Result<()> {
        assert_eq!(schema.database_type(), DatabaseType::SQLite);
        assert!(!schema.has_table("teams").await?);
        schema
            .create_table("teams", |t| {
                t.id();
                t.string("name").not_null();
            })
            .await?;
        schema
            .create_table("players", |t| {
                t.id();
                t.foreign_id("team_id")
                    .not_null()
                    .references("teams", "id")
                    .on_delete(ForeignKeyAction::Cascade);
                t.string("handle").not_null();
            })
            .await?;
        // The migration's own transaction sees what it created.
        assert!(schema.has_table("TEAMS").await?);
        assert!(schema.has_column("players", "Handle").await?);
        assert!(!schema.has_column("players", "missing").await?);
        schema
            .create_unique_index("players", "players_handle", &["handle"])
            .await?;
        schema
            .create_index_if_not_exists("players", "players_team", &["team_id"])
            .await?;
        schema
            .create_index_if_not_exists("players", "players_team", &["team_id"])
            .await?;
        schema
            .drop_index_if_exists("players", "never_created")
            .await
    }
    async fn down(&self, schema: &mut Schema) -> tideorm::Result<()> {
        schema.drop_table("players").await?;
        schema.drop_table("teams").await
    }
}

#[tokio::test]
async fn a_migrator_given_a_database_migrates_that_one() {
    use tideorm::migration::{MigrationInfo, Migrator};
    let global = crate::fixtures::global_memory_database("").await;
    let tenant = crate::fixtures::memory_database("").await;
    let migrator = Migrator::new().add(CreatePlayers).database(&tenant);
    assert_eq!(migrator.run().await.unwrap().applied.len(), 1);

    let count = |db: Database, table: &'static str| async move {
        db.query_raw_json(&format!(
            "SELECT count(*) AS n FROM sqlite_master WHERE name = '{table}'"
        ))
        .await
        .unwrap()[0]["n"]
            .clone()
    };
    assert_eq!(count(tenant.clone(), "players").await, 1);
    assert_eq!(count(global.clone(), "players").await, 0);
    assert_eq!(count(global.clone(), "_migrations").await, 0);

    // The key is enforced, and cascades.
    tenant
        .exec_raw("INSERT INTO teams (id, name) VALUES (1, 'reds')")
        .await
        .unwrap();
    tenant
        .exec_raw("INSERT INTO players (team_id, handle) VALUES (1, 'ann')")
        .await
        .unwrap();
    assert!(
        tenant
            .exec_raw("INSERT INTO players (team_id, handle) VALUES (9, 'bob')")
            .await
            .is_err()
    );
    assert!(
        tenant
            .exec_raw("INSERT INTO players (team_id, handle) VALUES (1, 'ann')")
            .await
            .is_err(),
        "the unique index holds"
    );
    tenant.exec_raw("DELETE FROM teams").await.unwrap();
    assert_eq!(count_rows(&tenant, "players").await, 0);

    let applied = migrator.applied().await.unwrap();
    assert_eq!(applied.len(), 1);
    assert_eq!(
        (applied[0].version.as_str(), applied[0].name.as_str()),
        ("001", "create_players")
    );
    assert!(migrator.unregistered().await.unwrap().is_empty());
    tenant
        .exec_raw("INSERT INTO _migrations (version, name) VALUES ('002', 'elsewhere')")
        .await
        .unwrap();
    assert_eq!(
        migrator.unregistered().await.unwrap(),
        [MigrationInfo {
            version: "002".to_string(),
            name: "elsewhere".to_string(),
        }]
    );
    assert_eq!(migrator.applied().await.unwrap().len(), 2);
    assert!(migrator.reset().await.is_err());
    Database::reset_global();
}

async fn count_rows(db: &Database, table: &str) -> i64 {
    db.query_raw_json(&format!("SELECT count(*) AS n FROM {table}"))
        .await
        .unwrap()[0]["n"]
        .as_i64()
        .unwrap()
}

#[tokio::test]
async fn sqlite_adds_a_column_with_its_foreign_key_and_refuses_the_rest() {
    use tideorm::config::DatabaseType;
    use tideorm::migration::Schema;
    let db = crate::fixtures::global_memory_database(
        "CREATE TABLE crews(id INTEGER PRIMARY KEY); \
         CREATE TABLE sailors(id INTEGER PRIMARY KEY, name TEXT DEFAULT 'x'); \
         INSERT INTO crews VALUES (1); INSERT INTO sailors (id) VALUES (1)",
    )
    .await;
    Schema::new(DatabaseType::SQLite)
        .alter_table("sailors", |t| {
            t.foreign_id("crew_id").references("crews", "id");
            t.add_index(&["crew_id"]);
        })
        .await
        .unwrap();
    db.exec_raw("UPDATE sailors SET crew_id = 1").await.unwrap();
    assert!(db.exec_raw("UPDATE sailors SET crew_id = 2").await.is_err());

    // What SQLite cannot do fails before anything runs: `note` stays out.
    let refusals: [fn(&mut tideorm::migration::AlterTableBuilder); 3] = [
        |t| {
            t.add_foreign_key(&["crew_id"], "crews", &["id"]);
        },
        |t| {
            t.drop_foreign_key("fk_sailors_crew_id");
        },
        |t| {
            t.alter_column("name").drop_default();
        },
    ];
    for refusal in refusals {
        let error = Schema::new(DatabaseType::SQLite)
            .alter_table("sailors", |t| {
                t.text("note");
                refusal(t);
            })
            .await
            .unwrap_err();
        assert!(
            matches!(error, Error::BackendNotSupported { .. }),
            "{error}"
        );
    }
    let schema = Schema::new(DatabaseType::SQLite);
    assert!(schema.has_column("sailors", "crew_id").await.unwrap());
    assert!(!schema.has_column("sailors", "note").await.unwrap());
    Database::reset_global();
}

/// `Additive` adds the column a table lacks and keeps its rows; `Recreate`
/// drops the table and creates it afresh.
#[tokio::test]
async fn sync_modes_add_to_or_recreate_a_table() {
    use tideorm::sync::{ColumnDef, ModelSchema, SyncMode, SyncRegistry, sync_database_with};
    let db = crate::fixtures::memory_database(
        "CREATE TABLE sync_modes(id INTEGER PRIMARY KEY); INSERT INTO sync_modes VALUES (1)",
    )
    .await;
    SyncRegistry::clear();
    SyncRegistry::register_schema(
        ModelSchema::new("sync_modes")
            .column(ColumnDef::new("id", ColumnType::BigInteger).primary_key())
            .column(ColumnDef::new("label", ColumnType::Text)),
    );
    sync_database_with(&db, SyncMode::Additive).await.unwrap();
    db.exec_raw("UPDATE sync_modes SET label = 'kept'")
        .await
        .unwrap();
    assert_eq!(count_rows(&db, "sync_modes").await, 1);

    sync_database_with(&db, SyncMode::Recreate).await.unwrap();
    assert_eq!(count_rows(&db, "sync_modes").await, 0);
    db.exec_raw("INSERT INTO sync_modes (id, label) VALUES (2, 'new')")
        .await
        .unwrap();
    SyncRegistry::clear();
}

/// The export reads the database it is given, with no global one set.
#[tokio::test]
async fn schema_export_reads_the_database_it_is_given() {
    use tideorm::schema::SchemaWriter;
    Database::reset_global();
    let db = crate::fixtures::memory_database(
        "CREATE TABLE exported_alone(id INTEGER PRIMARY KEY, note TEXT NOT NULL)",
    )
    .await;
    let sql = SchemaWriter::schema_sql(&db).await.unwrap();
    assert!(sql.contains("exported_alone"), "{sql}");
    let path = crate::fixtures::TempFile::new("schema-for", "sql");
    SchemaWriter::write_schema_for(&db, &*path).await.unwrap();
    assert_eq!(std::fs::read_to_string(&*path).unwrap(), sql);
    // The shorthand reads the global database, and there is none.
    assert!(SchemaWriter::write_schema(&*path).await.is_err());
}

/// `add_model` renders a model's table as schema sync would create it, so
/// the script creates a table the model reads and writes.
#[tokio::test]
async fn a_schema_generator_renders_a_models_table() {
    use crate::fixtures::MoneyRow;
    use rust_decimal::Decimal;
    use tideorm::config::DatabaseType;
    use tideorm::schema::SchemaGenerator;
    let sql = SchemaGenerator::new(DatabaseType::SQLite)
        .add_model::<MoneyRow>()
        .generate();
    let _db = crate::fixtures::global_memory_database(&sql).await;
    MoneyRow {
        id: 1,
        amount: Some(Decimal::new(1250, 2)),
        marker: 7,
    }
    .save()
    .await
    .unwrap();
    let row = MoneyRow::find(1).await.unwrap().unwrap();
    assert_eq!(
        (row.amount, row.marker),
        (Some(Decimal::new(1250, 2)), 7),
        "{sql}"
    );
    Database::reset_global();
}

/// A column of a mixed expression index is not unique by itself, and the
/// schema file creates a view before the ones reading it.
#[tokio::test]
async fn expression_indexes_and_views_of_views() {
    use tideorm::schema::SchemaWriter;
    let db = crate::fixtures::memory_database(
        "CREATE TABLE mixed (a TEXT, b TEXT); \
         CREATE UNIQUE INDEX mixed_key ON mixed (a, lower(b)); \
         CREATE VIEW z_base AS SELECT a FROM mixed; \
         CREATE VIEW a_report AS SELECT a FROM z_base",
    )
    .await;
    let columns = db.catalog().columns("mixed").await.unwrap();
    assert!(columns.iter().all(|column| !column.unique), "{columns:?}");

    let sql = SchemaWriter::schema_sql(&db).await.unwrap();
    assert!(sql.find("VIEW z_base") < sql.find("VIEW a_report"), "{sql}");
}
