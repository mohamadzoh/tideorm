//! `read_only` models: a view, or a table something else writes.

use crate::fixtures::memory_database;
use tideorm::model::NestedSave;
use tideorm::prelude::*;

#[tideorm::model(table = "ro_accounts")]
struct Account {
    #[tideorm(primary_key)]
    id: i64,
    name: String,
    #[tideorm(has_many = "Total", foreign_key = "account_id")]
    totals: HasMany<Total>,
    #[tideorm(
        has_many_through = "Account",
        pivot = "ro_links",
        foreign_key = "from_id",
        related_key = "to_id"
    )]
    linked: HasManyThrough<Account, Link>,
}

/// A pivot something else writes.
#[tideorm::model(table = "ro_links", read_only)]
struct Link {
    #[tideorm(primary_key)]
    id: i64,
    from_id: i64,
    to_id: i64,
}

#[tideorm::model(table = "ro_totals", read_only)]
struct Total {
    #[tideorm(primary_key)]
    id: i64,
    account_id: i64,
    amount: i64,
}

impl Callbacks for Total {
    fn before_save(&mut self) -> tideorm::Result<()> {
        panic!("a refused write runs no callback");
    }
    fn before_delete(&self) -> tideorm::Result<()> {
        panic!("a refused write runs no callback");
    }
}

#[tideorm::model(table = "ro_archived", read_only, soft_delete)]
struct Archived {
    #[tideorm(primary_key)]
    id: i64,
    deleted_at: Option<chrono::DateTime<chrono::Utc>>,
}

const SCHEMA: &str = "CREATE TABLE ro_accounts(id INTEGER PRIMARY KEY, name TEXT NOT NULL); \
     CREATE TABLE ro_links(id INTEGER PRIMARY KEY, from_id INTEGER, to_id INTEGER); \
     CREATE TABLE ro_amounts(account_id INTEGER, amount INTEGER NOT NULL); \
     CREATE VIEW ro_totals AS SELECT account_id AS id, account_id, SUM(amount) AS amount \
       FROM ro_amounts GROUP BY account_id; \
     CREATE TABLE ro_archived(id INTEGER PRIMARY KEY, deleted_at TEXT); \
     INSERT INTO ro_accounts VALUES(1,'a'); \
     INSERT INTO ro_amounts VALUES(1,40),(1,60); \
     INSERT INTO ro_archived VALUES(1,NULL)";

fn total(id: i64) -> Total {
    Total {
        id,
        account_id: 1,
        amount: 5,
    }
}

fn assert_refused<T: std::fmt::Debug>(table: &str, what: &str, outcome: tideorm::Result<T>) {
    let message = outcome.expect_err(what).to_string();
    assert!(
        message.contains(&format!("{table} is read_only")),
        "{what}: {message}"
    );
}

#[tokio::test]
async fn a_view_is_read_and_every_write_of_it_refused() {
    let db = memory_database(SCHEMA).await;
    db.scope(async {
        let stored = Total::find(1).await.unwrap().unwrap();
        assert_eq!(stored.amount, 100);
        let sum: i64 = Total::query().sum("amount").await.unwrap();
        assert_eq!(sum, 100);
        let account = Account::find(1).await.unwrap().unwrap();
        assert_eq!(account.totals.load().await.unwrap().len(), 1);

        let refused =
            |what: &str, outcome: tideorm::Result<()>| assert_refused("ro_totals", what, outcome);
        refused("create", Total::create(total(2)).await.map(drop));
        refused(
            "insert_all",
            Total::insert_all(vec![total(2)]).await.map(drop),
        );
        refused("save", total(2).save().await.map(drop));
        refused("update", stored.clone().update().await.map(drop));
        refused("delete", stored.clone().delete().await.map(drop));
        refused("destroy", Total::destroy(9).await.map(drop));
        refused("delete_all", Total::delete_all().await.map(drop));
        refused("increment", stored.increment("amount", 1).await.map(drop));
        refused(
            "update_all",
            Total::update_all()
                .set("amount", 0)
                .where_eq("id", 1)
                .execute()
                .await
                .map(drop),
        );
        refused(
            "query delete",
            Total::query().where_eq("id", 1).delete().await.map(drop),
        );
        refused(
            "upsert",
            Total::on_conflict("id")
                .update_columns("amount")
                .insert(total(1))
                .await
                .map(drop),
        );
        // Even when the row is there and nothing would be written.
        refused(
            "first_or_create",
            Total::query()
                .where_eq("id", 1)
                .first_or_create(total(1))
                .await
                .map(drop),
        );
        refused(
            "update_or_create",
            Total::query()
                .where_eq("id", 1)
                .update_or_create(total(1), |total| total.amount = 1)
                .await
                .map(drop),
        );
        assert_refused(
            "ro_totals",
            "nested save",
            account.save_with_one(total(0), "account_id").await,
        );

        let account = Account::find(1).await.unwrap().unwrap();
        assert_refused("ro_links", "attach", account.linked.attach(1).await);
        assert_refused("ro_links", "sync", account.linked.sync([1]).await);
        assert_refused("ro_links", "detach", account.linked.detach(1).await);

        let archived = Archived::find(1).await.unwrap().unwrap();
        assert_refused(
            "ro_archived",
            "soft_delete",
            archived.clone().soft_delete().await,
        );
        assert_refused("ro_archived", "restore", archived.clone().restore().await);
        assert_refused("ro_archived", "force_delete", archived.force_delete().await);
        assert_refused(
            "ro_archived",
            "query restore",
            Archived::query().only_trashed().restore().await,
        );
        Ok(())
    })
    .await
    .unwrap();
}

/// A loaded view relation does not stop its owner being saved, while an edit
/// of one of its rows is refused.
#[cfg(feature = "entity-manager")]
#[tokio::test]
async fn an_entity_manager_reads_a_view_relation_and_refuses_to_write_it() {
    use std::sync::Arc;
    use tideorm::entity_manager::EntityManager;

    let db = memory_database(SCHEMA).await;
    let manager = EntityManager::new(Arc::new(db));
    let mut account = manager.find::<Account>(1).await.unwrap().unwrap();
    manager.load(&mut account.totals).await.unwrap();
    account.name = "b".into();
    manager.save(&account).await.unwrap();

    account.totals.as_mut().unwrap()[0].amount = 1;
    assert_refused("ro_totals", "edited row", manager.save(&account).await);
}
