//! Orders by a list of values or by a count of related rows, related
//! counts read beside each row, and filters by calendar day, year and now.

use crate::fixtures::memory_database;
use tideorm::jiff::tz::Offset;
use tideorm::prelude::*;

#[tideorm::model(table = "ordering_authors")]
struct Author {
    #[tideorm(primary_key)]
    id: i64,
    name: String,
    status: String,
}

#[tideorm::model(table = "ordering_books", soft_delete)]
struct Book {
    #[tideorm(primary_key)]
    id: i64,
    author_id: i64,
    published: bool,
    deleted_at: Option<Timestamp>,
}

/// Ada has three live books (two published) and a trashed one, Grace one
/// unpublished, Edsger none.
async fn library() -> Database {
    memory_database(
        "CREATE TABLE ordering_authors(id INTEGER PRIMARY KEY, name TEXT NOT NULL, status TEXT NOT NULL);
         INSERT INTO ordering_authors VALUES
             (1, 'Ada', 'done'), (2, 'Grace', 'urgent'), (3, 'Edsger', 'open'), (4, 'Barbara', 'urgent');
         CREATE TABLE ordering_books(id INTEGER PRIMARY KEY, author_id INTEGER NOT NULL, \
             published BOOLEAN NOT NULL, deleted_at TEXT);
         INSERT INTO ordering_books VALUES
             (1, 1, 1, NULL), (2, 1, 1, NULL), (3, 1, 0, NULL), (4, 2, 0, NULL),
             (5, 1, 1, '2024-01-01T00:00:00+00:00')",
    )
    .await
}

fn names(authors: &[Author]) -> Vec<&str> {
    authors.iter().map(|author| author.name.as_str()).collect()
}

#[tokio::test]
async fn in_order_of_keeps_the_listed_rows_in_the_listed_order() {
    let db = library().await;
    let authors = Author::query_with(&db)
        .in_order_of(Author::STATUS, ["urgent", "open", "done"])
        .order_asc(Author::ID)
        .get()
        .await
        .unwrap();
    assert_eq!(names(&authors), ["Grace", "Barbara", "Edsger", "Ada"]);

    // Only the listed values match, and a repeated value keeps its first place.
    let authors = Author::query_with(&db)
        .in_order_of(Author::ID, [3, 1, 3])
        .get()
        .await
        .unwrap();
    assert_eq!(names(&authors), ["Edsger", "Ada"]);

    // An empty list matches nothing, as where_in() of one does.
    let none = Author::query_with(&db)
        .in_order_of(Author::ID, Vec::<i64>::new())
        .get()
        .await
        .unwrap();
    assert!(none.is_empty());

    // The order holds through first(), paging and count().
    let query = || Author::query_with(&db).in_order_of(Author::ID, [4, 2, 1]);
    assert_eq!(query().first().await.unwrap().unwrap().name, "Barbara");
    let page = query().paginate(2, 2).await.unwrap();
    assert_eq!((names(&page.items), page.total), (vec!["Ada"], 3));
    assert_eq!(query().count().await.unwrap(), 3);
    let preview = query().debug().to_string();
    assert!(preview.contains("CASE"), "{preview}");
}

#[tokio::test]
async fn rows_order_by_how_many_related_rows_they_have() {
    let db = library().await;
    let by_books = |order| {
        Author::query_with(&db)
            .order_by_related_count::<Book>(Book::AUTHOR_ID, Author::ID, order, |books| books)
            .order_asc(Author::ID)
    };
    let most = by_books(Order::Desc).get().await.unwrap();
    assert_eq!(names(&most), ["Ada", "Grace", "Edsger", "Barbara"]);
    let fewest = by_books(Order::Asc).limit(2).get().await.unwrap();
    assert_eq!(names(&fewest), ["Edsger", "Barbara"]);

    let by_book_4 = Author::query_with(&db)
        .order_by_related_count::<Book>(Book::AUTHOR_ID, Author::ID, Order::Desc, |books| {
            books.where_eq(Book::ID, 4)
        })
        .order_asc(Author::ID)
        .limit(2)
        .get()
        .await
        .unwrap();
    // Counted unconstrained, Ada (3) would lead Grace (1).
    assert_eq!(names(&by_book_4), ["Grace", "Ada"]);

    let raw = Author::query_with(&db)
        .order_by_related_count::<Book>(Book::AUTHOR_ID, Author::ID, Order::Desc, |books| {
            books.where_raw("1 = 1")
        })
        .get()
        .await;
    assert!(
        raw.is_ok(),
        "raw SQL in the count is the developer's own: {raw:?}"
    );

    let unknown = Author::query_with(&db)
        .order_by_related_count::<Book>("no_such_column", Author::ID, Order::Desc, |books| books)
        .get()
        .await
        .unwrap_err();
    assert!(unknown.to_string().contains("no_such_column"), "{unknown}");

    let union = Author::query_with(&db)
        .order_by_related_count::<Book>(Book::AUTHOR_ID, Author::ID, Order::Desc, |books| books)
        .union(Author::query_with(&db).where_eq(Author::ID, 1))
        .get()
        .await
        .unwrap_err();
    assert!(union.to_string().contains("union()"), "{union}");

    let grouped = Author::query_with(&db)
        .select(vec!["status"])
        .group_by(Author::STATUS)
        .order_by_related_count::<Book>(Book::AUTHOR_ID, Author::ID, Order::Desc, |books| books)
        .get_json()
        .await
        .unwrap_err();
    assert!(grouped.to_string().contains("group_by()"), "{grouped}");
}

#[tideorm::model(table = "ordering_tasks")]
struct Task {
    #[tideorm(primary_key)]
    id: i64,
    label: Option<String>,
}

#[tokio::test]
async fn in_order_of_places_the_rows_holding_null_where_none_is_listed() {
    let db = memory_database(
        "CREATE TABLE ordering_tasks(id INTEGER PRIMARY KEY, label TEXT);
         INSERT INTO ordering_tasks VALUES (1, 'b'), (2, NULL), (3, 'a'), (4, 'c')",
    )
    .await;
    let tasks = Task::query_with(&db)
        .in_order_of(
            "label",
            [Some("a".to_string()), None, Some("b".to_string())],
        )
        .get()
        .await
        .unwrap();
    let ids: Vec<i64> = tasks.iter().map(|task| task.id).collect();
    assert_eq!(ids, [3, 2, 1]);

    // A JSON null is NULL to a text column, as it is to `where_in`.
    let tasks = Task::query_with(&db)
        .in_order_of("label", [serde_json::json!(null), serde_json::json!("a")])
        .get()
        .await
        .unwrap();
    let ids: Vec<i64> = tasks.iter().map(|task| task.id).collect();
    assert_eq!(ids, [2, 3]);
}

#[tokio::test]
async fn related_counts_come_back_beside_each_row() {
    let db = library().await;
    let counted = Author::query_with(&db)
        .where_in(Author::ID, [1, 2, 3])
        .order_asc(Author::ID)
        .with_count::<Book>("books", Book::AUTHOR_ID, Author::ID, |books| books)
        .with_count::<Book>("published", Book::AUTHOR_ID, Author::ID, |books| {
            books.where_eq(Book::PUBLISHED, true)
        })
        .get()
        .await
        .unwrap();
    let read: Vec<(&str, u64, u64)> = counted
        .iter()
        .map(|(author, counts)| (author.name.as_str(), counts["books"], counts["published"]))
        .collect();
    assert_eq!(read, [("Ada", 3, 2), ("Grace", 1, 0), ("Edsger", 0, 0)]);
    let (_, counts) = &counted[0];
    assert_eq!(counts.get("missing"), None);
    assert_eq!(
        counts.iter().collect::<Vec<_>>(),
        [("books", 3), ("published", 2)]
    );
    assert_eq!(
        serde_json::to_string(counts).unwrap(),
        r#"{"books":3,"published":2}"#
    );

    let twice = Author::query_with(&db)
        .with_count::<Book>("books", Book::AUTHOR_ID, Author::ID, |books| books)
        .with_count::<Book>("books", Book::AUTHOR_ID, Author::ID, |books| books)
        .get()
        .await
        .unwrap_err()
        .to_string();
    assert!(twice.contains("two counts"), "{twice}");

    let grouped = Author::query_with(&db)
        .group_by(Author::STATUS)
        .with_count::<Book>("books", Book::AUTHOR_ID, Author::ID, |books| books)
        .get()
        .await;
    assert!(grouped.is_err());
}

/// A related count counts rows, so one asking for the distinct values of a
/// `select()` is refused; either of the two alone leaves the rows as they are.
#[tokio::test]
async fn a_related_count_refuses_distinct_values_of_a_select() {
    let db = library().await;
    type Constrain = fn(QueryBuilder<Book>) -> QueryBuilder<Book>;
    let alone: [Constrain; 2] = [
        |books| books.distinct(),
        |books| books.select(vec!["author_id"]),
    ];
    for shape in alone {
        let authors = Author::query_with(&db)
            .order_by_related_count::<Book>(Book::AUTHOR_ID, Author::ID, Order::Desc, shape)
            .with_count::<Book>("books", Book::AUTHOR_ID, Author::ID, shape)
            .get()
            .await
            .unwrap();
        assert_eq!(authors[0].0.name, "Ada");
        assert_eq!(authors[0].1.get("books"), Some(3));
    }

    let distinct_values: Constrain = |books| books.select(vec!["author_id"]).distinct();
    let counted = Author::query_with(&db)
        .with_count::<Book>("books", Book::AUTHOR_ID, Author::ID, distinct_values)
        .get()
        .await
        .unwrap_err()
        .to_string();
    assert!(counted.contains("with_count() counts"), "{counted}");
    let ordered = Author::query_with(&db)
        .order_by_related_count::<Book>(Book::AUTHOR_ID, Author::ID, Order::Desc, distinct_values)
        .get()
        .await
        .unwrap_err()
        .to_string();
    assert!(
        ordered.contains("order_by_related_count() counts"),
        "{ordered}"
    );
    // Neither changes whether a related row exists.
    let having_books = Author::query_with(&db)
        .where_has::<Book>(Book::AUTHOR_ID, Author::ID, distinct_values)
        .count()
        .await
        .unwrap();
    assert_eq!(having_books, 2);
}

#[tideorm::model(table = "ordering_events")]
struct Event {
    #[tideorm(primary_key)]
    id: i64,
    on_day: Date,
    at_local: DateTime,
    at_utc: Timestamp,
}

fn moment(year: i16, month: i8, day: i8, hour: i8) -> DateTime {
    jiff::civil::date(year, month, day).at(hour, 0, 0, 0)
}

/// Rows written through the model, so each column holds the text its type
/// is stored as.
async fn events() -> Database {
    let db = memory_database(
        "CREATE TABLE ordering_events(id INTEGER PRIMARY KEY, on_day DATE NOT NULL, \
             at_local DATETIME NOT NULL, at_utc TIMESTAMP NOT NULL)",
    )
    .await;
    let now = Offset::UTC.to_datetime(Timestamp::now());
    let event = |id, at: DateTime| Event {
        id,
        on_day: at.date(),
        at_local: at,
        at_utc: Offset::UTC.to_timestamp(at).unwrap(),
    };
    let rows = vec![
        event(1, moment(2024, 3, 9, 0)),
        event(2, moment(2024, 3, 9, 23)),
        event(3, moment(2024, 3, 10, 0)),
        event(4, moment(2023, 12, 31, 23)),
        event(5, now - jiff::SignedDuration::from_hours(48)),
        event(6, now + jiff::SignedDuration::from_hours(72)),
        event(7, now),
    ];
    db.scope(Event::insert_all(rows)).await.unwrap();
    db
}

#[tokio::test]
async fn days_and_years_are_half_open_ranges_of_the_column_s_type() {
    let db = events().await;
    let ids = async |query: QueryBuilder<Event>| -> Vec<i64> {
        query
            .order_asc(Event::ID)
            .get()
            .await
            .unwrap()
            .into_iter()
            .map(|event| event.id)
            .collect()
    };
    let day = jiff::civil::date(2024, 3, 9);
    for (what, query) in [
        (
            "DATE",
            Event::query_with(&db).where_date(Event::ON_DAY, day),
        ),
        (
            "DATETIME",
            Event::query_with(&db).where_date(Event::AT_LOCAL, day),
        ),
        (
            "TIMESTAMP",
            Event::query_with(&db).where_date(Event::AT_UTC, day),
        ),
    ] {
        assert_eq!(ids(query).await, [1, 2], "{what}");
    }
    for (what, query) in [
        (
            "DATE",
            Event::query_with(&db).where_year(Event::ON_DAY, 2023),
        ),
        (
            "DATETIME",
            Event::query_with(&db).where_year(Event::AT_LOCAL, 2023),
        ),
        (
            "TIMESTAMP",
            Event::query_with(&db).where_year(Event::AT_UTC, 2023),
        ),
    ] {
        assert_eq!(ids(query).await, [4], "{what}");
    }
    assert_eq!(
        ids(Event::query_with(&db).where_year(Event::AT_UTC, 2024)).await,
        [1, 2, 3]
    );

    // Event 7 was written today, unless midnight passed since.
    let written_on = db.scope(Event::find(7)).await.unwrap().unwrap().on_day;
    if written_on == Offset::UTC.to_datetime(Timestamp::now()).date() {
        assert_eq!(
            ids(Event::query_with(&db).where_today(Event::AT_UTC)).await,
            [7]
        );
        assert_eq!(
            ids(Event::query_with(&db).where_today(Event::ON_DAY)).await,
            [7]
        );
    } else {
        eprintln!("skipped where_today(): midnight passed while the test ran");
    }
    assert_eq!(
        ids(Event::query_with(&db).where_future(Event::AT_UTC)).await,
        [6]
    );
    assert_eq!(
        ids(Event::query_with(&db).where_future(Event::AT_LOCAL)).await,
        [6]
    );
    assert_eq!(
        ids(Event::query_with(&db).where_past(Event::AT_UTC)).await,
        [1, 2, 3, 4, 5, 7]
    );
    assert_eq!(
        ids(Event::query_with(&db).where_past(Event::ON_DAY)).await,
        [1, 2, 3, 4, 5]
    );

    let out_of_range = Event::query_with(&db)
        .where_date(Event::AT_UTC, Date::MAX)
        .get()
        .await;
    assert!(out_of_range.is_err());
    assert!(
        Event::query_with(&db)
            .where_year(Event::ON_DAY, i32::MAX)
            .get()
            .await
            .is_err()
    );
}

#[tokio::test]
async fn the_last_year_matches_and_a_column_holding_no_date_is_refused() {
    let db = memory_database(
        "CREATE TABLE ordering_events(id INTEGER PRIMARY KEY, on_day DATE NOT NULL, \
             at_local DATETIME NOT NULL, at_utc TIMESTAMP NOT NULL)",
    )
    .await;
    let last = moment(9999, 12, 31, 23);
    let event = Event {
        id: 1,
        on_day: last.date(),
        at_local: last,
        at_utc: Timestamp::MAX,
    };
    db.scope(Event::insert_all(vec![event])).await.unwrap();
    // No date follows the year 9999, so its range ends at its last moment.
    for query in [
        Event::query_with(&db).where_year(Event::ON_DAY, 9999),
        Event::query_with(&db).where_year(Event::AT_LOCAL, 9999),
        Event::query_with(&db).where_date(Event::ON_DAY, last.date()),
        Event::query_with(&db).where_date(Event::AT_LOCAL, last.date()),
    ] {
        assert_eq!(query.count().await.unwrap(), 1);
    }
    // A `Timestamp` ends before the year does, and a shorter range would leave
    // out the rows another program stored past it.
    for query in [
        Event::query_with(&db).where_year(Event::AT_UTC, 9999),
        Event::query_with(&db).where_date(Event::AT_UTC, last.date()),
    ] {
        let error = query.count().await.unwrap_err().to_string();
        assert!(error.contains("end at 9999-12-30 22:00 UTC"), "{error}");
    }

    let error = Event::query_with(&db)
        .where_date(Event::ID, last.date())
        .get()
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("date or timestamp column"),
        "{error}"
    );
    let error = Event::query_with(&db)
        .where_past("ordering_tags.seen_at")
        .get()
        .await
        .unwrap_err();
    assert!(error.to_string().contains("join()"), "{error}");
}

async fn labelled_tasks() -> Database {
    memory_database(
        "CREATE TABLE ordering_tasks(id INTEGER PRIMARY KEY, label TEXT);
         INSERT INTO ordering_tasks VALUES (1, 'b'), (2, NULL), (3, 'a'), (4, 'c')",
    )
    .await
}

fn task_ids(tasks: &[Task]) -> Vec<i64> {
    tasks.iter().map(|task| task.id).collect()
}

#[tokio::test]
async fn order_nulls_last_keeps_nulls_after_either_direction() {
    let db = labelled_tasks().await;
    for (order, expected) in [(Order::Asc, [3, 1, 4, 2]), (Order::Desc, [4, 1, 3, 2])] {
        let tasks = Task::query_with(&db)
            .order_nulls_last(Task::LABEL, order)
            .get()
            .await
            .unwrap();
        assert_eq!(task_ids(&tasks), expected, "{order:?}");
    }

    let unknown = Task::query_with(&db)
        .order_nulls_last("missing", Order::Asc)
        .get()
        .await
        .unwrap_err()
        .to_string();
    assert!(unknown.contains("ORDER BY column"), "{unknown}");
    let distinct = Task::query_with(&db)
        .distinct()
        .order_nulls_last(Task::LABEL, Order::Asc)
        .get()
        .await
        .unwrap_err()
        .to_string();
    assert!(distinct.contains("order_nulls_last()"), "{distinct}");
}

#[tokio::test]
async fn order_by_raw_with_binds_each_value_in_its_place() {
    let db = labelled_tasks().await;
    let first = |label: &str| {
        Task::query_with(&db)
            .where_not(Task::LABEL, "c")
            .order_by_raw_with("label = ?", [label.into()], Order::Desc)
            .order_asc(Task::LABEL)
            .limit(5)
    };
    assert_eq!(task_ids(&first("b").get().await.unwrap()), [1, 3]);
    assert_eq!(task_ids(&first("a").get().await.unwrap()), [3, 1]);

    let refused = [
        (
            Task::query_with(&db).order_by_raw_with("label = ?", [], Order::Asc),
            "1 placeholder(s) but 0 bound value(s)",
        ),
        (
            Task::query_with(&db).order_by_raw_with("id; DROP TABLE x", [], Order::Asc),
            "ORDER BY raw SQL",
        ),
        (first("a").distinct(), "order_by_raw_with()"),
        (
            first("a").union(Task::query_with(&db)),
            "order_by_raw_with()",
        ),
    ];
    for (query, reason) in refused {
        let error = query.get().await.unwrap_err().to_string();
        assert!(error.contains(reason), "{error}");
    }
}

#[tokio::test]
async fn order_nulls_last_takes_a_joined_model_s_column() {
    let db = library().await;
    let authors = Author::query_with(&db)
        .inner_join(
            "ordering_books",
            "ordering_authors.id",
            "ordering_books.author_id",
        )
        .order_nulls_last(Book::ID, Order::Desc)
        .get()
        .await
        .unwrap();
    assert_eq!(authors[0].name, "Ada");
}

#[tokio::test]
async fn in_random_order_reads_every_row_and_key_paging_refuses_it() {
    let db = labelled_tasks().await;
    let query = || Task::query_with(&db).in_random_order();

    let mut all = task_ids(&query().get().await.unwrap());
    all.sort_unstable();
    assert_eq!(all, [1, 2, 3, 4]);
    assert_eq!(query().limit(2).get().await.unwrap().len(), 2);
    assert!(query().first().await.unwrap().is_some());
    assert_eq!(query().count().await.unwrap(), 4);
    assert_eq!(query().paginate(1, 3).await.unwrap().items.len(), 3);

    assert!(query().stream(2).is_err());
    assert!(query().cursor_paginate(2, None).await.is_err());
    assert!(query().chunk(2, |_| async { Ok(()) }).await.is_err());
    assert!(query().distinct().get().await.is_err());
}
