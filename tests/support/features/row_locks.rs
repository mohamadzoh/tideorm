//! `lock_for_no_key_update()` on every backend.

use std::time::Duration;

use tideorm::error::DbFailureKind;
use tideorm::migration::Schema;
use tideorm::prelude::*;

use super::super::backend;
use super::super::parity::on;

#[tideorm::model(table = "feature_lock_authors")]
struct Author {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    name: String,
}

#[tideorm::model(table = "feature_lock_books")]
struct Book {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    author_id: i64,
}

/// The lock keeps other writers out of the row, but another transaction can
/// still insert a row that references it.
#[tokio::test]
async fn a_no_key_update_lock_lets_referencing_rows_in() {
    if !backend::connect().await {
        return;
    }
    let mut schema = Schema::new(backend::DATABASE_TYPE);
    for table in ["feature_lock_books", "feature_lock_authors"] {
        schema.drop_table_if_exists(table).await.unwrap();
    }
    schema
        .create_table("feature_lock_authors", |t| {
            t.id();
            t.string("name").not_null();
        })
        .await
        .unwrap();
    schema
        .create_table("feature_lock_books", |t| {
            t.id();
            t.big_integer("author_id")
                .not_null()
                .references("feature_lock_authors", "id");
        })
        .await
        .unwrap();
    let author = Author::create(Author {
        id: 0,
        name: "Ada".into(),
    })
    .await
    .unwrap()
    .id;
    let locked = move || {
        Author::query()
            .where_eq(Author::ID, author)
            .lock_for_no_key_update()
    };

    match backend::DATABASE_TYPE {
        DatabaseType::Postgres => {}
        DatabaseType::MySQL | DatabaseType::MariaDB => {
            let error = locked().first().await.unwrap_err();
            assert!(error.to_string().contains("FOR NO KEY UPDATE"), "{error}");
            return;
        }
        DatabaseType::SQLite => {
            assert!(locked().first().await.unwrap().is_some());
            return;
        }
    }

    let (holds, on_hold) = tokio::sync::oneshot::channel();
    let (release, on_release) = tokio::sync::oneshot::channel::<()>();
    let holder = tokio::spawn(db().transaction(async move |_tx| {
        locked().first_or_fail().await?;
        let _ = holds.send(());
        let _ = on_release.await;
        Ok(())
    }));
    on_hold.await.expect("the holder locks its row");

    // CockroachDB takes the full lock for this one, so the insert would wait.
    if !on(DatabaseServer::CockroachDb) {
        let referencing = Book {
            id: 0,
            author_id: author,
        };
        tokio::time::timeout(Duration::from_secs(10), Book::create(referencing))
            .await
            .expect("a referencing row does not wait for the lock")
            .unwrap();
    }
    let error = db()
        .transaction(async move |_tx| locked().nowait().first().await)
        .await
        .expect_err("a second writer is refused");
    assert_eq!(
        error.failure_kind(),
        DbFailureKind::LockNotAvailable,
        "{error}"
    );

    let _ = release.send(());
    holder.await.unwrap().expect("the holder commits");
}
