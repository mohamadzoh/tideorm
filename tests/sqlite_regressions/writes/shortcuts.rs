//! `find_many`, `replicate`, `increment`/`decrement`, callbacks silenced
//! with `without_callbacks`, and work a callback defers with `after_commit`.

use crate::fixtures::memory_database;
use std::sync::{Arc, Mutex};
use tideorm::prelude::*;

#[tideorm::model(table = "shortcut_counters", soft_delete)]
struct Counter {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    name: String,
    hits: i64,
    score: f64,
    #[tideorm(has_many = "Mark", foreign_key = "counter_id")]
    marks: HasMany<Mark>,
    updated_at: DateTime<Utc>,
    deleted_at: Option<DateTime<Utc>>,
}

#[tideorm::model(table = "shortcut_marks")]
struct Mark {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    counter_id: i64,
}

#[tideorm::model(table = "shortcut_pairs")]
struct Pair {
    #[tideorm(primary_key)]
    left: i64,
    #[tideorm(primary_key)]
    right: String,
    label: String,
}

async fn counters() -> Database {
    memory_database(
        "CREATE TABLE shortcut_counters(id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, \
             hits INTEGER NOT NULL, score REAL NOT NULL, updated_at TEXT NOT NULL, deleted_at TEXT);
         INSERT INTO shortcut_counters VALUES
             (1, 'a', 0, 0.5, '2024-01-01T00:00:00+00:00', NULL),
             (2, 'b', 5, 0, '2024-01-01T00:00:00+00:00', NULL),
             (3, 'c', 9, 0, '2024-01-01T00:00:00+00:00', '2024-02-01T00:00:00+00:00');
         CREATE TABLE shortcut_marks(id INTEGER PRIMARY KEY AUTOINCREMENT, counter_id INTEGER NOT NULL);
         INSERT INTO shortcut_marks VALUES (1, 1), (2, 1);
         CREATE TABLE shortcut_pairs(left INTEGER NOT NULL, right TEXT NOT NULL, label TEXT NOT NULL, \
             PRIMARY KEY (left, right));
         INSERT INTO shortcut_pairs VALUES (1, 'x', 'one-x'), (1, 'y', 'one-y'), (2, 'x', 'two-x')",
    )
    .await
}

#[tokio::test]
async fn find_many_returns_rows_in_the_order_asked() {
    let db = counters().await;
    let ids = |rows: Vec<Counter>| rows.into_iter().map(|row| row.id).collect::<Vec<_>>();
    let found = db
        .scope(Counter::find_many(vec![2, 99, 1, 2]))
        .await
        .unwrap();
    assert_eq!(
        ids(found),
        [2, 1],
        "a missing id is skipped, a repeated one read once"
    );
    let trashed = db.scope(Counter::find_many(vec![3])).await.unwrap();
    assert!(
        trashed.is_empty(),
        "find_many reads live rows, as find does"
    );
    assert!(
        db.scope(Counter::find_many(Vec::new()))
            .await
            .unwrap()
            .is_empty()
    );

    let pairs = db
        .scope(Pair::find_many(vec![
            (2, "x".to_string()),
            (1, "y".to_string()),
            (1, "z".to_string()),
        ]))
        .await
        .unwrap();
    let labels: Vec<&str> = pairs.iter().map(|pair| pair.label.as_str()).collect();
    assert_eq!(labels, ["two-x", "one-y"]);
}

#[tokio::test]
async fn a_replica_is_created_as_a_new_row_without_the_original_s_relations() {
    let db = counters().await;
    let original = db
        .scope(
            Counter::query()
                .where_eq(Counter::ID, 1)
                .with(Counter::MARKS)
                .first(),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(original.marks.get_cached().map(<[Mark]>::len), Some(2));
    let mut replica = original.replicate();
    assert_eq!(replica.id, 0);
    assert!(
        !replica.marks.is_loaded(),
        "the replica holds none of the original's rows"
    );
    replica.name = "a copy".into();
    let replica = db.scope(replica.save()).await.unwrap();
    assert!(replica.id > 3);
    assert_eq!((replica.hits, replica.score), (0, 0.5));
    assert!(db.scope(replica.marks.load()).await.unwrap().is_empty());
    let original = db.scope(Counter::find(1)).await.unwrap().unwrap();
    assert_eq!(original.name, "a");

    // A key the model does not generate stays as it is.
    let pair = db
        .scope(Pair::find((1, "x".to_string())))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (pair.replicate().left, pair.replicate().right),
        (1, "x".into())
    );
}

#[tokio::test]
async fn increment_adds_in_the_database_and_reads_the_row_back() {
    let db = counters().await;
    let stale = db.scope(Counter::find(2)).await.unwrap().unwrap();
    db.exec_raw("UPDATE shortcut_counters SET hits = 7 WHERE id = 2")
        .await
        .unwrap();
    let bumped = db.scope(stale.increment(Counter::HITS, 3)).await.unwrap();
    assert_eq!(
        bumped.hits, 10,
        "the stored 7, not the stale copy's 5, is added to"
    );
    assert!(bumped.updated_at > stale.updated_at, "updated_at moves");
    let lowered = db.scope(bumped.decrement("hits", 4)).await.unwrap();
    assert_eq!(lowered.hits, 6);
    let scored = db
        .scope(lowered.increment(Counter::SCORE, 0.25))
        .await
        .unwrap();
    assert_eq!(scored.score, 0.25);

    // A trashed row moves too, as reload() reads it.
    let trashed = db
        .scope(
            Counter::query()
                .only_trashed()
                .where_eq(Counter::ID, 3)
                .first(),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        db.scope(trashed.increment(Counter::HITS, 1))
            .await
            .unwrap()
            .hits,
        10
    );

    let gone = Counter {
        id: 404,
        ..Default::default()
    };
    let error = db
        .scope(gone.increment(Counter::HITS, 1))
        .await
        .unwrap_err();
    assert!(matches!(error, Error::NotFound { .. }), "{error}");
    let unknown = db.scope(stale.increment("no_such_column", 1)).await;
    assert!(unknown.is_err());
}

#[tokio::test]
async fn find_many_reads_ids_past_one_query_in_the_order_asked() {
    let db = counters().await;
    db.exec_raw(
        "WITH RECURSIVE n(x) AS (SELECT 10 UNION ALL SELECT x + 1 FROM n WHERE x < 6009) \
         INSERT INTO shortcut_counters (id, name, hits, score, updated_at) \
         SELECT x, 'n', 0, 0, '2024-01-01T00:00:00+00:00' FROM n",
    )
    .await
    .unwrap();
    // 6,000 ids take two queries; the rows still come back as asked.
    let asked: Vec<i64> = (10..=6009).rev().collect();
    let found = db.scope(Counter::find_many(asked.clone())).await.unwrap();
    let ids: Vec<i64> = found.iter().map(|row| row.id).collect();
    assert_eq!(ids, asked);
}

#[tideorm::model(table = "shortcut_shelves", soft_delete)]
struct Shelf {
    #[tideorm(primary_key)]
    code: String,
    #[tideorm(has_many = "ShelfBook", foreign_key = "shelf_code", local_key = "code")]
    books: HasMany<ShelfBook>,
    deleted_at: Option<DateTime<Utc>>,
}

#[tideorm::model(table = "shortcut_shelf_books")]
struct ShelfBook {
    #[tideorm(primary_key)]
    id: i64,
    shelf_code: String,
}

#[tokio::test]
async fn a_replica_with_a_copied_key_holds_none_of_the_original_s_rows() {
    let db = memory_database(
        "CREATE TABLE shortcut_shelves(code TEXT PRIMARY KEY, deleted_at TEXT);
         INSERT INTO shortcut_shelves VALUES ('a', NULL), ('gone', '2024-01-01T00:00:00+00:00');
         CREATE TABLE shortcut_shelf_books(id INTEGER PRIMARY KEY, shelf_code TEXT NOT NULL);
         INSERT INTO shortcut_shelf_books VALUES (1, 'a')",
    )
    .await;
    let shelf = db
        .scope(Shelf::query().with(Shelf::BOOKS).first())
        .await
        .unwrap()
        .unwrap();
    assert!(shelf.books.is_loaded());
    let replica = shelf.replicate();
    assert_eq!(replica.code, "a", "a key the model sets is copied");
    assert!(
        !replica.books.is_loaded(),
        "the same key, and still none of the original's rows"
    );

    // A trashed original's replica is created live.
    let gone = db
        .scope(Shelf::query().only_trashed().first())
        .await
        .unwrap()
        .unwrap();
    let mut replica = gone.replicate();
    assert_eq!(replica.deleted_at, None);
    replica.code = "back".into();
    db.scope(Shelf::create(replica)).await.unwrap();
    assert!(
        db.scope(Shelf::find("back".to_string()))
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn increment_refuses_a_key_column() {
    let db = counters().await;
    let counter = db.scope(Counter::find(2)).await.unwrap().unwrap();
    let error = db
        .scope(counter.increment(Counter::ID, 1))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("primary key"), "{error}");
    let unchanged = db.scope(Counter::find(2)).await.unwrap();
    assert!(unchanged.is_some(), "the row keeps its key");
}

thread_local! {
    static SAVED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Sent once the row's transaction commits.
fn outbox() -> &'static Mutex<Vec<String>> {
    static OUTBOX: Mutex<Vec<String>> = Mutex::new(Vec::new());
    &OUTBOX
}

#[tideorm::model(table = "shortcut_mail")]
struct Mail {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    recipient: String,
}

impl Callbacks for Mail {
    fn before_save(&mut self) -> tideorm::Result<()> {
        SAVED.with(|saved| saved.borrow_mut().push(self.recipient.clone()));
        self.recipient = self.recipient.to_lowercase();
        Ok(())
    }

    fn after_create(&self) -> tideorm::Result<()> {
        let recipient = self.recipient.clone();
        after_commit(move || outbox().lock().unwrap().push(recipient));
        Ok(())
    }
}

fn mail(recipient: &str) -> Mail {
    Mail {
        id: 0,
        recipient: recipient.into(),
    }
}

fn sent() -> Vec<String> {
    std::mem::take(&mut *outbox().lock().unwrap())
}

#[tokio::test]
async fn without_callbacks_silences_the_hooks_of_every_write_it_awaits() {
    let db = memory_database(
        "CREATE TABLE shortcut_mail(id INTEGER PRIMARY KEY AUTOINCREMENT, recipient TEXT NOT NULL)",
    )
    .await;
    SAVED.with(|saved| saved.borrow_mut().clear());
    sent();
    let loud = db
        .scope(Mail::create(mail("Ada@Example.com")))
        .await
        .unwrap();
    assert_eq!(loud.recipient, "ada@example.com");
    let quiet = without_callbacks(db.scope(async {
        let first = Mail::create(mail("Grace@Example.com")).await?;
        tokio::task::yield_now().await;
        Mail::create(mail("Edsger@Example.com")).await?;
        Ok(first)
    }))
    .await
    .unwrap();
    assert_eq!(quiet.recipient, "Grace@Example.com");
    assert_eq!(
        SAVED.with(|saved| saved.borrow().clone()),
        ["Ada@Example.com"]
    );
    assert_eq!(
        sent(),
        ["ada@example.com"],
        "no hook outside a transaction waits"
    );

    // Callbacks run again once the silenced future is done.
    db.scope(Mail::create(mail("Barbara@Example.com")))
        .await
        .unwrap();
    assert_eq!(sent(), ["barbara@example.com"]);
}

#[tokio::test]
async fn after_commit_waits_for_the_outermost_commit_and_drops_with_a_rollback() {
    let db = memory_database(
        "CREATE TABLE shortcut_mail(id INTEGER PRIMARY KEY AUTOINCREMENT, recipient TEXT NOT NULL)",
    )
    .await;
    sent();

    db.transaction(async |_| {
        Mail::create(mail("ada")).await?;
        assert!(sent().is_empty(), "nothing is sent before the commit");
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(sent(), ["ada"]);

    let rolled_back: tideorm::Result<()> = db
        .transaction(async |_| {
            Mail::create(mail("grace")).await?;
            Err(Error::query("roll back"))
        })
        .await;
    assert!(rolled_back.is_err());
    assert!(sent().is_empty(), "a rolled-back create sends nothing");

    // A savepoint hands its hooks to the transaction around it; one that
    // rolls back drops its own, and the outer commit runs the rest in order.
    let order = Arc::new(Mutex::new(Vec::new()));
    let seen = order.clone();
    let handle = db.clone();
    db.transaction(async move |_| {
        Mail::create(mail("outer")).await?;
        handle
            .transaction(async |_| {
                Mail::create(mail("kept")).await?;
                Ok(())
            })
            .await?;
        let dropped: tideorm::Result<()> = handle
            .transaction(async |_| {
                Mail::create(mail("dropped")).await?;
                Err(Error::query("roll the savepoint back"))
            })
            .await;
        assert!(dropped.is_err());
        assert!(sent().is_empty(), "a savepoint's commit sends nothing yet");
        after_commit(move || seen.lock().unwrap().push("last"));
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(sent(), ["outer", "kept"]);
    assert_eq!(*order.lock().unwrap(), ["last"]);

    // An outer rollback drops what a committed savepoint handed on.
    let handle = db.clone();
    let _: tideorm::Result<()> = db
        .transaction(async move |_| {
            handle
                .transaction(async |_| {
                    Mail::create(mail("inner")).await?;
                    Ok(())
                })
                .await?;
            Err(Error::query("roll everything back"))
        })
        .await;
    assert!(sent().is_empty());
}

/// A hook that panics after the commit does not lose the hooks queued after
/// it: they all run, and the panic reaches the caller once they have.
#[tokio::test]
async fn a_panicking_after_commit_hook_runs_the_rest_first() {
    use futures_util::FutureExt;
    let db = memory_database("CREATE TABLE shortcut_panics(id INTEGER PRIMARY KEY)").await;
    let ran = Arc::new(Mutex::new(Vec::new()));
    let (first, last) = (ran.clone(), ran.clone());
    let outcome = std::panic::AssertUnwindSafe(db.transaction(async move |_| {
        after_commit(move || first.lock().unwrap().push("first"));
        after_commit(|| panic!("the hook failed"));
        after_commit(move || last.lock().unwrap().push("last"));
        Ok(())
    }))
    .catch_unwind()
    .await;
    assert!(outcome.is_err(), "the panic reaches the caller");
    assert_eq!(*ran.lock().unwrap(), ["first", "last"]);
}
