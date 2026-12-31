//! Writes outside a transaction whose own commit SQLite refuses.

use crate::fixtures::memory_database;
use tideorm::prelude::*;

#[tideorm::model(table = "deferred_children")]
struct Child {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    parent_id: i64,
}

/// A deferred foreign key is checked at the commit, after `RETURNING` has given the row.
#[tokio::test]
async fn a_create_or_update_whose_commit_fails_returns_the_error() {
    let db = memory_database(
        "CREATE TABLE deferred_parents(id INTEGER PRIMARY KEY); \
         INSERT INTO deferred_parents VALUES (1); \
         CREATE TABLE deferred_children(id INTEGER PRIMARY KEY AUTOINCREMENT, \
         parent_id INTEGER NOT NULL REFERENCES deferred_parents(id) \
         DEFERRABLE INITIALLY DEFERRED)",
    )
    .await;
    db.scope(async {
        let error = Child::create(Child {
            id: 0,
            parent_id: 2,
        })
        .await
        .unwrap_err();
        assert!(error.is_foreign_key_violation(), "{error}");
        assert_eq!(Child::query().count().await?, 0);

        let mut child = Child::create(Child {
            id: 0,
            parent_id: 1,
        })
        .await?;
        let id = child.id;
        child.parent_id = 2;
        let error = child.update().await.unwrap_err();
        assert!(error.is_foreign_key_violation(), "{error}");
        let stored = Child::find(id).await?.expect("the insert committed");
        assert_eq!(stored.parent_id, 1);
        Ok(())
    })
    .await
    .unwrap();
}
