//! Dirty-tracking baselines are kept per async task: two tasks editing one
//! row side by side each compare with the copy they read or wrote, and
//! `update()` writes the columns that differ from the current task's own.

use crate::fixtures::{close, close_global, global_memory_database, memory_database};
use tideorm::prelude::*;
use tokio::sync::oneshot;

#[tideorm::model(table = "tracked_users")]
struct TrackedUser {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    name: String,
    active: bool,
}

const USERS: &str = "CREATE TABLE tracked_users(id INTEGER PRIMARY KEY AUTOINCREMENT, \
     name TEXT NOT NULL, active BOOLEAN NOT NULL); \
     INSERT INTO tracked_users VALUES(1, 'Alice', 1)";

async fn alice() -> TrackedUser {
    TrackedUser::find(1).await.unwrap().unwrap()
}

fn original_name(model: &TrackedUser) -> Option<Option<DbValue>> {
    model.original_value("name").unwrap()
}

fn was(name: &str) -> Option<Option<DbValue>> {
    Some(Some(DbValue::from(name)))
}

/// Two requests edit one row at once: the second one's `update()` and
/// `update_all()` leave the first comparing with the row it read. The
/// baselines were one process-wide store keyed by the row, so the second
/// task's write became the first task's baseline too.
#[tokio::test]
async fn concurrent_tasks_keep_their_own_baselines() {
    let db = global_memory_database(USERS).await;
    let (loaded, first_loaded) = oneshot::channel();
    let (written, second_written) = oneshot::channel();

    let first = tokio::spawn(async move {
        let mut user = alice().await;
        loaded.send(()).unwrap();
        second_written.await.unwrap();
        user.active = false;
        (user.changed_fields().unwrap(), original_name(&user))
    });
    let second = tokio::spawn(async move {
        first_loaded.await.unwrap();
        let mut user = alice().await;
        user.name = "Bob".into();
        let user = user.update().await.unwrap();
        assert_eq!(user.changed_fields().unwrap(), Some(Vec::new()));
        TrackedUser::query()
            .where_eq(TrackedUser::columns.id, 1)
            .update_all()
            .set(TrackedUser::columns.name, "Carol")
            .execute()
            .await
            .unwrap();
        written.send(()).unwrap();
        original_name(&user)
    });

    let (changed, first_original) = first.await.unwrap();
    assert_eq!(changed, Some(vec!["active"]));
    assert_eq!(first_original, was("Alice"));
    // `update_all()` forgot the writing task's own baselines.
    assert_eq!(second.await.unwrap(), None);
    close_global(&db).await;
}

/// Code that did not read the row itself, here the test body outside any
/// task, compares with the latest baseline any task left.
#[tokio::test]
async fn a_model_read_elsewhere_compares_with_the_latest_baseline() {
    let db = global_memory_database(USERS).await;
    let user = tokio::spawn(alice()).await.unwrap();
    assert_eq!(original_name(&user), was("Alice"));

    tokio::spawn(async {
        let mut bob = alice().await;
        bob.name = "Bob".into();
        bob.update().await.unwrap();
    })
    .await
    .unwrap();
    assert_eq!(original_name(&user), was("Bob"));
    close_global(&db).await;
}

/// A rolled-back write in a task gives back the task's own baseline and the
/// shared one.
#[tokio::test]
async fn a_rollback_in_a_task_restores_its_baselines() {
    let db = global_memory_database(USERS).await;
    let tx_db = db.clone();
    let user = tokio::spawn(async move {
        let user = alice().await;
        let outcome = tx_db
            .transaction(async |_| {
                let mut bob = alice().await;
                bob.name = "Bob".into();
                assert_eq!(original_name(&bob.update().await?), was("Bob"));
                Err::<(), _>(Error::query("roll back"))
            })
            .await;
        assert!(outcome.is_err());
        assert_eq!(original_name(&user), was("Alice"));
        user
    })
    .await
    .unwrap();
    // Outside the task, the shared baseline is back to the row as well.
    assert_eq!(original_name(&user), was("Alice"));
    close_global(&db).await;
}

#[tideorm::model(table = "counted_users")]
struct CountedUser {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    name: String,
    email: Option<String>,
    saves: i64,
}

impl Callbacks for CountedUser {
    fn before_save(&mut self) -> tideorm::Result<()> {
        self.saves += 1;
        Ok(())
    }
}

/// `tracked_users`, with `update_count` counting the UPDATEs that reach it.
const COUNTED: &str = "CREATE TABLE update_count(n INTEGER NOT NULL);      INSERT INTO update_count VALUES(0);      CREATE TRIGGER counted AFTER UPDATE ON tracked_users      BEGIN UPDATE update_count SET n = n + 1; END";

async fn updates_sent(db: &Database) -> i64 {
    let rows = db
        .query_raw_json("SELECT n FROM update_count")
        .await
        .unwrap();
    rows[0]["n"].as_i64().unwrap()
}

async fn stored(db: &Database) -> (String, bool) {
    let rows = db
        .query_raw_json("SELECT name, active + 0 AS active FROM tracked_users WHERE id = 1")
        .await
        .unwrap();
    let row = &rows[0];
    (
        row["name"].as_str().unwrap().to_owned(),
        row["active"].as_i64().unwrap() != 0,
    )
}

/// A column another writer changed after the row was read keeps its value:
/// the update writes only the column this copy changed.
#[tokio::test]
async fn update_leaves_columns_it_did_not_change() {
    let db = global_memory_database(&format!("{USERS}; {COUNTED}")).await;
    let mut user = alice().await;
    db.exec_raw("UPDATE tracked_users SET active = 0")
        .await
        .unwrap();
    user.name = "Bob".into();
    let user = user.update().await.unwrap();
    assert_eq!((user.name.as_str(), user.active), ("Bob", false));
    assert_eq!(stored(&db).await, ("Bob".into(), false));
    close_global(&db).await;
}

/// `forget_baseline()` makes the next update write every column, the other
/// writer's change included.
#[tokio::test]
async fn a_forgotten_baseline_writes_every_column() {
    let db = global_memory_database(USERS).await;
    let mut user = alice().await;
    db.exec_raw("UPDATE tracked_users SET active = 0")
        .await
        .unwrap();
    user.name = "Bob".into();
    user.forget_baseline();
    assert_eq!(user.changed_fields().unwrap(), None);
    user.update().await.unwrap();
    assert_eq!(stored(&db).await, ("Bob".into(), true));
    close_global(&db).await;
}

/// With nothing changed no UPDATE is sent; the model comes back as the row
/// is stored.
#[tokio::test]
async fn an_unchanged_model_sends_no_update() {
    let db = global_memory_database(&format!("{USERS}; {COUNTED}")).await;
    let user = alice().await;
    db.exec_raw("UPDATE tracked_users SET name = 'Carol'")
        .await
        .unwrap();
    let before = updates_sent(&db).await;
    let user = user.update().await.unwrap();
    assert_eq!(updates_sent(&db).await, before);
    assert_eq!(user.name, "Carol");
    close_global(&db).await;
}

/// A model whose row the current task has no baseline of writes every
/// column: one built by hand, and one another task read, whose baseline may
/// predate a change this task never saw.
#[tokio::test]
async fn a_model_without_its_own_baseline_writes_every_column() {
    let db = global_memory_database(USERS).await;
    db.exec_raw("UPDATE tracked_users SET active = 0")
        .await
        .unwrap();
    let built = TrackedUser {
        id: 1,
        name: "Bob".into(),
        active: true,
    };
    built.update().await.unwrap();
    assert_eq!(stored(&db).await, ("Bob".into(), true));

    let read = tokio::spawn(alice()).await.unwrap();
    db.exec_raw("UPDATE tracked_users SET active = 0")
        .await
        .unwrap();
    tokio::spawn(async move {
        let mut user = read;
        user.name = "Carol".into();
        user.update().await.unwrap();
    })
    .await
    .unwrap();
    assert_eq!(stored(&db).await, ("Carol".into(), true));
    close_global(&db).await;
}

/// A row read from one database and updated in another is written whole: the
/// baseline of the first says nothing about the row the second holds.
#[tokio::test]
async fn an_update_in_another_database_writes_every_column() {
    let db = global_memory_database(USERS).await;
    let other = memory_database(&USERS.replace("'Alice', 1", "'Old', 0")).await;
    let user = alice().await;
    let copied = other.scope(user.clone().update()).await.unwrap();
    assert_eq!((copied.name.as_str(), copied.active), ("Alice", true));
    assert_eq!(stored(&other).await, ("Alice".into(), true));

    // Now that this task wrote the row there too, only changes are.
    other
        .exec_raw("UPDATE tracked_users SET active = 0")
        .await
        .unwrap();
    let mut user = copied;
    user.name = "Bob".into();
    other.scope(user.update()).await.unwrap();
    assert_eq!(stored(&other).await, ("Bob".into(), false));
    assert_eq!(stored(&db).await, ("Alice".into(), true));
    close(&other).await;
    close_global(&db).await;
}

/// A rolled-back update gives the baseline back, so updating the same copy
/// again writes its change.
#[tokio::test]
async fn an_update_rolled_back_is_written_again() {
    let db = global_memory_database(USERS).await;
    let mut bob = alice().await;
    bob.name = "Bob".into();
    let outcome = db
        .transaction(async |_| {
            bob.clone().update().await?;
            Err::<(), _>(Error::query("roll back"))
        })
        .await;
    assert!(outcome.is_err());
    assert_eq!(stored(&db).await, ("Alice".into(), true));
    bob.update().await.unwrap();
    assert_eq!(stored(&db).await, ("Bob".into(), true));
    close_global(&db).await;
}

/// The changed columns are read after the callbacks: a field only
/// `before_save` changed is written, and so is one set to `None`.
#[tokio::test]
async fn callback_changes_and_cleared_fields_are_written() {
    let db = global_memory_database(
        "CREATE TABLE counted_users(id INTEGER PRIMARY KEY AUTOINCREMENT,          name TEXT NOT NULL, email TEXT, saves INTEGER NOT NULL);          INSERT INTO counted_users VALUES(1, 'Alice', 'alice@example.com', 0)",
    )
    .await;
    let user = CountedUser::find(1).await.unwrap().unwrap();
    let mut user = user.update().await.unwrap();
    user.email = None;
    user.update().await.unwrap();
    let rows = db
        .query_raw_json("SELECT email, saves FROM counted_users")
        .await
        .unwrap();
    assert_eq!(rows[0]["email"], serde_json::Value::Null);
    assert_eq!(rows[0]["saves"], 2);
    close_global(&db).await;
}

#[tideorm::model(table = "trashed_users", soft_delete)]
struct TrashedUser {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    name: String,
    deleted_at: Option<DateTime<Utc>>,
}

/// `restore()` clears the stamp even when its copy was read before another
/// task deleted the row, so the copy's own baseline holds no stamp either.
#[tokio::test]
async fn restore_writes_its_cleared_stamp() {
    let db = global_memory_database(
        "CREATE TABLE trashed_users(id INTEGER PRIMARY KEY AUTOINCREMENT, \
         name TEXT NOT NULL, deleted_at TEXT); \
         INSERT INTO trashed_users(id, name) VALUES(1, 'Alice')",
    )
    .await;
    tokio::spawn(async {
        let user = TrashedUser::find(1).await.unwrap().unwrap();
        tokio::spawn(async {
            let user = TrashedUser::find(1).await.unwrap().unwrap();
            user.delete().await.unwrap();
        })
        .await
        .unwrap();
        user.restore().await.unwrap();
    })
    .await
    .unwrap();
    let rows = db
        .query_raw_json("SELECT deleted_at FROM trashed_users")
        .await
        .unwrap();
    assert_eq!(rows[0]["deleted_at"], serde_json::Value::Null);
    close_global(&db).await;
}

/// `restore()` writes the cleared stamp and leaves the columns this copy did
/// not change as another writer stored them.
#[tokio::test]
async fn restore_leaves_the_other_columns_alone() {
    let db = global_memory_database(
        "CREATE TABLE trashed_users(id INTEGER PRIMARY KEY AUTOINCREMENT, \
         name TEXT NOT NULL, deleted_at TEXT); \
         INSERT INTO trashed_users VALUES(1, 'Alice', '2026-01-01T00:00:00+00:00'), \
             (2, 'Bob', NULL)",
    )
    .await;
    // The first copy was read trashed, the second live and trashed since.
    let trashed = TrashedUser::query().with_trashed().find(1).await.unwrap();
    let live = TrashedUser::find(2).await.unwrap();
    db.exec_raw(
        "UPDATE trashed_users SET name = 'Renamed', deleted_at = '2026-01-02T00:00:00+00:00'",
    )
    .await
    .unwrap();
    for user in [trashed.unwrap(), live.unwrap()] {
        let user = user.restore().await.unwrap();
        assert_eq!((user.name.as_str(), user.deleted_at), ("Renamed", None));
        assert_eq!(user.changed_fields().unwrap(), Some(Vec::new()));
    }
    close_global(&db).await;
}

/// An update with nothing to write leaves the cached reads alone; one that
/// writes drops them.
#[tokio::test]
async fn only_an_update_that_writes_drops_cached_reads() {
    let db = global_memory_database(USERS).await;
    let cache = crate::fixtures::global_cache();
    let cached = || {
        TrackedUser::query()
            .cache(std::time::Duration::from_secs(60))
            .get()
    };
    let mut user = cached().await.unwrap().remove(0);
    let hits = cache.stats().hits;
    let unchanged = user.clone().update().await.unwrap();
    cached().await.unwrap();
    assert_eq!(cache.stats().hits, hits + 1);

    user = unchanged;
    user.name = "Bob".into();
    user.update().await.unwrap();
    assert_eq!(cached().await.unwrap()[0].name, "Bob");
    assert_eq!(cache.stats().hits, hits + 1);
    drop(cache);
    close_global(&db).await;
}

/// A read of more rows than the baseline store holds remembers only its last
/// rows: the earlier ones keep no baseline, not even one an earlier read
/// left, which this read made stale.
#[tokio::test]
async fn a_read_larger_than_the_baseline_store_keeps_its_last_rows() {
    let db = global_memory_database(
        "CREATE TABLE tracked_users(id INTEGER PRIMARY KEY AUTOINCREMENT, \
         name TEXT NOT NULL, active BOOLEAN NOT NULL); \
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 25000) \
         INSERT INTO tracked_users SELECT i, 'user', 1 FROM n",
    )
    .await;
    TrackedUser::find(1).await.unwrap().unwrap();
    db.exec_raw("UPDATE tracked_users SET name = 'renamed' WHERE id = 1")
        .await
        .unwrap();
    let users = TrackedUser::query()
        .order_asc(TrackedUser::columns.id)
        .get()
        .await
        .unwrap();
    assert_eq!(users[0].name, "renamed");
    assert_eq!(users[0].changed_fields().unwrap(), None);
    assert_eq!(users[24_999].changed_fields().unwrap(), Some(Vec::new()));
    close_global(&db).await;
}
