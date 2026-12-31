//! `read_only` models over a real view, on every backend.

use super::super::backend;
use tideorm::migration::Schema;
use tideorm::prelude::*;
use tideorm::sync::{SyncRegistry, sync_database_with};

#[tideorm::model(table = "read_only_owners")]
struct Owner {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    name: String,
    #[tideorm(has_many = "OpenOrder", foreign_key = "owner_id")]
    orders: HasMany<OpenOrder>,
}

#[tideorm::model(table = "read_only_orders")]
struct Order {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    owner_id: i64,
    amount: i64,
}

#[tideorm::model(table = "read_only_open_orders", read_only)]
struct OpenOrder {
    #[tideorm(primary_key)]
    id: i64,
    owner_id: i64,
    amount: i64,
    #[tideorm(belongs_to = "Owner", foreign_key = "owner_id")]
    owner: BelongsTo<Owner>,
}

async fn execute(sql: &str) {
    Database::execute(sql).await.expect(sql);
}

fn assert_refused<T: std::fmt::Debug>(what: &str, outcome: tideorm::Result<T>) {
    let message = outcome.expect_err(what).to_string();
    assert!(
        message.contains("read_only_open_orders is read_only"),
        "{what}: {message}"
    );
}

#[tokio::test]
async fn a_view_model_reads_refuses_writes_and_survives_force_sync() {
    if !backend::connect().await {
        return;
    }
    execute("DROP VIEW IF EXISTS read_only_open_orders").await;
    let mut schema = Schema::new(backend::DATABASE_TYPE);
    for table in ["read_only_owners", "read_only_orders"] {
        schema.drop_table_if_exists(table).await.expect("drop");
    }
    schema
        .create_table("read_only_owners", |t| {
            t.id();
            t.string("name").not_null();
        })
        .await
        .expect("create");
    schema
        .create_table("read_only_orders", |t| {
            t.id();
            t.big_integer("owner_id").not_null();
            t.big_integer("amount").not_null();
        })
        .await
        .expect("create");
    execute(
        "CREATE VIEW read_only_open_orders AS \
         SELECT id, owner_id, amount FROM read_only_orders WHERE amount > 0",
    )
    .await;
    execute("INSERT INTO read_only_owners (id, name) VALUES (1, 'Ada')").await;
    execute("INSERT INTO read_only_orders (id, owner_id, amount) VALUES (1, 1, 5), (2, 1, 0)")
        .await;

    let rows = OpenOrder::query()
        .where_eq(OpenOrder::OWNER_ID, 1)
        .get()
        .await
        .expect("read");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].amount, 5);
    let owner = rows[0].owner.load().await.expect("load").expect("owner");
    assert_eq!(owner.name, "Ada");
    let owners = Owner::query()
        .with(Owner::ORDERS)
        .get()
        .await
        .expect("eager");
    assert_eq!(owners[0].orders.get_cached().expect("cached").len(), 1);

    let row = OpenOrder::find(1).await.expect("find").expect("row");
    let new = || OpenOrder {
        id: 9,
        owner_id: 1,
        amount: 1,
        owner: Default::default(),
    };
    assert_refused("create", OpenOrder::create(new()).await);
    assert_refused("insert_all", OpenOrder::insert_all(vec![new()]).await);
    assert_refused("save", new().save().await);
    assert_refused("update", row.clone().update().await);
    assert_refused("increment", row.increment("amount", 1).await);
    assert_refused(
        "upsert",
        OpenOrder::on_conflict("id")
            .update_columns("amount")
            .insert(new())
            .await,
    );
    assert_refused(
        "update_all",
        OpenOrder::update_all()
            .set("amount", 0)
            .where_eq("id", 1)
            .execute()
            .await,
    );
    assert_refused("delete", row.delete().await);
    assert_refused("delete_all", OpenOrder::delete_all().await);

    let db = tideorm::require_db().expect("connected");
    SyncRegistry::clear();
    <(OpenOrder, Order)>::register_all();
    let result = sync_database_with(&db, SyncMode::Additive).await;
    SyncRegistry::clear();
    result.expect("sync");
    <(OpenOrder,)>::register_all();
    assert_eq!(SyncRegistry::schema_count(), 0);
    <(OpenOrder, Owner)>::register_all();
    // The view reads `read_only_orders`, which is not registered, so the
    // recreated table is one the view does not depend on.
    let result = sync_database_with(&db, SyncMode::Recreate).await;
    SyncRegistry::clear();
    result.expect("force sync");
    assert!(
        db.catalog()
            .views()
            .await
            .expect("views")
            .iter()
            .any(|view| view == "read_only_open_orders")
    );
    assert_eq!(OpenOrder::query().count().await.expect("count"), 1);
}
