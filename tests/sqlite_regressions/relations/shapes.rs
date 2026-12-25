//! Relations a field orders or narrows (`latest`, `oldest`, `filter`), read
//! lazily and eagerly, and eager loads onto models already read
//! (`load_relations`, `load_missing`).

use crate::fixtures::memory_database;
use tideorm::prelude::*;

#[tideorm::model(table = "shaped_authors")]
struct Author {
    #[tideorm(primary_key)]
    id: i64,
    name: String,
    #[tideorm(has_many = "Book", foreign_key = "author_id")]
    books: HasMany<Book>,
    #[tideorm(has_one = "Book", foreign_key = "author_id", latest = "written_on")]
    latest_book: HasOne<Book>,
    #[tideorm(has_one = "Book", foreign_key = "author_id", oldest = "written_on")]
    first_book: HasOne<Book>,
    #[tideorm(
        has_many = "Book",
        foreign_key = "author_id",
        latest = "written_on",
        filter = "Book::published_only"
    )]
    published_books: HasMany<Book>,
}

#[tideorm::model(table = "shaped_books")]
struct Book {
    #[tideorm(primary_key)]
    id: i64,
    author_id: i64,
    title: String,
    published: bool,
    written_on: NaiveDate,
    #[tideorm(has_many = "Review", foreign_key = "book_id")]
    reviews: HasMany<Review>,
}

impl Book {
    fn published_only(query: QueryBuilder<Self>) -> QueryBuilder<Self> {
        query.where_eq(Book::PUBLISHED, true)
    }
}

#[tideorm::model(table = "shaped_reviews")]
struct Review {
    #[tideorm(primary_key)]
    id: i64,
    book_id: i64,
    stars: i64,
}

/// Ada wrote three books, the newest unpublished; Grace one; Edsger none.
async fn library() -> Database {
    memory_database(
        "CREATE TABLE shaped_authors(id INTEGER PRIMARY KEY, name TEXT NOT NULL);
         INSERT INTO shaped_authors VALUES (1, 'Ada'), (2, 'Grace'), (3, 'Edsger');
         CREATE TABLE shaped_books(id INTEGER PRIMARY KEY, author_id INTEGER NOT NULL, \
             title TEXT NOT NULL, published BOOLEAN NOT NULL, written_on DATE NOT NULL);
         INSERT INTO shaped_books VALUES
             (1, 1, 'middle', 1, '2020-06-01'),
             (2, 1, 'oldest', 1, '2019-01-01'),
             (3, 1, 'newest', 0, '2021-01-01'),
             (4, 2, 'only', 1, '2018-01-01');
         CREATE TABLE shaped_reviews(id INTEGER PRIMARY KEY, book_id INTEGER NOT NULL, stars INTEGER NOT NULL);
         INSERT INTO shaped_reviews VALUES (1, 1, 5), (2, 1, 4), (3, 4, 3)",
    )
    .await
}

fn titles(books: &[Book]) -> Vec<&str> {
    books.iter().map(|book| book.title.as_str()).collect()
}

#[tokio::test]
async fn a_shaped_relation_reads_its_order_and_filter_lazily() {
    let db = library().await;
    let ada = db.scope(Author::find(1)).await.unwrap().unwrap();
    let latest = db.scope(ada.latest_book.load()).await.unwrap().unwrap();
    assert_eq!(latest.title, "newest");
    let first = db.scope(ada.first_book.load()).await.unwrap().unwrap();
    assert_eq!(first.title, "oldest");
    let published = db.scope(ada.published_books.load()).await.unwrap();
    assert_eq!(titles(&published), ["middle", "oldest"]);
    assert_eq!(db.scope(ada.published_books.count()).await.unwrap(), 2);
    assert_eq!(
        db.scope(ada.books.count()).await.unwrap(),
        3,
        "an unshaped field reads every row"
    );

    // load_with() adds to the declared shape.
    let narrowed = db
        .scope(
            ada.published_books
                .load_with(|books| books.where_eq(Book::TITLE, "oldest")),
        )
        .await
        .unwrap();
    assert_eq!(titles(&narrowed), ["oldest"]);

    let edsger = db.scope(Author::find(3)).await.unwrap().unwrap();
    assert!(db.scope(edsger.latest_book.load()).await.unwrap().is_none());
    assert!(!db.scope(edsger.published_books.exists()).await.unwrap());
}

#[tokio::test]
async fn a_shaped_relation_loads_the_same_rows_eagerly() {
    let db = library().await;
    let authors = db
        .scope(
            Author::query()
                .order_asc(Author::ID)
                .with(Author::LATEST_BOOK)
                .with(Author::FIRST_BOOK)
                .with(Author::PUBLISHED_BOOKS)
                .get(),
        )
        .await
        .unwrap();
    let read: Vec<(Option<&str>, Option<&str>, Vec<&str>)> = authors
        .iter()
        .map(|author| {
            (
                author
                    .latest_book
                    .get_cached()
                    .map(|book| book.title.as_str()),
                author
                    .first_book
                    .get_cached()
                    .map(|book| book.title.as_str()),
                titles(author.published_books.get_cached().unwrap()),
            )
        })
        .collect();
    assert_eq!(
        read,
        [
            (Some("newest"), Some("oldest"), vec!["middle", "oldest"]),
            (Some("only"), Some("only"), vec!["only"]),
            (None, None, vec![]),
        ]
    );
}

#[tokio::test]
async fn load_relations_loads_onto_models_already_read() {
    let db = library().await;
    let mut authors = db
        .scope(Author::query().order_asc(Author::ID).get())
        .await
        .unwrap();
    assert!(authors.iter().all(|author| !author.books.is_loaded()));
    db.scope(load_relations(&mut authors, ["books.reviews"]))
        .await
        .unwrap();
    let reviews: Vec<(usize, usize)> = authors
        .iter()
        .map(|author| {
            let books = author.books.get_cached().unwrap();
            let reviews = books
                .iter()
                .map(|book| book.reviews.get_cached().unwrap().len())
                .sum();
            (books.len(), reviews)
        })
        .collect();
    assert_eq!(reviews, [(3, 2), (1, 1), (0, 0)]);

    // Typed relations, and an empty slice, which reads nothing.
    db.scope(load_relations(
        &mut authors,
        [Author::relations.latest_book],
    ))
    .await
    .unwrap();
    assert_eq!(
        authors[0]
            .latest_book
            .get_cached()
            .map(|book| book.title.as_str()),
        Some("newest")
    );
    let mut none: Vec<Author> = Vec::new();
    db.scope(load_relations(&mut none, [Author::BOOKS]))
        .await
        .unwrap();

    let unknown = db.scope(load_relations(&mut authors, ["nope"])).await;
    assert!(
        unknown.is_err(),
        "a relation the model does not declare is refused"
    );
}

#[tokio::test]
async fn load_missing_keeps_what_a_model_already_holds() {
    let db = library().await;
    let mut authors = db
        .scope(
            Author::query()
                .where_eq(Author::ID, 1)
                .with(Author::BOOKS)
                .get(),
        )
        .await
        .unwrap();
    authors.extend(
        db.scope(
            Author::query()
                .where_in(Author::ID, [2, 3])
                .order_asc(Author::ID)
                .get(),
        )
        .await
        .unwrap(),
    );
    // A book written after Ada's were loaded: her loaded list keeps the three.
    db.exec_raw("INSERT INTO shaped_books VALUES (5, 1, 'later', 1, '2022-01-01'), (6, 2, 'second', 1, '2022-01-01')")
        .await
        .unwrap();
    db.scope(load_missing(&mut authors, [Author::BOOKS]))
        .await
        .unwrap();
    let counts: Vec<usize> = authors
        .iter()
        .map(|author| author.books.get_cached().unwrap().len())
        .collect();
    assert_eq!(counts, [3, 2, 0]);

    // A relation every model holds runs nothing; a nested path loads both
    // levels for the models without the root.
    db.scope(load_missing(&mut authors, ["books.reviews"]))
        .await
        .unwrap();
    assert!(
        authors[0].books.get_cached().unwrap()[0]
            .reviews
            .get_cached()
            .is_none(),
        "Ada's books were held, so their reviews were not loaded"
    );
    let mut grace = db
        .scope(Author::query().where_eq(Author::ID, 2).get())
        .await
        .unwrap();
    db.scope(load_missing(&mut grace, ["books.reviews"]))
        .await
        .unwrap();
    let books = grace[0].books.get_cached().unwrap();
    assert_eq!(books.len(), 2);
    assert!(books.iter().all(|book| book.reviews.is_loaded()));
}

#[tideorm::model(table = "shaped_writers")]
struct Writer {
    #[tideorm(primary_key)]
    id: i64,
    #[tideorm(has_one = "Draft", foreign_key = "writer_id", latest = "due_on")]
    last_due: HasOne<Draft>,
    #[tideorm(has_one = "Draft", foreign_key = "writer_id", oldest = "due_on")]
    first_due: HasOne<Draft>,
    #[tideorm(
        has_many = "Draft",
        foreign_key = "writer_id",
        filter = "Draft::first_two"
    )]
    first_two: HasMany<Draft>,
}

#[tideorm::model(table = "shaped_drafts")]
struct Draft {
    #[tideorm(primary_key)]
    id: i64,
    writer_id: i64,
    due_on: Option<NaiveDate>,
}

impl Draft {
    fn first_two(query: QueryBuilder<Self>) -> QueryBuilder<Self> {
        query.order_asc(Draft::ID).limit(2)
    }
}

/// Two drafts due on one day between two with no date.
async fn drafts() -> Database {
    memory_database(
        "CREATE TABLE shaped_writers(id INTEGER PRIMARY KEY);
         INSERT INTO shaped_writers VALUES (1);
         CREATE TABLE shaped_drafts(id INTEGER PRIMARY KEY, writer_id INTEGER NOT NULL, due_on DATE);
         INSERT INTO shaped_drafts VALUES
             (1, 1, NULL), (2, 1, '2024-01-01'), (3, 1, '2024-01-01'), (4, 1, NULL)",
    )
    .await
}

#[tokio::test]
async fn latest_and_oldest_skip_nulls_and_break_ties_by_key() {
    let db = drafts().await;
    let writer = db.scope(Writer::find(1)).await.unwrap().unwrap();
    // SQLite sorts NULL first ascending: `oldest` would read a draft with no
    // date. Of the two due on one day, the key decides.
    let first = db.scope(writer.first_due.load()).await.unwrap().unwrap();
    let last = db.scope(writer.last_due.load()).await.unwrap().unwrap();
    assert_eq!((first.id, last.id), (2, 3));
    // An order `load_with` adds breaks the declared order's ties before the key.
    let by_id = db
        .scope(
            writer
                .last_due
                .load_with(|query| query.order_asc(Draft::ID)),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(by_id.id, 2);

    let eager = db
        .scope(
            Writer::query()
                .with(Writer::FIRST_DUE)
                .with(Writer::LAST_DUE)
                .first(),
        )
        .await
        .unwrap()
        .unwrap();
    let id = |draft: Option<&Draft>| draft.map(|draft| draft.id);
    assert_eq!(
        (
            id(eager.first_due.get_cached()),
            id(eager.last_due.get_cached())
        ),
        (Some(2), Some(3))
    );
}

#[tokio::test]
async fn an_eager_load_refuses_a_filter_that_limits_the_rows() {
    let db = drafts().await;
    let writer = db.scope(Writer::find(1)).await.unwrap().unwrap();
    let lazy = db.scope(writer.first_two.load()).await.unwrap();
    let ids: Vec<i64> = lazy.iter().map(|draft| draft.id).collect();
    assert_eq!(ids, [1, 2], "one parent's rows, so its limit is its own");

    // One query reads every parent's rows: the limit would cut them all.
    let error = db
        .scope(Writer::query().with(Writer::FIRST_TWO).get())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("limit()"), "{error}");
}

/// A path deeper than 32 hops is refused as it stands, before any level of
/// it is walked: a path read from a request can be of any length.
#[tokio::test]
async fn an_eager_path_past_32_hops_is_refused_whole() {
    let db = drafts().await;
    let fine = vec!["last_due"; 32].join(".");
    let error = db
        .scope(Writer::query().with(fine.as_str()).get())
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("on Draft"), "32 hops are walked: {error}");
    let deep = vec!["first_two"; 10_000].join(".");
    let error = db
        .scope(Writer::query().with(deep.as_str()).get())
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("(more than 32 hops)' on Writer"), "{error}");
    assert!(error.len() < 400, "the path is cut short: {error}");
    let mut writers = db.scope(Writer::query().get()).await.unwrap();
    let error = db
        .scope(load_relations(&mut writers, [deep]))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("on Writer"), "{error}");
}
