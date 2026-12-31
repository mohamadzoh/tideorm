//! `order_nulls_last()`, `order_by_raw_with()` and `in_random_order()` on
//! every backend.

use tideorm::migration::Schema;
use tideorm::prelude::*;

use super::super::backend;

#[tideorm::model(table = "feature_ordering_tasks")]
struct Task {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    label: Option<String>,
}

#[tokio::test]
async fn nulls_sort_last_and_a_random_order_reads_every_row() {
    if !backend::connect().await {
        return;
    }
    let mut schema = Schema::new(backend::DATABASE_TYPE);
    schema
        .drop_table_if_exists("feature_ordering_tasks")
        .await
        .unwrap();
    schema
        .create_table("feature_ordering_tasks", |t| {
            t.id();
            t.string("label");
        })
        .await
        .unwrap();
    for label in [Some("b"), None, Some("a")] {
        Task::create(Task {
            id: 0,
            label: label.map(String::from),
        })
        .await
        .unwrap();
    }

    for (order, expected) in [
        (Order::Asc, [Some("a"), Some("b"), None]),
        (Order::Desc, [Some("b"), Some("a"), None]),
    ] {
        let tasks = Task::query()
            .order_nulls_last(Task::LABEL, order)
            .get()
            .await
            .unwrap();
        let labels: Vec<Option<&str>> = tasks.iter().map(|task| task.label.as_deref()).collect();
        assert_eq!(labels, expected, "{order:?}");
    }

    // The value is bound in its place, after the filter's and before the page's.
    let ranked = Task::query()
        .where_not_null(Task::LABEL)
        .where_not(Task::LABEL, "z")
        .order_by_raw_with(
            "CASE WHEN label = ? THEN 0 ELSE 1 END",
            ["b".into()],
            Order::Asc,
        )
        .order_asc(Task::LABEL)
        .offset(0)
        .limit(5)
        .get()
        .await
        .unwrap();
    let labels: Vec<Option<&str>> = ranked.iter().map(|task| task.label.as_deref()).collect();
    assert_eq!(labels, [Some("b"), Some("a")]);

    let page = Task::query()
        .in_random_order()
        .paginate(1, 2)
        .await
        .unwrap();
    assert_eq!((page.items.len(), page.total), (2, 3));
}
