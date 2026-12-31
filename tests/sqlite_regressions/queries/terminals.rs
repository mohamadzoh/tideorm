//! The row terminals that read a row at a time, exactly one row or a page
//! without a count, and the ones that find a row or create it.

use crate::fixtures::memory_database;
use futures_util::StreamExt;
use tideorm::prelude::*;

#[tideorm::model(table = "terminal_tasks", soft_delete)]
struct Task {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    title: String,
    status: String,
    deleted_at: Option<DateTime<Utc>>,
}

#[tideorm::model(table = "terminal_tags")]
#[unique_index("name")]
struct Tag {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    name: String,
    uses: i64,
}

/// Five live tasks and a trashed one, which no read returns.
async fn tasks_database() -> Database {
    memory_database(
        "CREATE TABLE terminal_tasks(id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL, \
             status TEXT NOT NULL, deleted_at TEXT);
         INSERT INTO terminal_tasks VALUES
             (1, 'a', 'open', NULL), (2, 'b', 'done', NULL), (3, 'c', 'open', NULL),
             (4, 'd', 'open', '2024-01-01 00:00:00'), (5, 'e', 'open', NULL), (6, 'f', 'done', NULL);
         CREATE TABLE terminal_tags(id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL UNIQUE, \
             uses INTEGER NOT NULL);
         INSERT INTO terminal_tags VALUES (1, 'rust', 1)",
    )
    .await
}

#[tokio::test]
async fn a_stream_reads_every_live_row_once_in_key_order() {
    let db = tasks_database().await;
    let mut tasks = Task::query_with(&db).stream(2).unwrap();
    let mut titles = Vec::new();
    while let Some(task) = tasks.next().await.unwrap() {
        titles.push(task.title);
    }
    assert_eq!(titles, ["a", "b", "c", "e", "f"]);
    assert!(
        tasks.next().await.unwrap().is_none(),
        "an ended stream stays ended"
    );

    let open: Vec<String> = Task::query_with(&db)
        .where_eq(Task::STATUS, "open")
        .stream(1)
        .unwrap()
        .map(|task| task.unwrap().title)
        .collect()
        .await;
    assert_eq!(open, ["a", "c", "e"]);

    // What chunks() refuses, stream() refuses before it reads.
    assert!(Task::query_with(&db).stream(0).is_err());
    assert!(
        Task::query_with(&db)
            .group_by(Task::STATUS)
            .stream(2)
            .is_err()
    );
}

#[tokio::test]
async fn sole_finds_one_row_and_says_when_there_are_none_or_several() {
    let db = tasks_database().await;
    let task = Task::query_with(&db)
        .where_eq(Task::TITLE, "c")
        .sole()
        .await
        .unwrap();
    assert_eq!(task.id, 3);

    let none = Task::query_with(&db)
        .where_eq(Task::TITLE, "d")
        .sole()
        .await;
    assert!(
        matches!(none, Err(Error::NotFound { .. })),
        "the trashed row is not found: {none:?}"
    );

    let several = Task::query_with(&db)
        .where_eq(Task::STATUS, "open")
        .sole()
        .await
        .unwrap_err()
        .to_string();
    assert!(several.contains("more than one"), "{several}");
}

#[tokio::test]
async fn a_simple_page_reads_one_row_past_it_and_counts_nothing() {
    let db = tasks_database().await;
    let page = |n| {
        Task::query_with(&db)
            .order_asc(Task::ID)
            .simple_paginate(n, 2)
    };
    let first = page(1).await.unwrap();
    assert_eq!(
        first.items.iter().map(|task| task.id).collect::<Vec<_>>(),
        [1, 2]
    );
    assert!(first.has_more && !first.has_previous_page());
    assert!(first.has_next_page(), "named as Paginated names it");
    let last = page(3).await.unwrap();
    assert_eq!(last.items.len(), 1);
    assert!(!last.has_more && last.has_previous_page());
    let past = page(4).await.unwrap();
    assert!(past.items.is_empty() && !past.has_more);
    let titles = page(1).await.unwrap().map(|task| task.title);
    assert_eq!(titles.items, ["a", "b"]);

    assert!(page(0).await.is_err(), "page() refuses page 0");
    assert!(
        Task::query_with(&db)
            .order_asc(Task::ID)
            .simple_paginate(1, 0)
            .await
            .is_err()
    );
    // Exactly a page of rows: nothing follows.
    let exact = Task::query_with(&db)
        .where_eq(Task::STATUS, "done")
        .order_asc(Task::ID)
        .simple_paginate(1, 2)
        .await
        .unwrap();
    assert_eq!((exact.items.len(), exact.has_more), (2, false));
}

#[tokio::test]
async fn first_or_create_copies_the_filters_into_the_new_row() {
    let db = tasks_database().await;
    let found = Task::query_with(&db)
        .where_eq(Task::TITLE, "a")
        .first_or_create(Task::default())
        .await
        .unwrap();
    assert!(!found.was_created());
    assert_eq!(found.model().id, 1);

    let created = Task::query_with(&db)
        .where_eq(Task::TITLE, "new")
        .where_eq(Task::STATUS, "open")
        .first_or_create(Task::default())
        .await
        .unwrap();
    assert!(created.was_created());
    let created = created.into_model();
    assert_eq!(
        (created.title.as_str(), created.status.as_str()),
        ("new", "open")
    );
    assert!(created.id > 6);

    let again = Task::query_with(&db)
        .where_eq(Task::TITLE, "new")
        .where_eq(Task::STATUS, "open")
        .first_or_create(Task::default())
        .await
        .unwrap();
    assert_eq!((again.was_created(), again.model().id), (false, created.id));

    // A trashed row is not found, so a live one is created beside it.
    let beside = Task::query_with(&db)
        .where_eq(Task::TITLE, "d")
        .first_or_create(Task {
            status: "open".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(beside.was_created());

    let grouped = Task::query_with(&db)
        .group_by(Task::STATUS)
        .first_or_create(Task::default())
        .await
        .unwrap_err()
        .to_string();
    assert!(grouped.contains("group_by()"), "{grouped}");

    // A filter the created row is not given could leave each call creating
    // another row, so only where_eq() on the model's columns is taken.
    for (what, query) in [
        ("where_gt", Task::query_with(&db).where_gt(Task::ID, 100)),
        (
            "OR group",
            Task::query_with(&db)
                .where_eq(Task::TITLE, "x")
                .or_where_eq(Task::TITLE, "y"),
        ),
        (
            "only_trashed",
            Task::query_with(&db)
                .where_eq(Task::TITLE, "x")
                .only_trashed(),
        ),
        (
            "offset",
            Task::query_with(&db).where_eq(Task::TITLE, "x").offset(1),
        ),
    ] {
        let refused = query.first_or_create(Task::default()).await;
        assert!(refused.is_err(), "{what}: {refused:?}");
    }
    let skipping = Task::query_with(&db)
        .where_eq(Task::TITLE, "x")
        .lock_for_update()
        .skip_locked()
        .first_or_create(Task::default())
        .await
        .unwrap_err()
        .to_string();
    assert!(skipping.contains("skip_locked()"), "{skipping}");
    assert_eq!(
        Task::query_with(&db).with_trashed().count().await.unwrap(),
        8,
        "nothing was created"
    );
}

#[tokio::test]
async fn update_or_create_applies_one_change_either_way() {
    let db = tasks_database().await;
    let bump = |tag: &mut Tag| tag.uses += 1;
    let found = Tag::query_with(&db)
        .where_eq(Tag::NAME, "rust")
        .update_or_create(Tag::default(), bump)
        .await
        .unwrap();
    assert!(!found.was_created());
    assert_eq!(found.model().uses, 2);

    let created = Tag::query_with(&db)
        .where_eq(Tag::NAME, "sql")
        .update_or_create(Tag::default(), bump)
        .await
        .unwrap();
    assert!(created.was_created());
    assert_eq!(
        (created.model().name.as_str(), created.model().uses),
        ("sql", 1)
    );

    let stored: Vec<(String, i64)> = Tag::query_with(&db)
        .order_asc(Tag::ID)
        .get()
        .await
        .unwrap()
        .into_iter()
        .map(|tag| (tag.name, tag.uses))
        .collect();
    assert_eq!(stored, [("rust".to_string(), 2), ("sql".to_string(), 1)]);
}

/// The insert that loses to a row the unique index already holds finds that
/// row instead: here the query looks for a name its filter does not copy,
/// so the row is created with a name another row holds.
#[tokio::test]
async fn a_unique_violation_reads_the_row_that_won() {
    let db = tasks_database().await;
    let raced = Tag::query_with(&db)
        .where_eq(Tag::NAME, "rust")
        .where_eq(Tag::USES, 99)
        .first_or_create(Tag::default())
        .await;
    // The row with name `rust` and 99 uses does not exist, and creating it
    // breaks the unique name: the read after the refusal finds nothing
    // matching both filters either, so the refusal is returned.
    let error = raced.unwrap_err();
    assert!(error.is_unique_violation(), "{error}");
    assert_eq!(
        Tag::query_with(&db).count().await.unwrap(),
        1,
        "the refused insert left nothing behind"
    );

    // Inside a transaction the insert runs on a savepoint of its own, so
    // the refusal leaves the transaction usable.
    db.transaction(async |tx| {
        let refused = Tag::query()
            .where_eq(Tag::NAME, "rust")
            .where_eq(Tag::USES, 99)
            .first_or_create(Tag::default())
            .await;
        assert!(refused.is_err());
        let sql = Tag::query()
            .where_eq(Tag::NAME, "sql")
            .first_or_create(Tag::default())
            .await?;
        assert!(sql.was_created());
        let _ = tx;
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(Tag::query_with(&db).count().await.unwrap(), 2);
}

/// A stream keeps the database of the scope it was made in, however it is
/// polled later, as a response body is polled after its handler returns.
#[tokio::test]
async fn a_stream_reads_the_database_of_the_scope_it_was_made_in() {
    let db = tasks_database().await;
    let stream = db
        .scope(async { Task::query().where_eq(Task::STATUS, "done").stream(1) })
        .await
        .unwrap();
    let titles: Vec<String> = stream.map(|task| task.unwrap().title).collect().await;
    assert_eq!(titles, ["b", "f"]);
}

#[tideorm::model(table = "terminal_visits")]
struct Visit {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    page: String,
    #[tideorm(column = "created_at")]
    seen_at: DateTime<Utc>,
}

/// An insert stamps `created_at` over the filter's value, so the row it
/// creates would not match and each call would create another.
#[tokio::test]
async fn first_or_create_refuses_a_filter_on_a_stamped_timestamp() {
    let db = memory_database(
        "CREATE TABLE terminal_visits(id INTEGER PRIMARY KEY AUTOINCREMENT, page TEXT NOT NULL, \
             created_at TEXT NOT NULL)",
    )
    .await;
    let refused = Visit::query_with(&db)
        .where_eq("page", "home")
        .where_eq("seen_at", DateTime::<Utc>::UNIX_EPOCH)
        .first_or_create(Visit::default())
        .await
        .unwrap_err()
        .to_string();
    assert!(refused.contains("filters on seen_at"), "{refused}");
    assert_eq!(Visit::query_with(&db).count().await.unwrap(), 0);
}

/// A moment is compared as the UTC text SQLite stores, whatever offset it
/// is written with.
#[tokio::test]
async fn a_filter_with_an_offset_compares_the_moment() {
    let db = memory_database(
        "CREATE TABLE terminal_visits(id INTEGER PRIMARY KEY AUTOINCREMENT, page TEXT NOT NULL, \
             created_at TEXT NOT NULL);
         INSERT INTO terminal_visits VALUES
             (1, 'early', '2024-05-01T09:00:00+00:00'), (2, 'late', '2024-05-01T11:00:00+00:00')",
    )
    .await;
    // 10:00 UTC, whose own text sorts after both rows.
    let noon = DateTime::parse_from_rfc3339("2024-05-01T12:00:00+02:00").unwrap();
    let pages: Vec<String> = Visit::query_with(&db)
        .where_gte("seen_at", noon)
        .pluck("page")
        .await
        .unwrap();
    assert_eq!(pages, ["late"]);
}

#[tideorm::model(table = "terminal_drafts")]
struct Draft {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    title: String,
    parent_id: Option<i32>,
    meta: Option<serde_json::Value>,
}

#[tokio::test]
async fn first_or_create_leaves_a_null_filter_s_field_null() {
    let db = memory_database(
        "CREATE TABLE terminal_drafts(id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL, \
             parent_id INTEGER, meta JSON)",
    )
    .await;
    // The given model holds a parent, which the filter overrides.
    let child = || Draft {
        parent_id: Some(9),
        ..Default::default()
    };
    let root = || {
        Draft::query_with(&db)
            .where_eq(Draft::TITLE, "a")
            .where_null(Draft::PARENT_ID)
    };
    let created = root().first_or_create(child()).await.unwrap();
    assert!(created.was_created());
    assert_eq!(created.model().parent_id, None);

    // `where_eq` with `None`, of the field's width or another, is the same.
    let found = Draft::query_with(&db)
        .where_eq(Draft::TITLE, "a")
        .where_eq("parent_id", None::<i64>)
        .first_or_create(child())
        .await
        .unwrap();
    assert_eq!(found.model().id, created.model().id);
    let other = Draft::query_with(&db)
        .where_eq(Draft::TITLE, "b")
        .where_eq("parent_id", None::<i32>)
        .update_or_create(child(), |draft| draft.title.push('!'))
        .await
        .unwrap();
    assert!(other.was_created());
    assert_eq!(other.model().parent_id, None);

    // A JSON `null` is a document to a JSON column, not SQL NULL.
    let json_null = || Draft::query_with(&db).where_eq("meta", serde_json::Value::Null);
    let document = json_null().first_or_create(Draft::default()).await.unwrap();
    let again = json_null().first_or_create(Draft::default()).await.unwrap();
    assert!(document.was_created() && !again.was_created());

    let rows = Draft::query_with(&db).count().await.unwrap();
    let refused = Draft::query_with(&db)
        .where_null(Draft::TITLE)
        .first_or_create(Draft::default())
        .await
        .unwrap_err()
        .to_string();
    assert!(refused.contains("cannot hold NULL"), "{refused}");
    assert_eq!(Draft::query_with(&db).count().await.unwrap(), rows);
}
