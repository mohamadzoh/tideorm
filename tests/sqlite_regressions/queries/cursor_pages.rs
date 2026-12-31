//! `cursor_paginate()` pages by primary key and hands back a cursor to continue from.

use crate::fixtures::{Item, items_database, memory_database};
use tideorm::prelude::*;

fn ids(page: &CursorPage<Item>) -> Vec<i64> {
    page.items.iter().map(|item| item.id).collect()
}

#[tokio::test]
async fn cursor_pages_walk_the_rows_in_key_order() {
    let db = items_database().await;
    let first = Item::query_with(&db)
        .cursor_paginate(2, None)
        .await
        .unwrap();
    assert_eq!(ids(&first), [1, 2]);
    // A row written between requests is neither skipped nor repeated.
    db.exec_raw("INSERT INTO behavior_items VALUES (4, 40, 4.5), (0, 0, 0.5)")
        .await
        .unwrap();
    let second = Item::query_with(&db)
        .cursor_paginate(2, first.next_cursor.as_deref())
        .await
        .unwrap();
    assert_eq!(ids(&second), [3, 4]);
    let last = Item::query_with(&db)
        .cursor_paginate(2, second.next_cursor.as_deref())
        .await
        .unwrap();
    assert_eq!((ids(&last), last.next_cursor), (vec![], None));

    let descending = Item::query_with(&db)
        .where_gt("rank", 0)
        .order_desc("id")
        .cursor_paginate(3, None)
        .await
        .unwrap();
    assert_eq!(ids(&descending), [4, 3, 2]);
    let rest = Item::query_with(&db)
        .where_gt("rank", 0)
        .order_desc("id")
        .cursor_paginate(3, descending.next_cursor.as_deref())
        .await
        .unwrap();
    assert_eq!((ids(&rest), rest.next_cursor), (vec![1], None));
}

#[tokio::test]
async fn cursor_pages_refuse_bad_cursors_and_limits() {
    let db = items_database().await;
    // not base64url, not JSON, a null key, and `["abc",false]`, a text key
    // for an integer column
    for cursor in [
        "not a cursor",
        "AAAA",
        "W251bGwsZmFsc2Vd",
        "WyJhYmMiLGZhbHNlXQ",
    ] {
        let error = Item::query_with(&db)
            .cursor_paginate(2, Some(cursor))
            .await
            .unwrap_err();
        assert!(
            matches!(&error, Error::Validation { field, .. } if field == "cursor"),
            "{cursor}: {error}"
        );
    }
    let error = Item::query_with(&db)
        .limit(1)
        .cursor_paginate(2, None)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("limit()"), "{error}");
}

#[tideorm::model(table = "cursor_files")]
struct File {
    #[tideorm(primary_key, auto_increment = false)]
    digest: Vec<u8>,
}

/// A key whose `Serialize` writes something other than its column holds.
#[derive(
    Clone, Debug, Default, PartialEq, Eq, tideorm::orm::DeriveValueType, serde::Deserialize,
)]
struct Ticket(i64);

impl serde::Serialize for Ticket {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&format_args!("T-{}", self.0))
    }
}

impl std::fmt::Display for Ticket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "T-{}", self.0)
    }
}

#[tideorm::model(table = "cursor_tickets")]
struct Issue {
    #[tideorm(primary_key, auto_increment = false)]
    id: Ticket,
}

/// Pages follow the key the database holds, whatever type the model gives it.
#[tokio::test]
async fn cursor_pages_follow_byte_and_newtype_keys() {
    let db = memory_database(
        "CREATE TABLE cursor_files(digest BLOB PRIMARY KEY);
         INSERT INTO cursor_files VALUES (X'00FF'), (X'01'), (X'02AB');
         CREATE TABLE cursor_tickets(id INTEGER PRIMARY KEY);
         INSERT INTO cursor_tickets VALUES (9), (10), (11)",
    )
    .await;

    let first = File::query_with(&db)
        .cursor_paginate(2, None)
        .await
        .unwrap();
    let rest = File::query_with(&db)
        .cursor_paginate(2, first.next_cursor.as_deref())
        .await
        .unwrap();
    let digests: Vec<_> = first.items.into_iter().chain(rest.items).collect();
    assert_eq!(
        digests
            .iter()
            .map(|file| &file.digest[..])
            .collect::<Vec<_>>(),
        [&[0x00, 0xFF][..], &[0x01], &[0x02, 0xAB]]
    );

    let first = Issue::query_with(&db)
        .cursor_paginate(2, None)
        .await
        .unwrap();
    let rest = Issue::query_with(&db)
        .cursor_paginate(2, first.next_cursor.as_deref())
        .await
        .unwrap();
    assert_eq!(rest.items.len(), 1);
    assert_eq!(rest.items[0].id, Ticket(11));

    let mut ids = Vec::new();
    Issue::query_with(&db)
        .chunk(1, |batch| {
            ids.extend(batch.into_iter().map(|issue| issue.id.0));
            async { Ok(()) }
        })
        .await
        .unwrap();
    assert_eq!(ids, [9, 10, 11]);
}
