//! What docs/when-mistakes-are-caught.md says a unit test finds without a
//! database: `validate()` reports what is wrong with a query, and
//! `debug_for()` also what one backend lacks.

use crate::fixtures::{Post, User};
use tideorm::prelude::*;

#[test]
fn validate_reports_the_mistakes_the_book_lists() {
    let users = User::query;
    let ready = users().where_eq(User::ACTIVE, false).sort("-name");
    assert!(ready.validate().is_ok());
    assert!(ready.debug_for(DatabaseType::Postgres).error.is_none());

    let refused = [
        ("an unknown column", users().where_eq("nmae", "a")),
        ("an unknown sort", users().sort("nmber")),
        (
            "a direction in a name",
            users().order_by("name desc", Order::Asc),
        ),
        ("page zero", users().page(0, 10)),
        ("an empty page", users().page(1, 0)),
        ("a NaN", users().where_gt("id", f64::NAN)),
        (
            "an unqualified join key",
            users().inner_join("review_posts", "id", "user_id"),
        ),
        (
            "a statement in raw SQL",
            users().where_raw("id = 1; DROP TABLE x"),
        ),
        (
            "a missing raw value",
            users().where_raw_with("id = ? AND name = ?", [1.into()]),
        ),
        (
            "arithmetic on text",
            users().where_col((User::ID + User::NAME).gt(1)),
        ),
        (
            "an order outside distinct()",
            users().select([User::NAME]).distinct().order_asc(User::ID),
        ),
        ("a trash scope without one", users().only_trashed()),
        (
            "a related query that pages",
            users().where_has::<Post>("user_id", "id", |posts| posts.limit(1)),
        ),
        (
            "an alias in a filter",
            users().where_null(User::NAME.alias("n")),
        ),
    ];
    for (mistake, query) in refused {
        assert!(query.validate().is_err(), "{mistake} was not refused");
    }
}

#[test]
fn debug_for_reports_a_clause_the_backend_lacks() {
    let locked = User::query().lock_for_no_key_update();
    assert!(locked.validate().is_ok());
    assert!(locked.debug_for(DatabaseType::Postgres).error.is_none());
    for backend in [DatabaseType::MySQL, DatabaseType::MariaDB] {
        assert!(locked.debug_for(backend).error.is_some(), "{backend:?}");
    }

    let paged =
        User::query().where_in_subquery(User::ID, Post::query().select([Post::USER_ID]).limit(1));
    assert!(paged.debug_for(DatabaseType::MySQL).error.is_none());
}
