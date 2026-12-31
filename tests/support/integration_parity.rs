//! Integration scenarios every backend target runs.
//!
//! The including target supplies `mod schema_script` and `mod backend` with
//! `DATABASE_TYPE`, `database_url()` and `async fn connect() -> bool`, which
//! installs the global database and returns `false` when the backend is
//! switched off for this run. Tables are built with the migration `Schema`, so
//! the same DDL renders for every backend.

use std::sync::{LazyLock, Mutex};

use tideorm::internal::ConnectionTrait;
use tideorm::migration::Schema;
use tideorm::prelude::*;
use tideorm::{Database, Error};

use super::{backend, schema_script};

#[derive(Model, PartialEq)]
#[tideorm(table = "test_users")]
pub struct TestUser {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub email: String,
    pub name: String,
    pub age: i32,
    pub active: bool,
}

static CALLBACK_EVENTS: LazyLock<Mutex<Vec<&'static str>>> =
    LazyLock::new(|| Mutex::new(Vec::new()));

#[derive(Model, PartialEq)]
#[tideorm(table = "callback_users")]
pub struct CallbackUser {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub email: String,
    pub name: String,
}

impl Callbacks for CallbackUser {
    fn before_validation(&mut self) -> tideorm::Result<()> {
        CALLBACK_EVENTS.lock().unwrap().push("before_validation");
        Ok(())
    }

    fn after_validation(&self) -> tideorm::Result<()> {
        CALLBACK_EVENTS.lock().unwrap().push("after_validation");
        Ok(())
    }

    fn before_save(&mut self) -> tideorm::Result<()> {
        CALLBACK_EVENTS.lock().unwrap().push("before_save");
        self.email = self.email.to_lowercase();
        Ok(())
    }

    fn after_save(&self) -> tideorm::Result<()> {
        CALLBACK_EVENTS.lock().unwrap().push("after_save");
        Ok(())
    }

    fn before_create(&mut self) -> tideorm::Result<()> {
        CALLBACK_EVENTS.lock().unwrap().push("before_create");
        Ok(())
    }

    fn after_create(&self) -> tideorm::Result<()> {
        CALLBACK_EVENTS.lock().unwrap().push("after_create");
        Ok(())
    }

    fn before_update(&mut self) -> tideorm::Result<()> {
        CALLBACK_EVENTS.lock().unwrap().push("before_update");
        Ok(())
    }

    fn after_update(&self) -> tideorm::Result<()> {
        CALLBACK_EVENTS.lock().unwrap().push("after_update");
        Ok(())
    }

    fn before_delete(&self) -> tideorm::Result<()> {
        CALLBACK_EVENTS.lock().unwrap().push("before_delete");
        Ok(())
    }

    fn after_delete(&self) -> tideorm::Result<()> {
        CALLBACK_EVENTS.lock().unwrap().push("after_delete");
        Ok(())
    }
}

#[tideorm::model(table = "test_soft_deletes", soft_delete)]
pub struct TestSoftDelete {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub name: String,
    pub deleted_at: Option<DateTime<Utc>>,
}

#[derive(Model, PartialEq)]
#[tideorm(table = "timestamp_users")]
pub struct TimestampUser {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub email: String,
    pub name: String,
    pub login_count: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[tideorm::model(table = "test_products")]
pub struct TestProduct {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub name: String,
    pub category: String,
    pub price: i64,
    #[tideorm(nullable)]
    pub metadata: Option<serde_json::Value>,
}

const TABLES: [&str; 5] = [
    "test_users",
    "callback_users",
    "test_soft_deletes",
    "timestamp_users",
    "test_products",
];

/// Connect the backend and recreate every table from scratch, so each test
/// starts empty and auto-increment ids start at 1. `false` means the backend is
/// switched off and the test should return without asserting anything.
pub async fn setup() -> bool {
    if !backend::connect().await {
        return false;
    }

    let mut schema = Schema::new(backend::DATABASE_TYPE);
    for table in TABLES {
        schema
            .drop_table_if_exists(table)
            .await
            .expect("failed to drop test table");
    }

    schema
        .create_table("test_users", |t| {
            t.id();
            t.string("email").not_null();
            t.string("name").not_null();
            t.integer("age").not_null();
            t.boolean("active").not_null();
        })
        .await
        .expect("failed to create test_users");
    schema
        .create_table("callback_users", |t| {
            t.id();
            t.string("email").not_null();
            t.string("name").not_null();
        })
        .await
        .expect("failed to create callback_users");
    schema
        .create_table("test_soft_deletes", |t| {
            t.id();
            t.string("name").not_null();
            t.soft_deletes();
        })
        .await
        .expect("failed to create test_soft_deletes");
    schema
        .create_table("timestamp_users", |t| {
            t.id();
            t.string("email").not_null().unique();
            t.string("name").not_null();
            t.integer("login_count").not_null();
            t.timestamptz("created_at").not_null();
            t.timestamptz("updated_at").not_null();
        })
        .await
        .expect("failed to create timestamp_users");
    schema
        .create_table("test_products", |t| {
            t.id();
            t.string("name").not_null();
            t.string("category").not_null();
            t.big_integer("price").not_null();
            t.jsonb("metadata");
        })
        .await
        .expect("failed to create test_products");

    true
}

/// Drop and recreate a table for one scenario, outside the shared `TABLES`.
pub async fn fresh_table<F>(name: &str, build: F)
where
    F: FnOnce(&mut tideorm::migration::TableBuilder),
{
    let mut schema = Schema::new(backend::DATABASE_TYPE);
    schema
        .drop_table_if_exists(name)
        .await
        .expect("failed to drop scenario table");
    schema
        .create_table(name, build)
        .await
        .expect("failed to create scenario table");
}

/// The `n`th positional placeholder in raw SQL for the backend under test.
fn param(n: usize) -> String {
    match backend::DATABASE_TYPE {
        DatabaseType::Postgres => format!("${n}"),
        _ => "?".to_string(),
    }
}

fn user(email: &str, name: &str, age: i32, active: bool) -> TestUser {
    TestUser {
        id: 0,
        email: email.to_string(),
        name: name.to_string(),
        age,
        active,
    }
}

/// Insert users `1..=count` with ages `21..` and every even one active.
pub async fn seed_users(count: i32) {
    for i in 1..=count {
        user(
            &format!("user{i}@example.com"),
            &format!("User {i:02}"),
            20 + i,
            i % 2 == 0,
        )
        .save()
        .await
        .expect("failed to seed user");
    }
}

/// A live `TestSoftDelete` row, not yet saved.
fn soft_deletable(name: &str) -> TestSoftDelete {
    TestSoftDelete {
        id: 0,
        name: name.into(),
        deleted_at: None,
    }
}

/// One row of `SELECT active, COUNT(*) AS users .. GROUP BY active`.
#[derive(Debug, PartialEq, serde::Deserialize)]
struct ActiveCount {
    active: bool,
    users: i64,
}

/// `pluck`, `value`, `get_as` and `paginate` read one column, one value, a
/// caller's own row type, and a page with its total.
#[tokio::test]
async fn rows_read_as_columns_values_structs_and_pages() {
    if !setup().await {
        return;
    }
    seed_users(5).await;

    let emails: Vec<String> = TestUser::query()
        .where_eq("active", true)
        .order_asc("id")
        .pluck("email")
        .await
        .expect("pluck failed");
    assert_eq!(emails, ["user2@example.com", "user4@example.com"]);
    let flags: Vec<bool> = TestUser::query()
        .distinct()
        .order_asc("active")
        .pluck(TestUser::columns.active)
        .await
        .expect("distinct pluck failed");
    assert_eq!(flags, [false, true]);

    let oldest: Option<i32> = TestUser::query()
        .order_desc("age")
        .value("age")
        .await
        .expect("value failed");
    assert_eq!(oldest, Some(25));
    let nobody: Option<String> = TestUser::query()
        .where_eq("age", 99)
        .value("name")
        .await
        .expect("value of nothing failed");
    assert_eq!(nobody, None);

    let counts: Vec<ActiveCount> = TestUser::query()
        .select_raw("active, COUNT(*) AS users")
        .group_by("active")
        .order_asc("active")
        .get_as()
        .await
        .expect("get_as failed");
    assert_eq!(
        counts,
        [
            ActiveCount {
                active: false,
                users: 3
            },
            ActiveCount {
                active: true,
                users: 2
            },
        ]
    );

    let page = TestUser::query()
        .order_asc("id")
        .paginate(2, 2)
        .await
        .expect("paginate failed");
    assert_eq!(page.total, 5);
    assert_eq!(page.last_page(), 3);
    assert!(page.has_next_page());
    let names: Vec<&str> = page.items.iter().map(|user| user.name.as_str()).collect();
    assert_eq!(names, ["User 03", "User 04"]);
    let json = serde_json::to_value(&page).expect("a page serializes");
    assert_eq!(json["last_page"], 3);
    assert_eq!(json["items"].as_array().map(Vec::len), Some(2));
    assert!(TestUser::query().paginate(0, 2).await.is_err());
}

/// Lists from any iterable, raw SQL with bound values, typed `having` and
/// `reorder` run the same on every backend.
#[tokio::test]
async fn builders_take_iterables_bound_raw_sql_typed_having_and_reorder() {
    if !setup().await {
        return;
    }
    seed_users(6).await;

    let ids: Vec<i64> = TestUser::query()
        .order_asc("id")
        .pluck("id")
        .await
        .expect("pluck ids failed");
    let first_two = [ids[0], ids[1]];
    assert_eq!(
        TestUser::query()
            .where_in("id", first_two)
            .count()
            .await
            .expect("array where_in failed"),
        2
    );
    assert_eq!(
        TestUser::query()
            .where_not_in("id", &ids[..3])
            .count()
            .await
            .expect("slice where_not_in failed"),
        3
    );
    assert_eq!(
        TestUser::query()
            .where_col(TestUser::columns.age.is_in([21, 22, 99]))
            .count()
            .await
            .expect("typed is_in failed"),
        2
    );

    let named = TestUser::query()
        .where_raw_with(
            "LOWER(name) = LOWER(?) OR (age > ? AND name <> '?')",
            vec!["user 01".into(), 25.into()],
        )
        .order_asc("id")
        .pluck::<String>("name")
        .await
        .expect("where_raw_with failed");
    assert_eq!(named, ["User 01", "User 06"]);
    assert!(
        TestUser::query()
            .where_raw_with("age > ?", vec![])
            .get()
            .await
            .is_err(),
        "a placeholder without a value fails"
    );

    let groups: Vec<ActiveCount> = TestUser::query()
        .select_raw("active, COUNT(*) AS users")
        .group_by("active")
        .having(Aggregate::count().gte(3))
        .having(Aggregate::max("age").gt(25))
        .order_asc("active")
        .get_as()
        .await
        .expect("typed having failed");
    assert_eq!(
        groups,
        [ActiveCount {
            active: true,
            users: 3
        }]
    );

    let names: Vec<String> = TestUser::query()
        .order_asc("age")
        .reorder("age", Order::Desc)
        .limit(2)
        .pluck("name")
        .await
        .expect("reorder failed");
    assert_eq!(names, ["User 06", "User 05"]);

    // Ages run 21..=26.
    assert_eq!(
        TestUser::query()
            .where_not_between("age", 22, 25)
            .count()
            .await
            .expect("where_not_between failed"),
        2
    );
    assert!(
        TestUser::query()
            .where_not_between("age", 22, None::<i32>)
            .count()
            .await
            .is_err(),
        "a NULL bound is refused"
    );
}

#[tideorm::model(table = "joined_owners")]
pub struct JoinedOwner {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub token: Uuid,
    pub joined_at: DateTime<Utc>,
}

#[tideorm::model(table = "joined_pets")]
pub struct JoinedPet {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub owner_id: i64,
    pub name: String,
}

/// A filter on a joined table's UUID or timestamp column binds the value as
/// that column's type: bound as text, PostgreSQL refused `uuid = text` and
/// MySQL and SQLite, which store a UUID as bytes, matched nothing.
#[tokio::test]
async fn filters_on_a_joined_table_bind_its_column_types() {
    if !setup().await {
        return;
    }
    fresh_table("joined_owners", |t| {
        t.id();
        t.uuid("token").not_null();
        t.timestamptz("joined_at").not_null();
    })
    .await;
    fresh_table("joined_pets", |t| {
        t.id();
        t.big_integer("owner_id").not_null();
        t.string("name").not_null();
    })
    .await;

    let joined_at = Utc::now() - chrono::Duration::days(1);
    let mut tokens = Vec::new();
    for name in ["Rex", "Tom"] {
        let owner = JoinedOwner {
            id: 0,
            token: Uuid::new_v4(),
            joined_at,
        }
        .save()
        .await
        .expect("save owner failed");
        JoinedPet {
            id: 0,
            owner_id: owner.id,
            name: name.into(),
        }
        .save()
        .await
        .expect("save pet failed");
        tokens.push(owner.token);
    }

    let by_token = JoinedPet::query()
        .inner_join("joined_owners", "joined_pets.owner_id", "joined_owners.id")
        .where_eq("joined_owners.token", tokens[1])
        .where_gt(
            "joined_owners.joined_at",
            joined_at - chrono::Duration::hours(1),
        )
        .pluck::<String>("joined_pets.name")
        .await
        .expect("filtering on the joined table failed");
    assert_eq!(by_token, ["Tom"]);

    let by_alias = JoinedPet::query()
        .inner_join_as("joined_owners", "o", "joined_pets.owner_id", "o.id")
        .where_in("o.token", [tokens[0]])
        .pluck::<String>("joined_pets.name")
        .await
        .expect("filtering on an aliased join failed");
    assert_eq!(by_alias, ["Rex"]);

    // Another model's typed column reads that model's column in an aggregate.
    let latest: Option<DateTime<Utc>> = JoinedPet::query()
        .inner_join("joined_owners", "joined_pets.owner_id", "joined_owners.id")
        .max(JoinedOwner::columns.joined_at)
        .await
        .expect("max over a joined model's column failed");
    assert_eq!(
        latest.map(|at| at.timestamp_micros()),
        Some(joined_at.timestamp_micros())
    );

    // A typed HAVING compares as the column: a timestamp is not text.
    let recent = JoinedOwner::query()
        .select_raw("token")
        .group_by("token")
        .having(Aggregate::max("joined_at").gt(joined_at - chrono::Duration::hours(1)))
        .get_json()
        .await
        .expect("a typed having on a timestamp failed");
    assert_eq!(recent.len(), 2);

    // A typed HAVING written before the join names its own table.
    let grouped = JoinedPet::query()
        .select_raw("joined_pets.owner_id")
        .group_by("joined_pets.owner_id")
        .having(Aggregate::count_distinct("id").gte(1))
        .inner_join("joined_owners", "joined_pets.owner_id", "joined_owners.id")
        .get_json()
        .await
        .expect("a having before the join was ambiguous");
    assert_eq!(grouped.len(), 2);

    // `pluck` finds its column beside other projections.
    let names: Vec<String> = JoinedPet::query()
        .select_raw("1 AS a")
        .order_asc("joined_pets.id")
        .pluck("name")
        .await
        .expect("pluck beside select_raw failed");
    assert_eq!(names, ["Rex", "Tom"]);

    // `has_related` binds its value as the related column's type too.
    let by_related: Vec<String> = JoinedPet::query()
        .has_related("joined_owners", "id", "owner_id", "token", tokens[0])
        .pluck("name")
        .await
        .expect("has_related on a UUID column failed");
    assert_eq!(by_related, ["Rex"]);

    // A linked partial select reads into a struct of the caller's.
    #[derive(Debug, PartialEq, serde::Deserialize)]
    struct PetToken {
        name: String,
        token: Uuid,
    }
    let linked: Vec<PetToken> = JoinedPet::query()
        .select_with_linked(
            vec!["name"],
            "joined_owners",
            "owner_id",
            "id",
            vec!["token"],
        )
        .order_asc("joined_pets.id")
        .get_as()
        .await
        .expect("linked select failed");
    assert_eq!(
        linked,
        [
            PetToken {
                name: "Rex".into(),
                token: tokens[0],
            },
            PetToken {
                name: "Tom".into(),
                token: tokens[1],
            },
        ]
    );
}

/// An update started from a query keeps its filters, its OR group included,
/// and its soft-delete scope; `Model::update_all()` leaves trashed rows out
/// too, unless `with_trashed()`.
#[tokio::test]
async fn updating_from_a_query_keeps_its_filters_and_scope() {
    if !setup().await {
        return;
    }
    for name in ["a", "b", "c"] {
        soft_deletable(name).save().await.expect("save failed");
    }
    TestSoftDelete::query()
        .where_eq("name", "c")
        .soft_delete()
        .await
        .expect("soft delete failed");

    let live = TestSoftDelete::query()
        .where_in("name", ["a", "c"])
        .update_all()
        .set("name", "z")
        .execute()
        .await
        .expect("update from a query failed");
    assert_eq!(
        live, 1,
        "the trashed row stays out, as the query leaves it out"
    );
    let trashed = TestSoftDelete::query()
        .only_trashed()
        .where_eq("name", "c")
        .update_all()
        .set("name", "y")
        .execute()
        .await
        .expect("update of the trash failed");
    assert_eq!(trashed, 1);
    let live = TestSoftDelete::update_all()
        .where_in("name", ["z", "y"])
        .set("name", "x")
        .execute()
        .await
        .expect("Model::update_all failed");
    assert_eq!(live, 1, "Model::update_all() leaves trashed rows out");
    let everything = TestSoftDelete::update_all()
        .with_trashed()
        .where_in("name", ["x", "y"])
        .set("name", "w")
        .execute()
        .await
        .expect("Model::update_all().with_trashed() failed");
    assert_eq!(everything, 2, "with_trashed() reaches them");

    assert!(
        TestSoftDelete::query()
            .update_all()
            .set("name", "w")
            .execute()
            .await
            .is_err(),
        "an unfiltered update is still refused"
    );
    assert!(
        TestSoftDelete::query()
            .where_eq("name", "b")
            .limit(1)
            .update_all()
            .set("name", "w")
            .execute()
            .await
            .is_err(),
        "a paged query is not an UPDATE"
    );

    // The update's own `or_where_*` joins the query's OR group.
    seed_users(4).await;
    let updated = TestUser::query()
        .where_gt("age", 0)
        .or_where_eq("id", 1)
        .update_all()
        .or_where_eq("id", 3)
        .set("name", "picked")
        .execute()
        .await
        .expect("update failed");
    assert_eq!(updated, 2, "age > 0 AND (id = 1 OR id = 3)");
}

#[tideorm::model(table = "has_posts", soft_delete)]
pub struct HasPost {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub user_id: i64,
    pub published: bool,
    pub deleted_at: Option<DateTime<Utc>>,
}

/// `where_has` and `where_doesnt_have` read the related model's own query, so
/// its soft-delete scope applies, where the table-level `has_related` counts
/// trashed rows too. `where_column_*` compares two columns of one row, alone
/// and across a join.
#[tokio::test]
async fn where_has_filters_by_the_related_models_own_query() {
    if !setup().await {
        return;
    }
    fresh_table("has_posts", |t| {
        t.id();
        t.big_integer("user_id").not_null();
        t.boolean("published").not_null();
        t.soft_deletes();
    })
    .await;
    seed_users(3).await;
    let ids: Vec<i64> = TestUser::query()
        .order_asc("id")
        .pluck("id")
        .await
        .expect("pluck ids failed");
    for (user_id, published) in [(ids[0], true), (ids[1], false), (ids[2], true)] {
        HasPost {
            id: 0,
            user_id,
            published,
            deleted_at: None,
        }
        .save()
        .await
        .expect("save post failed");
    }
    HasPost::query()
        .where_eq("user_id", ids[2])
        .soft_delete()
        .await
        .expect("soft delete failed");

    let names = |query: QueryBuilder<TestUser>| async move {
        query
            .order_asc("id")
            .pluck::<String>("name")
            .await
            .expect("where_has failed")
    };
    let published = |posts: QueryBuilder<HasPost>| posts.where_eq(HasPost::columns.published, true);
    assert_eq!(
        names(TestUser::query().where_has::<HasPost>(
            HasPost::columns.user_id,
            TestUser::columns.id,
            published
        ))
        .await,
        ["User 01"]
    );
    assert_eq!(
        names(TestUser::query().where_doesnt_have::<HasPost>(
            HasPost::columns.user_id,
            TestUser::columns.id,
            published
        ))
        .await,
        ["User 02", "User 03"]
    );
    assert_eq!(
        names(TestUser::query().where_has::<HasPost>("user_id", "id", |posts| posts)).await,
        ["User 01", "User 02"]
    );
    // The table-level form counts the trashed post.
    assert_eq!(
        names(TestUser::query().has_related("has_posts", "user_id", "id", "published", true)).await,
        ["User 01", "User 03"]
    );

    // With the key on this side: posts of active users (User 02).
    let posts: Vec<i64> = HasPost::query()
        .where_has::<TestUser>(TestUser::columns.id, HasPost::columns.user_id, |users| {
            users.where_eq(TestUser::columns.active, true)
        })
        .pluck("user_id")
        .await
        .expect("inverse where_has failed");
    assert_eq!(posts, [ids[1]]);

    assert!(
        TestUser::query()
            .where_has::<HasPost>("nope", "id", |posts| posts)
            .get()
            .await
            .is_err(),
        "an unknown key column is refused"
    );

    // Two columns of the same row, alone and across a join.
    let count = |query: QueryBuilder<HasPost>| async move {
        query.count().await.expect("column comparison failed")
    };
    assert_eq!(
        count(HasPost::query().where_column_eq("user_id", "user_id")).await,
        2
    );
    assert_eq!(
        count(HasPost::query().where_column_ne("user_id", "user_id")).await,
        0
    );
    let joined = || HasPost::query().inner_join("test_users", "has_posts.user_id", "test_users.id");
    assert_eq!(
        count(joined().where_column_eq(HasPost::columns.user_id, TestUser::columns.id)).await,
        2
    );
    assert_eq!(
        count(joined().where_column_lt("test_users.age", "has_posts.user_id")).await,
        0
    );
    assert_eq!(
        count(joined().or_where_column_gt("test_users.age", "has_posts.user_id")).await,
        2
    );
}

/// Whether the connected server is `server`: CockroachDB and YugabyteDB run
/// the PostgreSQL suites, TiDB and Vitess the MySQL ones.
pub fn on(server: DatabaseServer) -> bool {
    require_db().ok().and_then(|db| db.server()) == Some(server)
}

/// Whether to stop a scenario because the connected server is one of
/// `servers`, which lack `what` it needs; prints why.
pub fn skip_on(servers: &[DatabaseServer], what: &str) -> bool {
    let Some(server) = servers.iter().copied().find(|server| on(*server)) else {
        return false;
    };
    println!("Skipping on {server}, which has no {what}");
    true
}

/// The server a connection names is the one its version string describes.
#[tokio::test]
async fn the_connection_names_its_server() {
    if !setup().await {
        return;
    }
    let db = require_db().expect("global database should be installed");
    let server = db.server().expect("a connected handle names its server");
    assert_eq!(server.backend(), backend::DATABASE_TYPE);
    let sql = match backend::DATABASE_TYPE {
        DatabaseType::SQLite => "SELECT sqlite_version() AS version",
        _ => "SELECT version() AS version",
    };
    let rows = Database::raw_json(sql).await.expect("version query failed");
    let version = rows[0]["version"].as_str().expect("a version string");
    let named = |marker: &str| version.contains(marker);
    let expected = match backend::DATABASE_TYPE {
        DatabaseType::SQLite => DatabaseServer::Sqlite,
        DatabaseType::Postgres if named("CockroachDB") => DatabaseServer::CockroachDb,
        DatabaseType::Postgres if named("-YB-") => DatabaseServer::YugabyteDb,
        DatabaseType::Postgres => DatabaseServer::Postgres,
        _ if named("TiDB") => DatabaseServer::TiDb,
        _ if named("Vitess") => DatabaseServer::Vitess,
        _ if named("MariaDB") => DatabaseServer::MariaDb,
        _ => DatabaseServer::MySql,
    };
    assert_eq!(server, expected, "{version}");

    // A transaction and a pinned session answer as the pool does.
    let inside = db
        .transaction(async |_| Ok::<_, tideorm::Error>(db.server()))
        .await
        .unwrap();
    assert_eq!(inside, Some(server));
    if backend::DATABASE_TYPE != DatabaseType::SQLite {
        let session = db.pin_session().await.expect("pin a session");
        assert_eq!(session.server(), Some(server));
        let inside = session
            .transaction(async |_| Ok::<_, tideorm::Error>(session.server()))
            .await
            .unwrap();
        assert_eq!(inside, Some(server));
    }
}

#[tokio::test]
async fn connection_reports_backend_and_runs_raw_sql() {
    if !setup().await {
        return;
    }

    let db = require_db().expect("global database should be installed");
    db.ping().await.expect("database ping failed");
    assert_eq!(db.backend(), backend::DATABASE_TYPE);
    Database::execute("SELECT 1")
        .await
        .expect("raw SQL execution failed");
}

#[tokio::test]
async fn crud_create_find_update_delete_and_destroy() {
    if !setup().await {
        return;
    }

    let saved = user("test@example.com", "Test User", 25, true)
        .save()
        .await
        .expect("Failed to save user");
    assert!(saved.id > 0, "User should have an auto-generated ID");
    let found = TestUser::find(saved.id)
        .await
        .expect("Failed to find user")
        .expect("User should be found");
    assert_eq!(found.email, "test@example.com");
    assert_eq!(found.name, "Test User");

    let mut saved = user("update@example.com", "Original Name", 30, true)
        .save()
        .await
        .expect("Failed to save user");
    saved.name = "Updated Name".to_string();
    saved.age = 31;
    let updated = saved.update().await.expect("Failed to update user");
    assert_eq!(updated.name, "Updated Name");
    assert_eq!(updated.age, 31);
    let reloaded = TestUser::find(updated.id)
        .await
        .expect("Failed to reload")
        .expect("Updated user should exist");
    assert_eq!(reloaded.name, "Updated Name");

    let saved = user("delete@example.com", "To Delete", 25, true)
        .save()
        .await
        .expect("Failed to save user");
    let user_id = saved.id;
    assert_eq!(saved.delete().await.expect("Failed to delete"), 1);
    assert!(
        TestUser::find(user_id)
            .await
            .expect("Find failed")
            .is_none()
    );

    let saved = user("destroy@example.com", "To Destroy", 25, true)
        .save()
        .await
        .expect("Failed to save user");
    assert_eq!(
        TestUser::destroy(saved.id)
            .await
            .expect("Failed to destroy"),
        1
    );
    assert!(
        TestUser::find(saved.id)
            .await
            .expect("Find failed")
            .is_none()
    );
}

#[tokio::test]
async fn query_builder_comparisons() {
    if !setup().await {
        return;
    }

    // Ages 21 to 30, every even user active.
    seed_users(10).await;

    let query = TestUser::query;
    for (label, filtered, ages) in [
        (
            "where_eq",
            query().where_eq("active", true),
            &[22, 24, 26, 28, 30][..],
        ),
        ("where_gt", query().where_gt("age", 27), &[28, 29, 30]),
        ("where_lt", query().where_lt("age", 25), &[21, 22, 23, 24]),
        (
            "where_between is inclusive",
            query().where_between("age", 23, 27),
            &[23, 24, 25, 26, 27],
        ),
        (
            "where_in",
            query().where_in("age", vec![21, 23, 25]),
            &[21, 23, 25],
        ),
        ("where_like", query().where_like("email", "%1%"), &[21, 30]),
        // A fraction on an integer column compares exactly, as a decimal.
        (
            "where_gt a decimal",
            query().where_gt("age", Decimal::new(275, 1)),
            &[28, 29, 30],
        ),
        (
            "where_between decimals",
            query().where_between("age", Decimal::new(225, 1), Decimal::new(2500, 2)),
            &[23, 24, 25],
        ),
        (
            "where_in decimals",
            query().where_in("age", vec![Decimal::new(2100, 2), Decimal::new(215, 1)]),
            &[21],
        ),
        (
            "where_lt decimal text",
            query().where_lt("age", "22.5"),
            &[21, 22],
        ),
    ] {
        let found: Vec<i32> = filtered
            .order_asc("age")
            .get()
            .await
            .unwrap_or_else(|error| panic!("{label} failed: {error}"))
            .into_iter()
            .map(|user| user.age)
            .collect();
        assert_eq!(found, ages, "{label}");
    }
}

/// One filter's statement bound with an `i32` and then an `i64` on a `BIGINT`
/// column, on one connection (a transaction's): PostgreSQL's cached statement
/// for one parameter type reads the other's bytes as malformed (`22P03`)
/// unless it is parsed again.
#[tokio::test]
async fn one_statement_takes_values_of_either_integer_width() {
    if !setup().await {
        return;
    }
    seed_users(3).await;

    db().transaction(async |_tx| {
        for (label, filtered) in [
            ("i32", TestUser::query().where_gt("id", 0_i32)),
            ("i64", TestUser::query().where_gt("id", 0_i64)),
            ("i32 again", TestUser::query().where_gt("id", 0_i32)),
        ] {
            let users = filtered
                .get()
                .await
                .unwrap_or_else(|error| panic!("{label} failed: {error}"));
            assert_eq!(users.len(), 3, "{label}");
        }
        Ok(())
    })
    .await
    .expect("the transaction commits");
}

#[tokio::test]
async fn query_builder_ordering_paging_and_terminals() {
    if !setup().await {
        return;
    }

    seed_users(20).await;

    let oldest = TestUser::query()
        .order_by("age", Order::Desc)
        .limit(3)
        .get()
        .await
        .expect("Query failed");
    let ages: Vec<i32> = oldest.iter().map(|user| user.age).collect();
    assert_eq!(ages, [40, 39, 38]);

    let page2 = TestUser::query()
        .order_by("age", Order::Asc)
        .page(2, 5)
        .get()
        .await
        .expect("Query failed");
    assert_eq!(page2.len(), 5, "Should have 5 users on page 2");
    assert_eq!(page2[0].age, 26, "First user on page 2 should have age 26");

    assert_eq!(TestUser::count().await.expect("Count failed"), 20);
    let active_count = TestUser::query()
        .where_eq("active", true)
        .count()
        .await
        .expect("Count failed");
    assert_eq!(active_count, 10);

    let first = TestUser::query()
        .where_gt("age", 22)
        .order_by("age", Order::Asc)
        .first()
        .await
        .expect("Query failed")
        .expect("a user older than 22 exists");
    assert_eq!(first.age, 23);

    let found = TestUser::query()
        .where_eq("email", "user1@example.com")
        .first_or_fail()
        .await
        .expect("first_or_fail should find an existing row");
    assert_eq!(found.age, 21);
    let missing = TestUser::query()
        .where_eq("email", "nonexistent@example.com")
        .first_or_fail()
        .await
        .expect_err("first_or_fail should fail for a missing row");
    assert!(matches!(missing, Error::NotFound { .. }), "{missing:?}");

    assert!(
        TestUser::query()
            .where_eq("email", "user1@example.com")
            .exists()
            .await
            .expect("Exists failed")
    );
    assert!(
        !TestUser::query()
            .where_eq("email", "nonexistent@example.com")
            .exists()
            .await
            .expect("Exists failed")
    );

    let deleted = TestUser::query()
        .where_eq("active", false)
        .delete()
        .await
        .expect("Delete failed");
    assert_eq!(deleted, 10, "Should have deleted the inactive users");
    assert_eq!(TestUser::count().await.expect("Count failed"), 10);
}

#[tokio::test]
async fn transactions_commit_and_roll_back() {
    if !setup().await {
        return;
    }

    db().transaction(async move |_tx| {
        let saved = user("tx_commit@example.com", "Transaction User", 25, true)
            .save()
            .await?;
        Ok(saved.id)
    })
    .await
    .expect("Transaction should succeed");
    let committed = TestUser::query()
        .where_eq("email", "tx_commit@example.com")
        .first()
        .await
        .expect("Query failed");
    assert!(committed.is_some(), "User should exist after commit");

    let db = require_db().expect("global database should be installed");
    let raw_insert: tideorm::Result<()> = db
        .transaction(async move |tx| {
            tx.connection()
                .execute_unprepared(
                    "INSERT INTO test_users (email, name, age, active) \
                         VALUES ('tx_test@example.com', 'TX User', 30, true)",
                )
                .await
                .map_err(Error::from)?;
            Err(Error::query("Intentional rollback"))
        })
        .await;
    assert!(raw_insert.is_err(), "Transaction should fail");
    let rolled_back = TestUser::query()
        .where_eq("email", "tx_test@example.com")
        .first()
        .await
        .expect("Query failed");
    assert!(rolled_back.is_none(), "raw insert should roll back");

    let baseline = user("tx_baseline@example.com", "Baseline User", 41, true)
        .save()
        .await
        .expect("Failed to save baseline transaction user");

    let save_result: tideorm::Result<()> = tideorm::db()
        .transaction(async move |_tx| {
            user("tx_model_save@example.com", "Transaction Save", 22, true)
                .save()
                .await?;
            Err(Error::query("Intentional rollback after save"))
        })
        .await;
    assert!(save_result.is_err(), "save transaction should roll back");
    let rolled_back_save = TestUser::query()
        .where_eq("email", "tx_model_save@example.com")
        .first()
        .await
        .expect("Failed to query rolled back save");
    assert!(rolled_back_save.is_none(), "saved row should not persist");

    let update_result: tideorm::Result<()> = tideorm::db()
        .transaction(async |_tx| {
            TestUser {
                name: "Updated In Transaction".to_string(),
                age: 99,
                ..baseline.clone()
            }
            .update()
            .await?;
            Err(Error::query("Intentional rollback after update"))
        })
        .await;
    assert!(
        update_result.is_err(),
        "update transaction should roll back"
    );
    let unchanged = TestUser::find(baseline.id)
        .await
        .expect("Failed to reload baseline user")
        .expect("Baseline user should still exist");
    assert_eq!(unchanged.name, "Baseline User");
    assert_eq!(unchanged.age, 41);

    let delete_result: tideorm::Result<()> = tideorm::db()
        .transaction(async |_tx| {
            unchanged.clone().delete().await?;
            Err(Error::query("Intentional rollback after delete"))
        })
        .await;
    assert!(
        delete_result.is_err(),
        "delete transaction should roll back"
    );
    let still_present = TestUser::find(baseline.id)
        .await
        .expect("Failed to reload baseline user after delete rollback")
        .expect("Baseline user should remain after delete rollback");
    assert_eq!(still_present.email, "tx_baseline@example.com");
}

/// `transaction_with` begins with its options: an isolation level and access
/// mode on the server backends, where a read-only transaction refuses a write,
/// and SQLite's `BEGIN` mode. A nested one, a savepoint, refuses any before it
/// reaches the server, and the enclosing transaction goes on.
#[tokio::test]
async fn transactions_begin_with_their_options() {
    if !setup().await {
        return;
    }
    let sqlite = backend::DATABASE_TYPE == DatabaseType::SQLite;
    // TiDB refuses SERIALIZABLE, and READ ONLY unless its no-op functions are on.
    let tidb = on(DatabaseServer::TiDb);
    let read_only = !sqlite && !tidb;
    let options = if sqlite {
        TransactionOptions {
            sqlite_transaction_mode: Some(SqliteTransactionMode::Immediate),
            ..TransactionOptions::default()
        }
    } else if tidb {
        TransactionOptions {
            isolation_level: Some(IsolationLevel::RepeatableRead),
            ..TransactionOptions::default()
        }
    } else {
        TransactionOptions {
            isolation_level: Some(IsolationLevel::Serializable),
            access_mode: Some(AccessMode::ReadOnly),
            ..TransactionOptions::default()
        }
    };
    let db = require_db().expect("global database should be installed");

    // MySQL reports the open transaction's level and mode only through
    // performance_schema, which MariaDB leaves off and TiDB lacks: there the
    // test checks only that the options are taken.
    let probe = match backend::DATABASE_TYPE {
        DatabaseType::Postgres => Some(
            "SELECT current_setting('transaction_isolation') AS isolation, \
             current_setting('transaction_read_only') AS access",
        ),
        DatabaseType::MySQL if !tidb => Some(
            "SELECT ISOLATION_LEVEL AS isolation, ACCESS_MODE AS access \
             FROM performance_schema.events_transactions_current \
             WHERE THREAD_ID = PS_CURRENT_THREAD_ID()",
        ),
        _ => None,
    };
    if let Some(probe) = probe {
        let reader = db.clone();
        let rows = db
            .transaction_with(options, async move |_| reader.query_raw_json(probe).await)
            .await
            .expect("the probe runs in the transaction");
        let expected = if backend::DATABASE_TYPE == DatabaseType::Postgres {
            serde_json::json!({"isolation": "serializable", "access": "on"})
        } else {
            serde_json::json!({"isolation": "SERIALIZABLE", "access": "READ ONLY"})
        };
        match rows.first() {
            Some(row) => assert_eq!(row, &expected),
            None => println!("SKIP transaction options probe: performance_schema is off"),
        }
    }

    let write = db
        .transaction_with(options, async move |_| {
            user("tx_options@example.com", "Options", 30, true)
                .save()
                .await?;
            Ok(())
        })
        .await;
    assert_eq!(write.is_ok(), !read_only, "a write in it: {write:?}");

    let inner = db.clone();
    db.transaction(async move |_| {
        user("tx_outer_a@example.com", "Outer", 30, true)
            .save()
            .await?;
        let nested = inner.transaction_with(options, async |_| Ok(())).await;
        assert!(nested.is_err(), "a savepoint took options");
        user("tx_outer_b@example.com", "Outer", 31, true)
            .save()
            .await?;
        Ok(())
    })
    .await
    .expect("the enclosing transaction goes on");
    let saved = TestUser::query()
        .where_in(
            "email",
            [
                "tx_options@example.com",
                "tx_outer_a@example.com",
                "tx_outer_b@example.com",
            ],
        )
        .count()
        .await
        .unwrap();
    assert_eq!(saved, if read_only { 2 } else { 3 });
}

#[tokio::test]
async fn raw_sql_with_params() {
    if !setup().await {
        return;
    }

    // Ages 21 to 25.
    seed_users(5).await;

    let users: Vec<TestUser> = Database::raw_with_params::<TestUser>(
        &format!(
            "SELECT * FROM test_users WHERE age > {} ORDER BY age",
            param(1)
        ),
        vec![22.into()],
    )
    .await
    .expect("Raw query failed");
    let ages: Vec<i32> = users.iter().map(|user| user.age).collect();
    assert_eq!(ages, [23, 24, 25]);

    let affected = Database::execute_with_params(
        &format!(
            "UPDATE test_users SET name = 'renamed' WHERE age > {}",
            param(1)
        ),
        vec![23.into()],
    )
    .await
    .expect("Execute failed");
    assert_eq!(affected, 2, "ages 24 and 25");
    let renamed = TestUser::query()
        .where_eq("name", "renamed")
        .count()
        .await
        .expect("Count failed");
    assert_eq!(renamed, 2);
}

/// A key the model holds is written, and the database's own numbering goes on
/// past it: PostgreSQL's sequence does not move by itself, as MySQL's
/// `AUTO_INCREMENT` and SQLite's rowid do. A batch where every model holds its
/// key is one statement, matched back by key, and one mixing held keys with
/// keys still at `0` numbers only those.
#[tokio::test]
async fn explicit_keys_are_written_and_numbering_continues_past_them() {
    use tideorm::logging::{LogLevel, QueryLogger};

    if !setup().await {
        return;
    }

    let kept = TestUser::create(TestUser {
        id: 5,
        ..user("kept@example.com", "Kept", 30, true)
    })
    .await
    .expect("create with a key failed");
    assert_eq!(kept.id, 5);
    assert!(TestUser::find(5).await.unwrap().is_some());
    for n in 0..6 {
        let numbered = user(&format!("numbered{n}@example.com"), "Numbered", 30, true)
            .save()
            .await
            .expect("a numbered row collided with a key a model held");
        assert_ne!(numbered.id, 5);
    }

    QueryLogger::clear_history();
    QueryLogger::global()
        .level(LogLevel::Error)
        .history_limit(100)
        .enable();
    let batch = TestUser::insert_all(
        [52, 50, 51]
            .map(|id| TestUser {
                id,
                ..user(&format!("b{id}@example.com"), "Batch", 30, true)
            })
            .into(),
    )
    .await;
    let inserts = QueryLogger::history()
        .iter()
        .filter(|entry| entry.sql.starts_with("INSERT"))
        .count();
    QueryLogger::clear_history();
    QueryLogger::disable();
    let batch = batch.expect("insert_all with keys failed");
    assert_eq!(
        batch
            .iter()
            .map(|user| (user.id, user.email.as_str()))
            .collect::<Vec<_>>(),
        [
            (52, "b52@example.com"),
            (50, "b50@example.com"),
            (51, "b51@example.com")
        ]
    );
    assert_eq!(inserts, 1, "a batch holding its keys is one statement");

    let next = user("after@example.com", "After", 30, true)
        .save()
        .await
        .expect("a numbered row collided with a key a batch held");
    assert!(next.id > 52, "{}", next.id);

    let upserted = TestUser::insert_or_update(
        TestUser {
            id: next.id + 1,
            ..user("upserted@example.com", "Upserted", 30, true)
        },
        vec!["id"],
    )
    .await
    .expect("an upsert with a key failed");
    let last = user("last@example.com", "Last", 30, true)
        .save()
        .await
        .expect("a numbered row collided with a key an upsert held");
    assert!(last.id > upserted.id, "{} {}", last.id, upserted.id);

    let mixed = TestUser::insert_all(vec![
        user("mixed_a@example.com", "Numbered", 30, true),
        TestUser {
            id: 2000,
            ..user("mixed_given@example.com", "Given", 30, true)
        },
        user("mixed_b@example.com", "Numbered", 30, true),
    ])
    .await
    .expect("a mixed batch failed");
    let ids: Vec<i64> = mixed.iter().map(|row| row.id).collect();
    assert_eq!(ids[1], 2000);
    assert!(ids[0] > 0 && ids[2] > 0 && ids[0] != ids[2], "{ids:?}");
    for row in &mixed {
        let stored = TestUser::find(row.id)
            .await
            .unwrap()
            .expect("row not stored");
        assert_eq!(stored.email, row.email);
    }

    // A copy of a loaded row keeps its key, which the table already holds.
    assert!(TestUser::create(kept).await.is_err());
}

#[tokio::test]
async fn upsert_insert_or_update_and_on_conflict() {
    if !setup().await {
        return;
    }

    let inserted = TestUser::insert_or_update(
        TestUser {
            id: 1,
            ..user("upsert@example.com", "Initial Upsert", 28, true)
        },
        vec!["id"],
    )
    .await
    .expect("insert_or_update should insert when missing");
    assert_eq!(inserted.id, 1, "an explicit primary key is kept");
    assert_eq!(inserted.name, "Initial Upsert");

    let updated = TestUser::insert_or_update(
        TestUser {
            id: 1,
            ..user("upsert@example.com", "Updated Upsert", 29, false)
        },
        vec!["id"],
    )
    .await
    .expect("insert_or_update should update on conflict");
    assert_eq!(updated.id, 1);
    assert_eq!(updated.name, "Updated Upsert");
    assert_eq!(updated.age, 29);
    assert!(!updated.active, "every non-conflict column is overwritten");

    let selective = TestUser::on_conflict(vec!["id"])
        .update_columns(vec!["name", "age"])
        .insert(TestUser {
            id: 1,
            ..user("upsert@example.com", "Selective Update", 31, true)
        })
        .await
        .expect("on_conflict builder should update chosen columns");
    assert_eq!(selective.name, "Selective Update");
    assert_eq!(selective.age, 31);
    assert!(
        !selective.active,
        "columns outside update_columns keep their value"
    );

    let reloaded = TestUser::find(1)
        .await
        .expect("Reload failed")
        .expect("User should exist after upsert");
    assert_eq!(reloaded.name, "Selective Update");
    assert!(!reloaded.active);

    let quoted_payload = "Robert'); DROP TABLE test_users; --";
    let quoted = TestUser::insert_or_update(
        TestUser {
            id: 1,
            ..user("upsert@example.com", quoted_payload, 32, true)
        },
        vec!["id"],
    )
    .await
    .expect("upsert should treat quoted payload as data");
    assert_eq!(quoted.name, quoted_payload);
}

#[tideorm::model(table = "window_readings")]
pub struct WindowReading {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub sensor: String,
    pub value: Option<i64>,
}

/// A `lag`/`lead` default fills in only past the edge of the partition: a NULL
/// one row away stays NULL. MariaDB's `LAG` takes no default, so the MySQL
/// family renders it differently.
#[tokio::test]
async fn lag_and_lead_defaults_apply_only_past_the_partition_edge() {
    use serde_json::{Value, json};

    if !setup().await {
        return;
    }
    fresh_table("window_readings", |t| {
        t.id();
        t.string("sensor").not_null();
        t.big_integer("value").nullable();
    })
    .await;
    for (sensor, value) in [("a", Some(1)), ("a", None), ("a", Some(3)), ("b", Some(7))] {
        WindowReading {
            id: 0,
            sensor: sensor.to_string(),
            value,
        }
        .save()
        .await
        .expect("save failed");
    }

    let rows = WindowReading::query()
        .window(
            WindowFunction::new(
                WindowFunctionType::lag_with_raw_default("value", 1, "0"),
                "prev",
            )
            .partition_by("sensor")
            .order_by("id", Order::Asc),
        )
        .window(
            WindowFunction::new(
                WindowFunctionType::lead_with_raw_default("value", 1, "0"),
                "next",
            )
            .partition_by("sensor")
            .order_by("id", Order::Asc),
        )
        .order_asc("id")
        .get_json()
        .await
        .expect("window query failed");
    let neighbours: Vec<(Value, Value)> = rows
        .iter()
        .map(|row| (row["prev"].clone(), row["next"].clone()))
        .collect();
    assert_eq!(
        neighbours,
        [
            (json!(0), json!(null)),
            (json!(1), json!(3)),
            (json!(null), json!(0)),
            (json!(0), json!(0)),
        ]
    );
}

/// `execute_returning` needs an `UPDATE .. RETURNING`, which MySQL lacks and
/// MariaDB has only from 13.0: on both it is refused before anything is written.
#[tokio::test]
async fn execute_returning_returns_the_rows_or_writes_nothing() {
    if !setup().await {
        return;
    }
    seed_users(4).await;

    let returned = TestUser::update_all()
        .set("name", "Renamed")
        .where_eq("active", true)
        .execute_returning()
        .await;
    let renamed = TestUser::query()
        .where_eq("name", "Renamed")
        .count()
        .await
        .expect("count failed");
    if matches!(
        backend::DATABASE_TYPE,
        DatabaseType::MySQL | DatabaseType::MariaDB
    ) {
        assert!(
            matches!(returned, Err(Error::BackendNotSupported { .. })),
            "{returned:?}"
        );
        assert_eq!(renamed, 0, "nothing may be written");
    } else {
        let mut ids: Vec<i64> = returned
            .expect("execute_returning failed")
            .into_iter()
            .map(|user| {
                assert_eq!(user.name, "Renamed");
                user.id
            })
            .collect();
        ids.sort_unstable();
        assert_eq!(ids, [2, 4]);
        assert_eq!(renamed, 2);
    }
}

#[tokio::test]
async fn batch_update_filters_and_trusted_raw() {
    if !setup().await {
        return;
    }

    for i in 0..5 {
        user(
            &format!("batch-update-{i}@example.com"),
            &format!("Batch Update {i}"),
            24 + (i * 3),
            true,
        )
        .save()
        .await
        .expect("Failed to seed user for batch update");
    }

    let affected = TestUser::update_all()
        .set("active", false)
        .where_gt("age", 30)
        .execute()
        .await
        .expect("Batch update should succeed");
    assert_eq!(affected, 2, "ages 33 and 36");
    let inactive = TestUser::query()
        .where_eq("active", false)
        .count()
        .await
        .expect("Count inactive failed");
    assert_eq!(inactive, 2);

    let trusted_raw_affected = TestUser::update_all()
        .set_trusted_raw("name", "'trusted-batch-update'")
        .where_eq("id", 1)
        .execute()
        .await
        .expect("set_trusted_raw should execute trusted SQL");
    assert_eq!(trusted_raw_affected, 1);
    let renamed = TestUser::find_or_fail(1)
        .await
        .expect("Reload trusted raw update failed");
    assert_eq!(renamed.name, "trusted-batch-update");
}

/// `when` and `when_some` apply their condition only when asked, on a query
/// and on a batch update alike.
#[tokio::test]
async fn when_and_when_some_apply_only_when_asked() {
    if !setup().await {
        return;
    }

    // Ages 21 to 30, every even user active.
    seed_users(10).await;

    let filtered = TestUser::query()
        .when(true, |q| q.where_eq("active", true))
        .get()
        .await
        .expect("Query failed");
    assert_eq!(filtered.len(), 5);
    let unfiltered = TestUser::query()
        .when(false, |q| q.where_eq("active", true))
        .get()
        .await
        .expect("Query failed");
    assert_eq!(unfiltered.len(), 10);
    let users = TestUser::query()
        .when_some(Some(28), |q, age| q.where_gte("age", age))
        .get()
        .await
        .expect("Query failed");
    assert_eq!(users.len(), 3);

    let changed = TestUser::update_all()
        .where_eq("name", "User 01")
        .when(false, |update| update.set("age", 99))
        .when_some(Some(50), |update, age| update.set("age", age))
        .execute()
        .await
        .expect("conditional update failed");
    assert_eq!(changed, 1);
    let age: Option<i32> = TestUser::query()
        .where_eq("name", "User 01")
        .value("age")
        .await
        .expect("value failed");
    assert_eq!(age, Some(50));
}

#[tokio::test]
async fn callbacks_run_in_order() {
    if !setup().await {
        return;
    }

    CALLBACK_EVENTS.lock().unwrap().clear();
    let created = CallbackUser {
        id: 0,
        email: "UPPER@EXAMPLE.COM".into(),
        name: "Callback User".into(),
    }
    .save()
    .await
    .expect("Callback save should succeed");
    assert_eq!(created.email, "upper@example.com");
    assert_eq!(
        CALLBACK_EVENTS.lock().unwrap().clone(),
        [
            "before_validation",
            "after_validation",
            "before_save",
            "before_create",
            "after_create",
            "after_save"
        ]
    );

    CALLBACK_EVENTS.lock().unwrap().clear();
    let updated = CallbackUser {
        id: created.id,
        email: "SECOND@EXAMPLE.COM".into(),
        name: "Callback User Updated".into(),
    }
    .update()
    .await
    .expect("Callback update should succeed");
    assert_eq!(updated.email, "second@example.com");
    assert_eq!(
        CALLBACK_EVENTS.lock().unwrap().clone(),
        [
            "before_validation",
            "after_validation",
            "before_save",
            "before_update",
            "after_update",
            "after_save"
        ]
    );

    CALLBACK_EVENTS.lock().unwrap().clear();
    assert_eq!(
        updated
            .delete()
            .await
            .expect("Callback delete should succeed"),
        1
    );
    assert_eq!(
        CALLBACK_EVENTS.lock().unwrap().clone(),
        ["before_delete", "after_delete"]
    );
}

#[tokio::test]
async fn json_column_round_trips() {
    if !setup().await {
        return;
    }

    let metadata = serde_json::json!({
        "brand": "TechCorp",
        "features": ["fast", "lightweight"],
        "specs": {"ram": 16, "storage": 512}
    });
    TestProduct {
        id: 0,
        name: "Laptop".to_string(),
        category: "Electronics".to_string(),
        price: 999,
        metadata: Some(metadata.clone()),
    }
    .save()
    .await
    .expect("Failed to save product");
    TestProduct {
        id: 0,
        name: "Cable".to_string(),
        category: "Electronics".to_string(),
        price: 9,
        metadata: None,
    }
    .save()
    .await
    .expect("Failed to save product");

    let products = TestProduct::query()
        .where_eq("category", "Electronics")
        .order_by("price", Order::Desc)
        .get()
        .await
        .expect("Query failed");
    assert_eq!(products.len(), 2);
    assert_eq!(products[0].metadata, Some(metadata));
    assert_eq!(products[1].metadata, None);
}

/// A JSON `null` assigned or coalesced into an optional JSON column is stored
/// as JSON, and `None` as SQL `NULL`; the two read back apart.
#[tokio::test]
async fn json_assignment_distinguishes_json_null_from_option_none() {
    if !setup().await {
        return;
    }
    let product = TestProduct {
        id: 0,
        name: "Lamp".to_string(),
        category: "Home".to_string(),
        price: 20,
        metadata: Some(serde_json::json!({})),
    }
    .save()
    .await
    .expect("Failed to save product");
    let update = || TestProduct::query().where_eq("id", product.id).update_all();
    let metadata = || async {
        TestProduct::find(product.id)
            .await
            .expect("find failed")
            .expect("the product exists")
            .metadata
    };

    update()
        .set("metadata", serde_json::Value::Null)
        .execute()
        .await
        .unwrap();
    assert_eq!(metadata().await, Some(serde_json::Value::Null));
    update()
        .set("metadata", None::<serde_json::Value>)
        .execute()
        .await
        .unwrap();
    assert_eq!(metadata().await, None);
    update()
        .coalesce("metadata", Some(serde_json::Value::Null))
        .execute()
        .await
        .unwrap();
    assert_eq!(metadata().await, Some(serde_json::Value::Null));
}

/// The `eager_owners` and `eager_pets` tables, empty.
async fn fresh_eager_tables() {
    fresh_table("eager_owners", |t| {
        t.id();
        t.string("name").not_null();
    })
    .await;
    fresh_table("eager_pets", |t| {
        t.id();
        t.integer("owner_id").not_null();
        t.string("name").not_null();
    })
    .await;
}

/// The `linked_articles` and `linked_labels` tables, empty; each scenario
/// declares its own pivot table.
async fn fresh_linked_tables() {
    fresh_table("linked_articles", |t| {
        t.id();
        t.string("title").not_null();
    })
    .await;
    fresh_table("linked_labels", |t| {
        t.id();
        t.string("name").not_null();
    })
    .await;
}

/// The `tagged_rows` table, empty.
async fn fresh_tagged_rows() {
    fresh_table("tagged_rows", |t| {
        t.id();
        t.json("tags").not_null();
    })
    .await;
}

/// The `plain_json_docs` table, empty.
async fn fresh_plain_json_docs() {
    fresh_table("plain_json_docs", |t| {
        t.id();
        t.json("body").not_null();
    })
    .await;
}

/// The `uuid_keyed_codes` table, empty.
async fn fresh_uuid_keyed_codes() {
    fresh_table("uuid_keyed_codes", |t| {
        t.uuid("id").primary_key();
        t.string("code").not_null().unique();
        t.big_integer("hits").not_null();
    })
    .await;
}

#[tideorm::model(table = "typed_value_rows")]
pub struct TypedValueRow {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub uid: Uuid,
    pub day: NaiveDate,
    pub at: DateTime<Utc>,
    pub amount: Decimal,
    pub note: Option<String>,
    pub data: Vec<u8>,
    pub body: String,
}

async fn typed_value_rows() -> Vec<TypedValueRow> {
    fresh_table("typed_value_rows", |t| {
        t.id();
        t.uuid("uid").not_null();
        t.date("day").not_null();
        t.timestamptz("at").not_null();
        t.decimal_with("amount", 12, 2).not_null();
        t.string("note").nullable();
        t.binary("data").not_null();
        t.text("body").not_null();
    })
    .await;
    let mut rows = Vec::new();
    for (i, (year, note)) in [(1969, None), (2001, Some("b")), (2100, Some("c"))]
        .into_iter()
        .enumerate()
    {
        let at = NaiveDate::from_ymd_opt(year, 7, 20)
            .unwrap()
            .and_hms_micro_opt(20, 17, 40, 123_456)
            .unwrap()
            .and_utc();
        rows.push(
            TypedValueRow {
                id: 0,
                uid: Uuid::from_u128(0x7d44_4840_9dc0_11d1_b245_5ffd_ce74_fa00 + i as u128),
                day: at.date_naive(),
                at,
                amount: Decimal::new(1_000 + i as i64, 2),
                note: note.map(str::to_string),
                data: vec![0, 1, 2, 255, i as u8],
                body: format!("{:0>5}", i),
            }
            .save()
            .await
            .expect("failed to save a typed row"),
        );
    }
    rows
}

#[tokio::test]
async fn typed_values_round_trip_and_filter() {
    if !setup().await {
        return;
    }

    let rows = typed_value_rows().await;
    let first = TypedValueRow::find(rows[0].id)
        .await
        .expect("find failed")
        .expect("row should exist");
    // Microseconds, a pre-1970 instant and bytes all survive the round trip.
    assert_eq!(first.at, rows[0].at);
    assert_eq!(first.data, rows[0].data);

    let by = |query: QueryBuilder<TypedValueRow>| async move {
        let mut ids: Vec<i64> = query
            .get()
            .await
            .expect("typed filter failed")
            .into_iter()
            .map(|row| row.id)
            .collect();
        ids.sort_unstable();
        ids
    };
    // Native values bind as the column's type.
    assert_eq!(
        by(TypedValueRow::query().where_eq("uid", rows[1].uid)).await,
        [rows[1].id]
    );
    assert_eq!(
        by(TypedValueRow::query().where_in("uid", vec![rows[0].uid, rows[2].uid])).await,
        [rows[0].id, rows[2].id]
    );
    assert_eq!(
        by(TypedValueRow::query().where_gt("day", rows[0].day)).await,
        [rows[1].id, rows[2].id]
    );
    assert_eq!(
        by(TypedValueRow::query().where_between("at", rows[0].at, rows[1].at)).await,
        [rows[0].id, rows[1].id]
    );
    assert_eq!(
        by(TypedValueRow::query().where_eq("amount", Decimal::new(1_001, 2))).await,
        [rows[1].id]
    );
    // A NULL member of an IN list matches NULL rows; of a NOT IN list, it
    // keeps the non-NULL rows outside the list.
    assert_eq!(
        by(TypedValueRow::query().where_in("note", vec![Some("b"), None])).await,
        [rows[0].id, rows[1].id]
    );
    assert_eq!(
        by(TypedValueRow::query().where_not_in("note", vec![Some("b"), None])).await,
        [rows[2].id]
    );

    let moved = TypedValueRow::update_all()
        .set("uid", Uuid::nil())
        .set("amount", Decimal::new(99, 1))
        .where_eq("uid", rows[2].uid)
        .execute()
        .await
        .expect("typed batch update failed");
    assert_eq!(moved, 1);
    let updated = TypedValueRow::find(rows[2].id)
        .await
        .expect("find failed")
        .expect("row should exist");
    assert_eq!(updated.uid, Uuid::nil());
    assert_eq!(updated.amount, Decimal::new(99, 1));
}

/// A decimal column steps by a fraction, a `Decimal` or an `f64`, exactly
/// and in one statement, so a guarded decrement cannot overdraw it.
#[tokio::test]
async fn a_decimal_column_steps_by_a_fraction() {
    if !setup().await {
        return;
    }
    let rows = typed_value_rows().await;
    let charge = || {
        TypedValueRow::update_all()
            .decrement(TypedValueRow::AMOUNT, Decimal::new(675, 2))
            .where_eq(TypedValueRow::ID, rows[0].id)
            .where_gte(TypedValueRow::AMOUNT, Decimal::new(675, 2))
            .execute()
    };
    assert_eq!(charge().await.expect("decimal decrement failed"), 1);
    // 3.25 left: the guard keeps a second charge from running.
    assert_eq!(charge().await.expect("decimal decrement failed"), 0);
    TypedValueRow::update_all()
        .increment(TypedValueRow::AMOUNT, 0.5)
        .where_eq(TypedValueRow::ID, rows[0].id)
        .execute()
        .await
        .expect("float increment failed");
    let row = TypedValueRow::find(rows[0].id)
        .await
        .expect("find failed")
        .expect("row should exist");
    assert_eq!(row.amount, Decimal::new(375, 2));
}

#[tokio::test]
async fn get_json_reports_model_columns_as_the_model_does() {
    if !setup().await {
        return;
    }

    let rows = typed_value_rows().await;
    let json = TypedValueRow::query()
        .order_by("id", Order::Asc)
        .get_json()
        .await
        .expect("get_json failed");
    for (row, got) in rows.iter().zip(&json) {
        assert_eq!(got, &serde_json::to_value(row).unwrap());
    }

    // Raw SQL has no model; a text column still comes back verbatim.
    let raw = Database::raw_json("SELECT body FROM typed_value_rows ORDER BY id")
        .await
        .expect("raw_json failed");
    assert_eq!(raw[0]["body"], serde_json::json!("00000"));
}

#[tokio::test]
async fn model_queries_survive_a_column_added_under_them() {
    if !setup().await {
        return;
    }

    seed_users(3).await;
    assert_eq!(TestUser::query().get().await.expect("read failed").len(), 3);
    // A deploy adds a column the running code does not know yet.
    Database::execute("ALTER TABLE test_users ADD COLUMN nickname VARCHAR(20)")
        .await
        .expect("ALTER TABLE failed");
    assert_eq!(
        TestUser::query()
            .get()
            .await
            .expect("read after ALTER failed")
            .len(),
        3
    );
    let rows = TestUser::query().get_json().await.expect("get_json failed");
    assert!(rows[0].get("nickname").is_none(), "{:?}", rows[0]);
}

#[tokio::test]
async fn statements_past_the_bind_parameter_limit() {
    if !setup().await {
        return;
    }

    seed_users(3).await;
    // Past 65,535 placeholders, the most any backend binds in one statement.
    let ids: Vec<i64> = (1..=70_000).collect();
    let found = TestUser::query()
        .where_in("id", ids.clone())
        .count()
        .await
        .expect("a 70,000-id IN list failed");
    assert_eq!(found, 3);
    let none = TestUser::query()
        .where_not_in("id", ids)
        .count()
        .await
        .expect("a 70,000-id NOT IN list failed");
    assert_eq!(none, 0);

    // 40,000 text values: past SQLite's 32,766 parameters, which reads them
    // from one JSON value, as PostgreSQL does from one array.
    let mut emails: Vec<String> = (0..40_000)
        .map(|i| format!("nobody{i}@example.com"))
        .collect();
    emails.push("user2@example.com".to_string());
    let found = TestUser::query()
        .where_in("email", emails.clone())
        .get()
        .await
        .expect("a 40,000-value text IN list failed");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].email, "user2@example.com");
    let others = TestUser::query()
        .where_not_in("email", emails)
        .count()
        .await
        .expect("a 40,000-value text NOT IN list failed");
    assert_eq!(others, 2);

    // Four bound columns each (the database assigns the key): 8,500 rows bind
    // 34,000 parameters, past SQLite's 32,766, so the batch is split.
    let batch: Vec<TestUser> = (0..8_500)
        .map(|i| user(&format!("bulk{i}@example.com"), "Bulk", 30, i % 2 == 0))
        .collect();
    let inserted = TestUser::insert_all(batch)
        .await
        .expect("a batch past the parameter limit failed");
    assert_eq!(inserted.len(), 8_500);
    assert_eq!(TestUser::count().await.expect("count failed"), 8_503);
    // Returned in input order, each with the key its own row got.
    for (i, model) in inserted.iter().enumerate() {
        assert_eq!(model.email, format!("bulk{i}@example.com"));
    }
    assert!(inserted.windows(2).all(|pair| pair[0].id < pair[1].id));
    for model in [&inserted[0], &inserted[4_321], &inserted[8_499]] {
        let stored = TestUser::find(model.id)
            .await
            .expect("find failed")
            .expect("row should exist");
        assert_eq!(stored.email, model.email);
    }
}

#[tideorm::model(table = "validated_rows")]
pub struct ValidatedRow {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    #[validate(email)]
    pub email: String,
}

#[tokio::test]
async fn bulk_and_upsert_writes_are_validated() {
    if !setup().await {
        return;
    }

    fresh_table("validated_rows", |t| {
        t.id();
        t.string("email").not_null();
    })
    .await;
    let row = |email: &str| ValidatedRow {
        id: 0,
        email: email.to_string(),
    };
    assert!(
        ValidatedRow::insert_all(vec![row("a@example.com"), row("not an email")])
            .await
            .is_err()
    );
    assert!(
        ValidatedRow::on_conflict(vec!["id"])
            .insert(row("not an email"))
            .await
            .is_err()
    );
    assert_eq!(ValidatedRow::count().await.expect("count failed"), 0);
}

#[tideorm::model(table = "naive_timestamp_rows")]
pub struct NaiveTimestampRow {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub name: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

#[tokio::test]
async fn naive_timestamps_are_managed_like_utc_ones() {
    if !setup().await {
        return;
    }

    fresh_table("naive_timestamp_rows", |t| {
        t.id();
        t.string("name").not_null();
        t.timestamps_naive();
    })
    .await;
    let before = Utc::now().naive_utc() - chrono::TimeDelta::seconds(5);
    let saved = NaiveTimestampRow {
        id: 0,
        name: "a".into(),
        created_at: Default::default(),
        updated_at: Default::default(),
    }
    .save()
    .await
    .expect("save failed");
    assert!(saved.created_at > before, "{}", saved.created_at);
    assert!(saved.updated_at > before, "{}", saved.updated_at);
}

#[tokio::test]
async fn model_paginate_orders_by_primary_key() {
    if !setup().await {
        return;
    }

    seed_users(10).await;
    let first = TestUser::paginate(1, 5).await.expect("page 1 failed").items;
    // PostgreSQL moves a rewritten row to the end of its heap.
    TestUser::update_all()
        .set("name", "moved")
        .where_eq("id", first[2].id)
        .execute()
        .await
        .expect("update failed");
    let second = TestUser::paginate(2, 5).await.expect("page 2 failed").items;
    let ids: Vec<i64> = first.iter().chain(&second).map(|user| user.id).collect();
    assert_eq!(ids, (1..=10).collect::<Vec<_>>());
}

#[tokio::test]
async fn constraint_failures_keep_their_kind() {
    if !setup().await {
        return;
    }

    Database::execute("DROP TABLE IF EXISTS constraint_children")
        .await
        .expect("drop failed");
    Database::execute(
        "CREATE TABLE constraint_children (id INTEGER PRIMARY KEY, user_id BIGINT NOT NULL, \
         qty INTEGER NOT NULL CHECK (qty > 0), FOREIGN KEY (user_id) REFERENCES test_users(id))",
    )
    .await
    .expect("create failed");
    seed_users(1).await;
    let insert = |values: &str| {
        let sql = format!("INSERT INTO constraint_children (id, user_id, qty) VALUES ({values})");
        async move { Database::execute(&sql).await }
    };
    let orphan = insert("1, 999, 1")
        .await
        .expect_err("an orphan row inserted");
    assert_eq!(orphan.failure_kind(), DbFailureKind::ForeignKeyViolation);
    // TiDB parses a CHECK but enforces none unless `tidb_enable_check_constraint`
    // is set globally (off by default)
    if !skip_on(&[DatabaseServer::TiDb], "CHECK enforcement by default") {
        let zero = insert("2, 1, 0").await.expect_err("qty 0 passed its CHECK");
        assert_eq!(zero.failure_kind(), DbFailureKind::CheckViolation);
    }
    Database::execute("DROP TABLE constraint_children")
        .await
        .expect("drop failed");
}

/// Each driver classifies its own server's report of a failed statement.
#[tokio::test]
async fn statement_failures_keep_their_kind() {
    if !setup().await {
        return;
    }

    use tideorm::error::DbFailureKind;
    Database::execute("DROP TABLE IF EXISTS failure_kinds")
        .await
        .expect("drop failed");
    Database::execute(
        "CREATE TABLE failure_kinds (id INTEGER PRIMARY KEY, code VARCHAR(2) NOT NULL)",
    )
    .await
    .expect("create failed");
    Database::execute("INSERT INTO failure_kinds (id, code) VALUES (1, 'a')")
        .await
        .expect("insert failed");
    let mut cases = vec![
        (
            "INSERT INTO failure_kinds (id, code) VALUES (1, 'b')",
            DbFailureKind::UniqueViolation,
        ),
        (
            "INSERT INTO failure_kinds (id, code) VALUES (2, NULL)",
            DbFailureKind::NotNullViolation,
        ),
        (
            "SELECT missing_column FROM failure_kinds",
            DbFailureKind::UndefinedColumn,
        ),
        (
            "SELECT * FROM failure_kinds_missing",
            DbFailureKind::UndefinedTable,
        ),
        ("SELEC 1", DbFailureKind::SyntaxError),
    ];
    // SQLite keeps a value of any length in any column.
    if backend::DATABASE_TYPE != DatabaseType::SQLite {
        cases.push((
            "INSERT INTO failure_kinds (id, code) VALUES (2, 'abc')",
            DbFailureKind::InvalidValue,
        ));
    }
    for (sql, kind) in cases {
        let error = Database::execute(sql).await.expect_err(sql);
        assert_eq!(error.failure_kind(), kind, "{sql}: {error}");
    }
    Database::execute("DROP TABLE failure_kinds")
        .await
        .expect("drop failed");
}

#[tokio::test]
async fn json_containment_agrees_across_backends() {
    if !setup().await {
        return;
    }

    for (name, metadata) in [
        (
            "laptop",
            serde_json::json!({"brand": "Tech", "tags": ["fast", "light"], "specs": {"ram": 16, "ssd": true}}),
        ),
        (
            "cable",
            serde_json::json!({"brand": "Wire", "tags": ["long"], "specs": {"ram": 0}}),
        ),
        ("list", serde_json::json!([1, 2, 3])),
        ("scalar_tag", serde_json::json!({"tags": "fast"})),
        ("wrapped", serde_json::json!([{"k": 1}])),
        ("keyed", serde_json::json!({"k": 1})),
        ("word", serde_json::json!("a")),
    ] {
        TestProduct {
            id: 0,
            name: name.to_string(),
            category: "json".to_string(),
            price: 1,
            metadata: Some(metadata),
        }
        .save()
        .await
        .expect("failed to save product");
    }
    let names = |candidate: serde_json::Value| {
        product_names(TestProduct::query().where_json_contains("metadata", candidate))
    };
    assert_eq!(
        names(serde_json::json!({"brand": "Tech"})).await,
        ["laptop"]
    );
    assert_eq!(
        names(serde_json::json!({"tags": ["light"]})).await,
        ["laptop"]
    );
    assert_eq!(
        names(serde_json::json!({"specs": {"ssd": true}})).await,
        ["laptop"]
    );
    assert_eq!(
        names(serde_json::json!({"specs": {"ram": 16}})).await,
        ["laptop"]
    );
    assert_eq!(names(serde_json::json!([3, 1])).await, ["list"]);
    assert!(names(serde_json::json!({"brand": "Nope"})).await.is_empty());
    assert!(
        names(serde_json::json!({"tags": ["fast", "long"]}))
            .await
            .is_empty()
    );

    // Where MySQL's JSON_CONTAINS used to disagree: a scalar or an object only
    // matches its own kind below the top level, and only a scalar matches a
    // top-level array holding it.
    assert_eq!(
        names(serde_json::json!({"tags": "fast"})).await,
        ["scalar_tag"]
    );
    assert_eq!(names(serde_json::json!({"k": 1})).await, ["keyed"]);
    assert_eq!(names(serde_json::json!("a")).await, ["word"]);

    let contained_in = |target: serde_json::Value| {
        product_names(TestProduct::query().where_json_contained_by("metadata", target))
    };
    assert!(
        contained_in(serde_json::json!({"tags": ["fast", "slow"]}))
            .await
            .is_empty()
    );
    assert_eq!(
        contained_in(serde_json::json!(["a", "b", {"k": 1}])).await,
        ["word", "wrapped"]
    );
}

#[tokio::test]
async fn a_locked_read_check_write_does_not_oversell() {
    if !setup().await {
        return;
    }

    let id = user("stock@example.com", "Stock", 4, true)
        .save()
        .await
        .expect("save failed")
        .id;
    // Two requests each take 3 of the 4 at once. Unlocked, both read 4 and
    // both succeed; locked, the second waits for the first to commit.
    let take = move || {
        db().transaction(async move |_tx| {
            let mut row = TestUser::query()
                .where_eq("id", id)
                .lock_for_update()
                .first_or_fail()
                .await?;
            if row.age < 3 {
                return Ok(false);
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            row.age -= 3;
            row.update().await?;
            Ok(true)
        })
    };
    let (a, b) = tokio::join!(tokio::spawn(take()), tokio::spawn(take()));
    let shipped = [a.unwrap(), b.unwrap()]
        .into_iter()
        .map(|result| result.expect("a locked transaction failed"))
        .filter(|&shipped| shipped)
        .count();
    let left = TestUser::find(id)
        .await
        .expect("find failed")
        .expect("row should exist")
        .age;
    assert_eq!((shipped, left), (1, 1));
}

/// While another transaction holds a row locked, `skip_locked()` reads past
/// it and `nowait()` is refused at once with a retryable error.
#[tokio::test]
async fn a_held_row_lock_is_skipped_or_refused_at_once() {
    if !setup().await {
        return;
    }
    if backend::DATABASE_TYPE == DatabaseType::SQLite {
        println!("Skipping on SQLite, which has no row locks");
        return;
    }

    let mut ids = Vec::new();
    for name in ["held", "free"] {
        let saved = user(&format!("{name}@example.com"), name, 30, true)
            .save()
            .await
            .expect("save failed");
        ids.push(saved.id);
    }
    let held = ids[0];

    let (locked, on_locked) = tokio::sync::oneshot::channel();
    let (release, on_release) = tokio::sync::oneshot::channel::<()>();
    let holder = tokio::spawn(db().transaction(async move |_tx| {
        TestUser::query()
            .where_eq("id", held)
            .lock_for_update()
            .first_or_fail()
            .await?;
        let _ = locked.send(());
        let _ = on_release.await;
        Ok(())
    }));
    on_locked.await.expect("the holder locks its row");

    let free = TestUser::query()
        .where_in("id", ids.clone())
        .order_asc("id")
        .lock_for_update()
        .skip_locked()
        .get()
        .await;
    if on(DatabaseServer::TiDb) {
        // TiDB would ignore SKIP LOCKED and hand out the held row.
        let error = free.expect_err("skip_locked() is refused on TiDB");
        assert!(error.to_string().contains("SKIP LOCKED"), "{error}");
    } else {
        let free: Vec<i64> = free
            .expect("skip_locked() reads the free rows")
            .into_iter()
            .map(|user| user.id)
            .collect();
        assert_eq!(free, [ids[1]]);
    }

    // In a transaction: TiDB's locking read outside one takes no lock.
    let locked = |share: bool| async move {
        db().transaction(async move |_tx| {
            let query = TestUser::query().where_eq("id", held);
            let query = if share {
                query.lock_for_share()
            } else {
                query.lock_for_update()
            };
            query.nowait().first().await
        })
        .await
    };
    let mut refusals = vec![("lock_for_update", locked(false).await)];
    // TiDB refuses a shared lock outright unless its no-op functions are on,
    // and CockroachDB takes none under SERIALIZABLE, so the read waits.
    if !on(DatabaseServer::TiDb) && !on(DatabaseServer::CockroachDb) {
        refusals.push(("lock_for_share", locked(true).await));
    }
    for (lock, refused) in refusals {
        let error = refused.expect_err(lock);
        assert_eq!(
            error.failure_kind(),
            DbFailureKind::LockNotAvailable,
            "{lock}: {error}"
        );
        assert!(error.is_retryable(), "{lock}: {error}");
    }

    let _ = release.send(());
    holder
        .await
        .unwrap()
        .expect("the holder's transaction commits");
}

#[tideorm::model(table = "stamped_accounts")]
pub struct StampedAccount {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub email: String,
    pub plan: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[tideorm::model(table = "stamped_settings")]
pub struct StampedSetting {
    #[tideorm(primary_key)]
    pub key: String,
    pub value: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[tokio::test]
async fn managed_timestamps_survive_upserts_and_request_bodies() {
    if !setup().await {
        return;
    }

    fresh_table("stamped_accounts", |t| {
        t.id();
        t.string("email").not_null().unique();
        t.string("plan").not_null();
        t.timestamps();
    })
    .await;
    fresh_table("stamped_settings", |t| {
        t.string("key").primary_key();
        t.string("value").not_null();
        t.timestamps();
    })
    .await;
    let pause = || tokio::time::sleep(std::time::Duration::from_millis(20));

    // A request body may leave the managed timestamps out.
    let body: StampedAccount =
        serde_json::from_str(r#"{"email": "a@example.com", "plan": "free"}"#).unwrap();
    let original = body.save().await.expect("save failed");
    let created_at = original.created_at;
    pause().await;

    // An update from a body that names created_at keeps the stored one.
    let body = format!(
        r#"{{"id": {}, "email": "a@example.com", "plan": "pro", "created_at": "2001-01-01T00:00:00Z"}}"#,
        original.id
    );
    let updated = serde_json::from_str::<StampedAccount>(&body)
        .unwrap()
        .update()
        .await
        .expect("update failed");
    assert_eq!(updated.created_at, created_at);
    assert!(updated.updated_at > original.updated_at);

    // Both upsert forms keep an existing row's creation time.
    let incoming = || StampedAccount {
        email: "a@example.com".into(),
        plan: "team".into(),
        ..Default::default()
    };
    StampedAccount::insert_or_update(incoming(), vec!["email"])
        .await
        .expect("upsert failed");
    StampedAccount::on_conflict(vec!["email"])
        .update_all_except(vec!["email"])
        .insert(incoming())
        .await
        .expect("upsert failed");
    let stored = StampedAccount::find(original.id)
        .await
        .expect("find failed")
        .expect("row should exist");
    assert_eq!(
        (stored.plan.as_str(), stored.created_at),
        ("team", created_at)
    );

    // A natural-key upsert stamps its insert instead of writing the epoch.
    let setting = |value: &str| StampedSetting {
        key: "theme".into(),
        value: value.into(),
        ..Default::default()
    };
    let first = StampedSetting::insert_or_update(setting("dark"), vec!["key"])
        .await
        .expect("upsert failed");
    assert_ne!(first.created_at, DateTime::<Utc>::default());
    pause().await;
    let second = StampedSetting::insert_or_update(setting("light"), vec!["key"])
        .await
        .expect("upsert failed");
    assert_eq!(second.value, "light");
    assert_eq!(second.created_at, first.created_at);
    assert!(second.updated_at > first.updated_at);
}

#[tokio::test]
async fn a_cached_read_does_not_outlive_a_commit() {
    use std::time::Duration;
    use tideorm::cache::{CacheConfig, QueryCache};

    if !setup().await {
        return;
    }

    let id = user("cached@example.com", "Before", 30, true)
        .save()
        .await
        .expect("save failed")
        .id;
    let previous = QueryCache::global().config();
    QueryCache::init_global(CacheConfig::default().enabled(true));
    let cached_name = move || async move {
        TestUser::query()
            .where_eq("id", id)
            .cache(Duration::from_secs(60))
            .first()
            .await
            .expect("read failed")
            .expect("row should exist")
            .name
    };
    assert_eq!(cached_name().await, "Before");

    let writer = tokio::spawn(db().transaction(async move |_tx| {
        let mut row = TestUser::find(id).await?.expect("row should exist");
        row.name = "After".into();
        row.update().await?;
        // Meanwhile other requests read, and cache, the row as last committed.
        tokio::time::sleep(Duration::from_millis(300)).await;
        Ok(())
    }));
    tokio::time::sleep(Duration::from_millis(100)).await;
    let during = cached_name().await;
    writer
        .await
        .expect("writer panicked")
        .expect("transaction failed");
    let after = cached_name().await;
    QueryCache::init_global(previous);
    assert_eq!(after, "After", "read {during:?} while the write was open");
}

#[tideorm::model(table = "plain_json_docs")]
pub struct PlainJsonDoc {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub body: serde_json::Value,
}

/// `where_eq`, `where_not`, `where_in` and `where_not_in` on a JSON column
/// compare documents: PostgreSQL has no `=` for `json` and failed, and MySQL
/// compared the document with a string and matched nothing.
#[tokio::test]
async fn equality_filters_compare_json_documents() {
    use serde_json::json;

    if !setup().await {
        return;
    }
    fresh_plain_json_docs().await;
    for body in [json!({"a": 1, "b": [1, 2]}), json!({"a": 2}), json!([1, 2])] {
        PlainJsonDoc { id: 0, body }
            .save()
            .await
            .expect("save failed");
    }
    let count = |query: QueryBuilder<PlainJsonDoc>| async move {
        query.count().await.expect("json equality filter failed")
    };

    assert_eq!(
        count(PlainJsonDoc::query().where_eq("body", json!({"a": 1, "b": [1, 2]}))).await,
        1
    );
    assert_eq!(
        count(PlainJsonDoc::query().where_not("body", json!({"a": 2}))).await,
        2
    );
    assert_eq!(
        count(PlainJsonDoc::query().where_in("body", [json!({"a": 2}), json!([1, 2])])).await,
        2
    );
    assert_eq!(
        count(PlainJsonDoc::query().where_not_in("body", [json!({"a": 2}), json!([1, 2])])).await,
        1
    );
    // An array's order is part of the document.
    assert_eq!(
        count(PlainJsonDoc::query().where_eq("body", json!([2, 1]))).await,
        0
    );

    // The JSON filters join an OR group like any other.
    assert_eq!(
        count(
            PlainJsonDoc::query()
                .or_where_json_contains("body", json!({"a": 2}))
                .or_where_json_key_exists("body", "b")
        )
        .await,
        2
    );

    // A document stored with its keys in another order, and a number
    // written as `1.0`, is the same document; SQLite compared the text.
    Database::execute(r#"INSERT INTO plain_json_docs (body) VALUES ('{"b": [1, 2], "a": 1.0}')"#)
        .await
        .expect("insert failed");
    assert_eq!(
        count(PlainJsonDoc::query().where_eq("body", json!({"a": 1, "b": [1, 2]}))).await,
        2
    );
    assert_eq!(
        count(PlainJsonDoc::query().where_not("body", json!({"a": 1, "b": [1, 2]}))).await,
        2
    );
}

/// A `json` column (`t.json(..)`), which PostgreSQL gives none of the `jsonb`
/// operators, in both directions of containment.
#[tokio::test]
async fn json_operators_work_on_a_plain_json_column() {
    use serde_json::json;

    if !setup().await {
        return;
    }

    fresh_plain_json_docs().await;
    for body in [
        json!({"a": 1}),
        json!({"a": 1, "b": 2}),
        json!([1, 2]),
        json!({"a": "x%y"}),
        json!(1),
    ] {
        PlainJsonDoc { id: 0, body }
            .save()
            .await
            .expect("save failed");
    }
    let ids = |query: QueryBuilder<PlainJsonDoc>| async move {
        let mut ids: Vec<i64> = query
            .get()
            .await
            .expect("json filter failed")
            .into_iter()
            .map(|doc| doc.id)
            .collect();
        ids.sort_unstable();
        ids
    };
    let contains = |value| ids(PlainJsonDoc::query().where_json_contains("body", value));
    let within = |value| ids(PlainJsonDoc::query().where_json_contained_by("body", value));

    assert_eq!(contains(json!({"a": 1})).await, [1, 2]);
    assert_eq!(contains(json!([1])).await, [3]);
    assert_eq!(within(json!({"a": 1, "b": 2, "c": 3})).await, [1, 2]);
    // An array holds a bare scalar only at the top level.
    assert_eq!(within(json!([2, 1, 3])).await, [3, 5]);
    // Text is compared as a value, never as a LIKE pattern.
    assert!(within(json!({"a": "xzy"})).await.is_empty());
    assert_eq!(within(json!({"a": "x%y", "z": 0})).await, [4]);
    assert_eq!(
        ids(PlainJsonDoc::query().where_json_key_exists("body", "b")).await,
        [2]
    );
    assert_eq!(
        ids(PlainJsonDoc::query().where_json_path_exists("body", "$.a")).await,
        [1, 2, 4]
    );

    // An object or a string is set as that JSON value, not as its text.
    for (id, value, body) in [
        (1, json!(9), json!({"a": 9})),
        (
            2,
            json!({"c": [1, "x"]}),
            json!({"a": {"c": [1, "x"]}, "b": 2}),
        ),
        (4, json!("text"), json!({"a": "text"})),
    ] {
        let moved = PlainJsonDoc::update_all()
            .json_set("body", "$.a", value)
            .where_eq("id", id)
            .execute()
            .await
            .expect("json_set failed");
        assert_eq!(moved, 1);
        let doc = PlainJsonDoc::find(id)
            .await
            .expect("find failed")
            .expect("row should exist");
        assert_eq!(doc.body, body);
    }
}

#[tideorm::model(table = "uuid_keyed_codes")]
pub struct UuidKeyedCode {
    #[tideorm(primary_key)]
    pub id: Uuid,
    pub code: String,
    pub hits: i64,
}

#[tokio::test]
async fn an_unset_uuid_key_is_generated_on_insert() {
    if !setup().await {
        return;
    }

    fresh_uuid_keyed_codes().await;
    let code = |code: &str, hits: i64| UuidKeyedCode {
        id: Uuid::nil(),
        code: code.to_string(),
        hits,
    };

    // A nil key used to be stored as-is, so the second such row collided.
    let first = code("a", 1).save().await.expect("first save failed");
    let second = code("b", 1).save().await.expect("second save failed");
    assert!(!first.id.is_nil() && first.id != second.id);

    let upserted = UuidKeyedCode::insert_or_update(code("a", 2), vec!["code"])
        .await
        .expect("upsert failed");
    assert_eq!((upserted.id, upserted.hits), (first.id, 2));

    let kept = Uuid::new_v4();
    let given = UuidKeyedCode {
        id: kept,
        ..code("e", 1)
    }
    .save()
    .await
    .expect("save failed");
    assert_eq!(given.id, kept);
}

#[tideorm::model(table = "camel_owners", hidden = "password_hash")]
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CamelOwner {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub display_name: String,
    pub password_hash: String,
    #[tideorm(has_many = "CamelPet", foreign_key = "owner_id")]
    #[serde(default)]
    pub pets: HasMany<CamelPet>,
}

#[tideorm::model(table = "camel_pets")]
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CamelPet {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub owner_id: i64,
    pub pet_name: String,
}

/// A model that derives `Serialize` itself with renamed keys: TideORM has to
/// find its fields under the keys serde writes, not under their names.
#[tokio::test]
async fn renamed_serde_keys_keep_hidden_fields_hidden_and_children_attached() {
    use tideorm::model::NestedSave;

    if !setup().await {
        return;
    }

    fresh_table("camel_owners", |t| {
        t.id();
        t.string("display_name").not_null();
        t.string("password_hash").not_null();
    })
    .await;
    fresh_table("camel_pets", |t| {
        t.id();
        t.big_integer("owner_id").not_null();
        t.string("pet_name").not_null();
    })
    .await;

    let owner = CamelOwner {
        id: 0,
        display_name: "Ada".into(),
        password_hash: "secret-hash".into(),
        pets: Default::default(),
    };
    let pets = vec![
        CamelPet {
            id: 0,
            owner_id: 0,
            pet_name: "Rex".into(),
        },
        CamelPet {
            id: 0,
            owner_id: 0,
            pet_name: "Tom".into(),
        },
    ];
    let (owner, pets) = owner
        .save_with_many(pets, "owner_id")
        .await
        .expect("nested save failed");
    assert!(pets.iter().all(|pet| pet.owner_id == owner.id), "{pets:?}");

    let json = owner.to_json(None);
    assert_eq!(json["displayName"], "Ada");
    assert!(json.get("passwordHash").is_none(), "{json}");

    let loaded = CamelOwner::query()
        .with("pets")
        .first()
        .await
        .expect("eager load failed")
        .expect("row should exist");
    assert_eq!(loaded.pets.get_cached().map(|pets| pets.len()), Some(2));

    // Any query method shapes the root query of an eager load.
    let shaped = CamelOwner::query()
        .with("pets")
        .query(|query| {
            query
                .where_starts_with("display_name", "Ad")
                .order_desc("id")
        })
        .get()
        .await
        .expect("shaped eager load failed");
    assert_eq!(shaped.len(), 1);
    assert_eq!(shaped[0].pets.get_cached().map(|pets| pets.len()), Some(2));
}

#[tideorm::model(table = "unsigned_keyed_rows")]
pub struct UnsignedKeyedRow {
    #[tideorm(primary_key)]
    pub id: u64,
    pub label: String,
}

/// A `u64` past `i64::MAX`, such as a key or filter read from a request,
/// matches nothing instead of failing on the SQLite and PostgreSQL drivers.
#[tokio::test]
async fn unsigned_values_past_i64_max_match_nothing() {
    if !setup().await {
        return;
    }

    seed_users(3).await;
    fresh_table("unsigned_keyed_rows", |t| {
        t.big_integer("id").primary_key();
        t.string("label").not_null();
    })
    .await;

    let huge = u64::MAX;
    assert!(
        UnsignedKeyedRow::find(huge)
            .await
            .expect("find failed")
            .is_none()
    );
    assert!(!UnsignedKeyedRow::exists(huge).await.expect("exists failed"));

    let users = TestUser::query().where_eq("id", huge).get().await;
    assert!(users.expect("where_eq failed").is_empty());
    // CockroachDB reads a list's values as the column's type, unless the
    // decimal standing for the value is cast.
    let users = TestUser::query().where_in("id", vec![1, huge]).get().await;
    assert_eq!(users.expect("where_in failed").len(), 1);
    let below = TestUser::query().where_lt("id", huge).count().await;
    assert_eq!(below.expect("where_lt failed"), 3);

    let error = TestUser::paginate(1, huge)
        .await
        .expect_err("a page size past i64::MAX must be rejected");
    assert!(matches!(error, Error::Validation { .. }), "{error:?}");
    let page = TestUser::paginate(2, 2).await.expect("paginate failed");
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.total, 3);
}

#[tideorm::model(table = "unsigned_counters")]
pub struct UnsignedCounter {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub tiny: i8,
    pub byte: u8,
    pub short: u16,
    pub word: u32,
    pub hits: u64,
}

/// Every integer width round-trips at its extremes on every backend, through
/// the columns migrations create for it; a `u64` past `i64::MAX` is stored
/// only by MySQL's unsigned column and refused, with nothing written, where
/// the column is signed. A batch update that would leave a value the field
/// cannot hold fails and leaves the row as it was: TideORM checks the field's
/// range on SQLite and PostgreSQL, whose columns can be wider than the field,
/// and the MySQL family's columns, the field's own width, refuse it.
#[tokio::test]
async fn integers_of_every_width_round_trip() {
    if !setup().await {
        return;
    }

    use tideorm::migration::ColumnType;
    fresh_table("unsigned_counters", |t| {
        t.id();
        t.column("tiny", ColumnType::TinyInteger).not_null();
        t.column("byte", ColumnType::TinyUnsigned).not_null();
        t.column("short", ColumnType::SmallUnsigned).not_null();
        t.column("word", ColumnType::Unsigned).not_null();
        t.column("hits", ColumnType::BigUnsigned).not_null();
    })
    .await;
    let counter = |hits| UnsignedCounter {
        id: 0,
        tiny: i8::MIN,
        byte: u8::MAX,
        short: u16::MAX,
        word: u32::MAX,
        hits,
    };
    let largest_signed = i64::MAX as u64;

    let saved = counter(largest_signed).save().await.expect("save failed");
    let found = UnsignedCounter::find(saved.id)
        .await
        .expect("find failed")
        .expect("the row was stored");
    assert_eq!(
        (found.tiny, found.byte, found.short, found.word, found.hits),
        (i8::MIN, u8::MAX, u16::MAX, u32::MAX, largest_signed)
    );
    let batch = UnsignedCounter::insert_all(vec![counter(1), counter(2)])
        .await
        .expect("insert_all failed");
    assert_eq!(batch.iter().map(|row| row.hits).collect::<Vec<_>>(), [1, 2]);
    let matching = UnsignedCounter::query()
        .where_eq("word", u32::MAX)
        .where_eq("byte", u8::MAX)
        .count()
        .await
        .expect("count failed");
    assert_eq!(matching, 3);

    let past_signed = counter(u64::MAX).save().await;
    let stored = UnsignedCounter::query()
        .where_eq("hits", u64::MAX)
        .count()
        .await
        .expect("count failed");
    if matches!(
        backend::DATABASE_TYPE,
        DatabaseType::MySQL | DatabaseType::MariaDB
    ) {
        assert_eq!(past_signed.expect("MySQL stores a u64").hits, u64::MAX);
        assert_eq!(stored, 1);
    } else {
        assert!(past_signed.is_err(), "{past_signed:?}");
        assert_eq!(stored, 0, "nothing may be written");
    }

    let id = saved.id;
    let read = move || async move {
        let row = UnsignedCounter::find(id)
            .await
            .expect("find failed")
            .expect("the row was stored");
        (row.tiny, row.byte, row.short, row.word, row.hits)
    };
    let update = || UnsignedCounter::query().where_eq("id", id).update_all();
    for (name, refused) in [
        ("set past i8", update().set("tiny", 128)),
        ("set past u8", update().set("byte", 256)),
        ("set below u16", update().set("short", -1)),
        (
            "set past u32",
            update().set("word", i64::from(u32::MAX) + 1),
        ),
        ("set below u64", update().set("hits", -1)),
        ("decrement below i8", update().decrement("tiny", 1)),
        ("increment past u8", update().increment("byte", 1)),
        ("increment past u16", update().increment("short", 1)),
        ("increment past u32", update().increment("word", 1)),
        ("multiply past u8", update().multiply("byte", 1.5)),
        ("multiply past u64", update().multiply("hits", 2.5)),
        ("divide past u16", update().divide("short", 0.5)),
    ] {
        assert!(refused.execute().await.is_err(), "{name} was written");
        assert_eq!(
            read().await,
            (i8::MIN, u8::MAX, u16::MAX, u32::MAX, largest_signed),
            "{name} changed the row"
        );
    }
    let decremented = update().decrement("byte", 5).execute().await;
    assert_eq!(decremented.expect("decrement failed"), 1);
    assert_eq!(read().await.1, u8::MAX - 5);
}

#[tideorm::model(table = "linked_articles")]
pub struct LinkedArticle {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub title: String,
    #[tideorm(
        has_many_through = "LinkedLabel",
        pivot = "linked_article_labels",
        foreign_key = "article_id",
        related_key = "label_id"
    )]
    pub labels: HasManyThrough<LinkedLabel, LinkedArticleLabel>,
}

#[tideorm::model(table = "linked_labels")]
pub struct LinkedLabel {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub name: String,
}

#[tideorm::model(table = "linked_article_labels")]
pub struct LinkedArticleLabel {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub article_id: i64,
    pub label_id: i64,
}

/// Attaching a missing pair from many tasks at once against a unique pivot
/// key, attaching it again, and attaching other pairs at the same time each
/// store one row and report no error; MySQL used to deadlock on the first.
#[tokio::test]
async fn attach_stores_one_pivot_row_even_when_calls_race() {
    if !setup().await {
        return;
    }

    fresh_linked_tables().await;
    fresh_table("linked_article_labels", |t| {
        t.id();
        t.big_integer("article_id").not_null();
        t.big_integer("label_id").not_null();
        t.unique_index(&["article_id", "label_id"]);
    })
    .await;
    let article = LinkedArticle {
        id: 0,
        title: "Release notes".into(),
        labels: Default::default(),
    }
    .save()
    .await
    .expect("save article failed");
    let label = LinkedLabel {
        id: 0,
        name: "news".into(),
    }
    .save()
    .await
    .expect("save label failed");

    let mut racing = tokio::task::JoinSet::new();
    for _ in 0..8 {
        let labels = article.labels.clone();
        racing.spawn(async move { labels.attach(label.id).await });
    }
    while let Some(result) = racing.join_next().await {
        result
            .expect("attach task panicked")
            .expect("racing attach of a missing pair failed");
    }
    article
        .labels
        .attach(label.id)
        .await
        .expect("attaching an attached pair failed");
    assert_eq!(
        LinkedArticleLabel::query()
            .count()
            .await
            .expect("count failed"),
        1
    );

    // Different pairs landing in the same stretch of the unique index.
    let mut others = Vec::new();
    for name in ["a", "b", "c", "d"] {
        let other = LinkedLabel {
            id: 0,
            name: name.into(),
        }
        .save()
        .await
        .expect("save label failed");
        others.push(other.id);
    }
    let mut racing = tokio::task::JoinSet::new();
    for id in others {
        let labels = article.labels.clone();
        racing.spawn(async move { labels.attach(id).await });
    }
    while let Some(result) = racing.join_next().await {
        result
            .expect("attach task panicked")
            .expect("racing attach of another pair failed");
    }

    let labels = article.labels.load().await.expect("load failed");
    assert_eq!(labels.len(), 5);
}

/// `attach` fails when another unique key of the pivot keeps the pair out,
/// here a label that may belong to one article only, instead of reporting
/// success without linking anything: neither PostgreSQL's and SQLite's
/// conflict clause nor MySQL's refused duplicate may pass for a lost race.
/// `sync` fails the same way.
#[tokio::test]
async fn attach_fails_when_another_unique_key_refuses_the_pair() {
    if !setup().await {
        return;
    }
    fresh_linked_tables().await;
    fresh_table("linked_article_labels", |t| {
        t.id();
        t.big_integer("article_id").not_null();
        t.big_integer("label_id").not_null();
        t.unique_index(&["label_id"]);
    })
    .await;
    let mut articles = Vec::new();
    for title in ["first", "second"] {
        articles.push(
            LinkedArticle {
                id: 0,
                title: title.into(),
                labels: Default::default(),
            }
            .save()
            .await
            .expect("save article failed"),
        );
    }
    let label = LinkedLabel {
        id: 0,
        name: "news".into(),
    }
    .save()
    .await
    .expect("save label failed");

    articles[0]
        .labels
        .attach(label.id)
        .await
        .expect("the first attach failed");
    assert!(articles[1].labels.attach(label.id).await.is_err());
    assert!(articles[1].labels.sync(vec![label.id]).await.is_err());
    let links: Vec<i64> = LinkedArticleLabel::query()
        .pluck("article_id")
        .await
        .expect("pluck failed");
    assert_eq!(links, vec![articles[0].id]);
}

/// `attach_many` and `sync` write several pairs with one statement, skip the
/// pairs already linked, and fail, linking none of the batch, when another
/// unique key of the pivot keeps one pair out.
#[tokio::test]
async fn batched_attaches_fail_when_another_unique_key_refuses_a_pair() {
    if !setup().await {
        return;
    }
    fresh_linked_tables().await;
    fresh_table("linked_article_labels", |t| {
        t.id();
        t.big_integer("article_id").not_null();
        t.big_integer("label_id").not_null();
        t.unique_index(&["label_id"]);
    })
    .await;
    let mut articles = Vec::new();
    for title in ["first", "second"] {
        articles.push(
            LinkedArticle {
                id: 0,
                title: title.into(),
                labels: Default::default(),
            }
            .save()
            .await
            .expect("save article failed"),
        );
    }
    let mut labels = Vec::new();
    for name in ["a", "b", "c"] {
        let label = LinkedLabel {
            id: 0,
            name: name.into(),
        }
        .save()
        .await
        .expect("save label failed");
        labels.push(label.id);
    }
    let links = || async {
        let mut links: Vec<(i64, i64)> = LinkedArticleLabel::query()
            .get()
            .await
            .expect("pivot read failed")
            .into_iter()
            .map(|link| (link.article_id, link.label_id))
            .collect();
        links.sort_unstable();
        links
    };
    let (first, second) = (articles[0].id, articles[1].id);

    for _ in 0..2 {
        articles[0]
            .labels
            .attach_many(labels[..2].to_vec())
            .await
            .expect("attach_many failed");
    }
    assert_eq!(links().await, [(first, labels[0]), (first, labels[1])]);

    // `b` may belong to the first article only.
    let refused = vec![labels[2], labels[1]];
    assert!(
        articles[1]
            .labels
            .attach_many(refused.clone())
            .await
            .is_err()
    );
    assert!(articles[1].labels.sync(refused).await.is_err());
    assert_eq!(links().await, [(first, labels[0]), (first, labels[1])]);

    articles[1]
        .labels
        .sync(vec![labels[2]])
        .await
        .expect("sync failed");
    articles[0]
        .labels
        .sync(labels[..2].iter().rev().copied())
        .await
        .expect("sync of linked pairs failed");
    assert_eq!(
        links().await,
        [(first, labels[0]), (first, labels[1]), (second, labels[2])]
    );
}

#[tideorm::model(table = "binned_articles")]
pub struct BinnedArticle {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub title: String,
    #[tideorm(
        has_many_through = "LinkedLabel",
        pivot = "binned_article_labels",
        foreign_key = "article_id",
        related_key = "label_id"
    )]
    pub labels: HasManyThrough<LinkedLabel, BinnedArticleLabel>,
}

#[tideorm::model(table = "binned_article_labels", soft_delete)]
pub struct BinnedArticleLabel {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub article_id: i64,
    pub label_id: i64,
    pub deleted_at: Option<DateTime<Utc>>,
}

/// A soft-deleted pivot row unlinks its pair for every read, `attach()`
/// brings it back, and `sync()` clears it with the live rows.
#[tokio::test]
async fn a_soft_deleted_pivot_row_unlinks_its_pair() {
    if !setup().await {
        return;
    }

    fresh_table("binned_articles", |t| {
        t.id();
        t.string("title").not_null();
    })
    .await;
    fresh_table("linked_labels", |t| {
        t.id();
        t.string("name").not_null();
    })
    .await;
    fresh_table("binned_article_labels", |t| {
        t.id();
        t.big_integer("article_id").not_null();
        t.big_integer("label_id").not_null();
        t.soft_deletes();
        t.unique_index(&["article_id", "label_id"]);
    })
    .await;
    let article = BinnedArticle {
        id: 0,
        title: "Release notes".into(),
        labels: Default::default(),
    }
    .save()
    .await
    .expect("save article failed");
    let mut label_ids = Vec::new();
    for name in ["news", "draft"] {
        let label = LinkedLabel {
            id: 0,
            name: name.into(),
        }
        .save()
        .await
        .expect("save label failed");
        label_ids.push(label.id);
    }
    let (news, draft) = (label_ids[0], label_ids[1]);
    for id in [news, draft] {
        article.labels.attach(id).await.expect("attach failed");
    }

    let names = |labels: Vec<LinkedLabel>| {
        let mut names: Vec<String> = labels.into_iter().map(|label| label.name).collect();
        names.sort();
        names
    };
    let pivot_rows = || async {
        BinnedArticleLabel::query()
            .with_trashed()
            .count()
            .await
            .expect("pivot count failed")
    };

    BinnedArticleLabel::query()
        .where_eq("label_id", news)
        .soft_delete()
        .await
        .expect("soft delete failed");
    assert_eq!(
        names(article.labels.load().await.expect("load failed")),
        ["draft"]
    );
    assert_eq!(article.labels.count().await.expect("count failed"), 1);
    let eager = BinnedArticle::query()
        .with("labels")
        .first()
        .await
        .expect("eager load failed")
        .expect("row should exist");
    assert_eq!(
        eager
            .labels
            .get_cached()
            .map(|labels| names(labels.to_vec())),
        Some(vec!["draft".to_string()])
    );

    // Attaching the pair again restores its row instead of adding one.
    article.labels.attach(news).await.expect("re-attach failed");
    assert_eq!(
        names(article.labels.load().await.expect("load failed")),
        ["draft", "news"]
    );
    assert_eq!(pivot_rows().await, 2);

    // So does attaching several together.
    BinnedArticleLabel::query()
        .where_in("label_id", vec![news, draft])
        .soft_delete()
        .await
        .expect("soft delete failed");
    article
        .labels
        .attach_many(vec![draft, news])
        .await
        .expect("re-attach of both failed");
    assert_eq!(
        names(article.labels.load().await.expect("load failed")),
        ["draft", "news"]
    );
    assert_eq!(pivot_rows().await, 2);
    assert_eq!(article.labels.count().await.expect("count failed"), 2);

    // A pivot row whose related row is gone counts no more than it loads.
    LinkedLabel::query()
        .where_eq("id", draft)
        .delete()
        .await
        .expect("delete label failed");
    assert_eq!(
        names(article.labels.load().await.expect("load failed")),
        ["news"]
    );
    assert_eq!(article.labels.count().await.expect("count failed"), 1);

    BinnedArticleLabel::query()
        .where_eq("label_id", news)
        .soft_delete()
        .await
        .expect("soft delete failed");
    article.labels.sync(vec![news]).await.expect("sync failed");
    assert_eq!(
        names(article.labels.load().await.expect("load failed")),
        ["news"]
    );
    assert_eq!(pivot_rows().await, 1);

    article
        .labels
        .sync(Vec::<i64>::new())
        .await
        .expect("sync to nothing failed");
    assert!(article.labels.load().await.expect("load failed").is_empty());
    assert_eq!(pivot_rows().await, 0);
}

/// On a soft-delete model every read leaves trashed rows out, `find` included,
/// and every delete marks the row; `restore` brings a trashed row back and
/// `force_delete` removes it.
#[tokio::test]
async fn soft_delete_models_hide_and_mark_rather_than_remove() {
    use tideorm::SoftDelete;

    if !setup().await {
        return;
    }
    let mut ids = Vec::new();
    for name in ["a", "b", "c"] {
        ids.push(soft_deletable(name).save().await.expect("save failed").id);
    }
    let (a, b, c) = (ids[0], ids[1], ids[2]);

    let row = TestSoftDelete::find(a)
        .await
        .expect("find failed")
        .expect("row a exists");
    assert_eq!(row.delete().await.expect("delete failed"), 1);
    assert!(
        TestSoftDelete::find(a)
            .await
            .expect("find failed")
            .is_none()
    );
    assert!(!TestSoftDelete::exists(a).await.expect("exists failed"));
    let trashed = TestSoftDelete::query()
        .with_trashed()
        .find(a)
        .await
        .expect("with_trashed().find failed")
        .expect("with_trashed().find reads a trashed row");
    assert!(trashed.deleted_at.is_some(), "delete() marked the row");
    let trashed = trashed.reload().await.expect("reload reads a trashed row");

    assert_eq!(TestSoftDelete::destroy(b).await.expect("destroy failed"), 1);
    assert_eq!(
        TestSoftDelete::destroy(b).await.expect("destroy failed"),
        0,
        "a trashed row is not destroyed again"
    );
    let marked = TestSoftDelete::query().where_eq("name", "c").delete().await;
    assert_eq!(marked.expect("query delete failed"), 1);

    let restored = TestSoftDelete::query()
        .with_trashed()
        .find(c)
        .await
        .expect("with_trashed().find failed")
        .expect("row c is trashed")
        .restore()
        .await
        .expect("restore failed");
    assert!(restored.deleted_at.is_none(), "restore() clears the mark");
    assert!(
        TestSoftDelete::find(c)
            .await
            .expect("find failed")
            .is_some()
    );
    let trash: Vec<String> = TestSoftDelete::query()
        .only_trashed()
        .order_asc("id")
        .pluck("name")
        .await
        .expect("only_trashed() failed");
    assert_eq!(trash, ["a", "b"]);

    let total = || async {
        TestSoftDelete::query()
            .with_trashed()
            .count()
            .await
            .expect("count failed")
    };
    assert_eq!(total().await, 3, "every delete marked, none removed");
    assert!(
        TestSoftDelete::query()
            .only_trashed()
            .where_eq("name", "b")
            .delete()
            .await
            .is_err(),
        "deleting the trash asks for force_delete()"
    );

    assert_eq!(
        trashed.force_delete().await.expect("force_delete failed"),
        1
    );
    assert_eq!(total().await, 2);
}

/// `only_trashed()` is filter enough to restore or empty the whole trash, and
/// `force_delete()` under it never reaches a live row.
#[tokio::test]
async fn the_trash_can_be_restored_or_emptied_as_a_whole() {
    if !setup().await {
        return;
    }

    for name in ["kept", "binned", "binned"] {
        soft_deletable(name).save().await.expect("save failed");
    }
    let binned = || TestSoftDelete::query().where_eq("name", "binned");
    binned().soft_delete().await.expect("soft delete failed");

    let unfiltered = TestSoftDelete::query().restore().await;
    assert!(
        unfiltered.is_err(),
        "restore without only_trashed() stays guarded"
    );
    let restored = TestSoftDelete::query().only_trashed().restore().await;
    assert_eq!(restored.expect("restoring the trash failed"), 2);
    assert_eq!(
        TestSoftDelete::query().count().await.expect("count failed"),
        3
    );

    binned().soft_delete().await.expect("soft delete failed");
    soft_deletable("binned").save().await.expect("save failed");
    let emptied = binned().only_trashed().force_delete().await;
    assert_eq!(emptied.expect("emptying the trash failed"), 2);
    let live = TestSoftDelete::query().get().await.expect("query failed");
    let mut names: Vec<_> = live.iter().map(|row| row.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["binned", "kept"], "live rows must survive");
    let trash = TestSoftDelete::query().only_trashed().count().await;
    assert_eq!(trash.expect("count failed"), 0);

    // On a soft-delete model, delete() and delete_all() mark live rows; the
    // trash is emptied with force_delete().
    binned().soft_delete().await.expect("soft delete failed");
    assert!(
        TestSoftDelete::query()
            .only_trashed()
            .delete_all()
            .await
            .is_err(),
        "only_trashed().delete_all() would mark rows already deleted"
    );
    let marked = TestSoftDelete::query().delete_all().await;
    assert_eq!(marked.expect("delete_all() failed"), 1);
    let total = || async {
        TestSoftDelete::query()
            .with_trashed()
            .count()
            .await
            .expect("count failed")
    };
    assert_eq!(
        TestSoftDelete::query().count().await.expect("count failed"),
        0
    );
    assert_eq!(total().await, 2, "delete_all() marks, it does not remove");
    let emptied = TestSoftDelete::query().only_trashed().force_delete().await;
    assert_eq!(emptied.expect("emptying the trash failed"), 2);
    assert_eq!(total().await, 0);
}

/// The single aggregate terminals read the values the rows give, and
/// `aggregates()` answers several in one statement with the same values, over
/// plain, limited and empty row sets; over no rows a sum is zero and a
/// minimum, maximum or average is `None`.
#[tokio::test]
async fn aggregates_match_the_single_terminals() {
    if !setup().await {
        return;
    }

    // Ages 21 to 26, every even user active.
    seed_users(6).await;
    let wanted = [
        Aggregate::count(),
        Aggregate::sum("age"),
        Aggregate::avg(TestUser::columns.age),
        Aggregate::min("age"),
        Aggregate::max("age"),
        Aggregate::count_distinct("active"),
    ];
    type Stats = (u64, i64, Option<f64>, Option<i32>, Option<i32>, u64);
    let adults = || TestUser::query().where_gt("age", 22);
    let limited = || adults().order_by("age", SortOrder::Desc).limit(3);
    let nobody = || TestUser::query().where_gt("age", 1000);
    let cases: [(&str, _, Stats); 3] = [
        (
            "plain",
            adults(),
            (4, 98, Some(24.5), Some(23), Some(26), 2),
        ),
        (
            "limited",
            limited(),
            (3, 75, Some(25.0), Some(24), Some(26), 2),
        ),
        ("empty", nobody(), (0, 0, None, None, None, 0)),
    ];
    for (label, query, expected) in cases {
        let together: Stats = query
            .clone()
            .aggregates(&wanted)
            .await
            .expect("aggregates failed");
        // `count()` ignores the limit; the aggregates count the rows it leaves.
        let rows = query.clone().get().await.expect("get failed").len();
        let one_by_one: Stats = (
            rows as u64,
            query.clone().sum("age").await.expect("sum failed"),
            query.clone().avg("age").await.expect("avg failed"),
            query.clone().min("age").await.expect("min failed"),
            query
                .clone()
                .max(TestUser::columns.age)
                .await
                .expect("max failed"),
            query
                .clone()
                .count_distinct("active")
                .await
                .expect("count_distinct failed"),
        );
        assert_eq!(one_by_one, expected, "{label}, one by one");
        assert_eq!(together, expected, "{label}, together");
    }

    let nothing: Vec<f64> = TestUser::query()
        .aggregates(&[])
        .await
        .expect("no aggregates");
    assert!(nothing.is_empty());

    // Any column type, read as the model reads it, and the same column twice.
    let (first, last, oldest): (Option<String>, Option<String>, Option<i32>) = TestUser::query()
        .aggregates(&[
            Aggregate::min("name"),
            Aggregate::max("name"),
            Aggregate::max("age"),
        ])
        .await
        .expect("aggregates over text failed");
    assert_eq!(
        (first.as_deref(), last.as_deref(), oldest),
        (Some("User 01"), Some("User 06"), Some(26))
    );
    let first: Option<String> = TestUser::query()
        .min("name")
        .await
        .expect("min(name) failed");
    let last: Option<String> = TestUser::query()
        .max("name")
        .await
        .expect("max(name) failed");
    assert_eq!(
        (first.as_deref(), last.as_deref()),
        (Some("User 01"), Some("User 06"))
    );
}

#[tideorm::model(table = "grouped_sales")]
pub struct GroupedSale {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub region: String,
    pub status: String,
    pub seller_id: i64,
    pub total: Decimal,
    pub sold_on: NaiveDate,
}

#[tideorm::model(table = "grouped_sellers")]
pub struct GroupedSeller {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub status: String,
    pub verified: bool,
}

/// `aggregates_per_group()` reads one row per group, its group columns
/// first: a decimal total exact, dates and a joined model's boolean as their
/// columns, two group columns of one name apart, and `limit()` counting
/// groups.
#[tokio::test]
async fn aggregates_per_group_read_typed_rows_per_group() {
    if !setup().await {
        return;
    }
    fresh_table("grouped_sellers", |t| {
        t.id();
        t.string("status").not_null();
        t.boolean("verified").not_null();
    })
    .await;
    fresh_table("grouped_sales", |t| {
        t.id();
        t.string("region").not_null();
        t.string("status").not_null();
        t.big_integer("seller_id").not_null();
        t.decimal_with("total", 12, 2).not_null();
        t.date("sold_on").not_null();
    })
    .await;
    let mut sellers = Vec::new();
    for (status, verified) in [("active", true), ("away", false)] {
        let seller = GroupedSeller {
            id: 0,
            status: status.into(),
            verified,
        }
        .save()
        .await
        .expect("failed to save a seller");
        sellers.push(seller.id);
    }
    let day = |year, month, day| NaiveDate::from_ymd_opt(year, month, day).unwrap();
    for (region, status, seller, cents, sold_on) in [
        ("EU", "open", 0, 125, day(2024, 1, 5)),
        ("EU", "open", 1, 250, day(2024, 3, 1)),
        ("EU", "closed", 0, 475, day(2024, 2, 10)),
        ("US", "open", 1, 1_000, day(2023, 12, 31)),
        ("US", "closed", 1, 50, day(2024, 6, 1)),
        ("APAC", "open", 0, 25, day(2024, 1, 1)),
    ] {
        GroupedSale {
            id: 0,
            region: region.into(),
            status: status.into(),
            seller_id: sellers[seller],
            total: Decimal::new(cents, 2),
            sold_on,
        }
        .save()
        .await
        .expect("failed to save a sale");
    }
    let by_region = || {
        GroupedSale::query()
            .group_by(GroupedSale::REGION)
            .order_asc(GroupedSale::REGION)
    };

    type RegionRow = (String, Decimal, u64, Option<NaiveDate>, Option<NaiveDate>);
    let rows: Vec<RegionRow> = by_region()
        .aggregates_per_group(&[
            Aggregate::sum(GroupedSale::TOTAL),
            Aggregate::count(),
            Aggregate::min(GroupedSale::SOLD_ON),
            Aggregate::max(GroupedSale::SOLD_ON),
        ])
        .await
        .expect("per-region aggregates failed");
    let expected = [
        ("APAC", 25, 1, day(2024, 1, 1), day(2024, 1, 1)),
        ("EU", 850, 3, day(2024, 1, 5), day(2024, 3, 1)),
        ("US", 1_050, 2, day(2023, 12, 31), day(2024, 6, 1)),
    ];
    assert_eq!(
        rows,
        expected.map(|(region, cents, count, first, last)| (
            region.to_string(),
            Decimal::new(cents, 2),
            count,
            Some(first),
            Some(last)
        ))
    );

    // A struct reads the row's values by position.
    #[derive(Debug, PartialEq, serde::Deserialize)]
    struct RegionTotal {
        region: String,
        revenue: Decimal,
        sales: u64,
    }
    let busy: Vec<RegionTotal> = by_region()
        .having(Aggregate::sum(GroupedSale::TOTAL).gt(5))
        .aggregates_per_group(&[Aggregate::sum("total"), Aggregate::count()])
        .await
        .expect("per-region totals failed");
    assert_eq!(
        busy,
        [
            RegionTotal {
                region: "EU".into(),
                revenue: Decimal::new(850, 2),
                sales: 3,
            },
            RegionTotal {
                region: "US".into(),
                revenue: Decimal::new(1_050, 2),
                sales: 2,
            },
        ]
    );

    // The offset and the limit count groups, not the rows they hold.
    let second: Vec<(String, u64)> = by_region()
        .having(Aggregate::sum(GroupedSale::TOTAL).gt(5))
        .offset(1)
        .limit(1)
        .aggregates_per_group(&[Aggregate::count()])
        .await
        .expect("a limited grouped read failed");
    assert_eq!(second, [("US".to_string(), 2)]);

    let by_status: Vec<(String, String, u64)> = by_region()
        .group_by(GroupedSale::STATUS)
        .order_asc(GroupedSale::STATUS)
        .aggregates_per_group(&[Aggregate::count()])
        .await
        .expect("two group columns failed");
    let expected = [
        ("APAC", "open", 1),
        ("EU", "closed", 1),
        ("EU", "open", 2),
        ("US", "closed", 1),
        ("US", "open", 1),
    ];
    assert_eq!(
        by_status,
        expected.map(|(region, status, count)| (region.to_string(), status.to_string(), count))
    );

    // Two group columns named `status`, which MySQL would not tell apart
    // under one name; the joined boolean reads as the joined model's column.
    let by_seller: Vec<(String, String, bool, u64)> = GroupedSale::query()
        .inner_join(
            "grouped_sellers",
            "grouped_sales.seller_id",
            "grouped_sellers.id",
        )
        .group_by("grouped_sales.status")
        .group_by("grouped_sellers.status")
        .group_by(GroupedSeller::columns.verified)
        .order_asc("grouped_sales.status")
        .order_asc("grouped_sellers.status")
        .aggregates_per_group(&[Aggregate::count()])
        .await
        .expect("grouping by joined columns failed");
    let expected = [
        ("closed", "active", true, 1),
        ("closed", "away", false, 1),
        ("open", "active", true, 2),
        ("open", "away", false, 2),
    ];
    assert_eq!(
        by_seller,
        expected.map(|(sale, seller, verified, count)| (
            sale.to_string(),
            seller.to_string(),
            verified,
            count
        ))
    );

    let ungrouped = GroupedSale::query()
        .aggregates_per_group::<serde_json::Value>(&[Aggregate::count()])
        .await
        .expect_err("a read with no group_by() ran");
    assert!(ungrouped.to_string().contains("group_by()"), "{ungrouped}");
}

/// The query logger sees the typed CRUD statements the engine renders, the
/// query builder's own statements exactly once, and raw SQL sent unprepared.
#[tokio::test]
async fn the_query_logger_sees_typed_crud_and_logs_each_statement_once() {
    use tideorm::logging::{LogLevel, QueryLogger};

    if !setup().await {
        return;
    }

    QueryLogger::clear_history();
    QueryLogger::global()
        .level(LogLevel::Error)
        .history_limit(100)
        .enable();
    let saved = user("logged@example.com", "Logged", 30, true)
        .save()
        .await
        .expect("save failed");
    TestUser::find(saved.id).await.expect("find failed");
    let crud = QueryLogger::history();

    QueryLogger::clear_history();
    TestUser::query()
        .where_eq("id", saved.id)
        .get()
        .await
        .expect("query failed");
    let builder = QueryLogger::history();

    // Sent unprepared, and reported by the engine all the same.
    QueryLogger::clear_history();
    Database::execute("UPDATE test_users SET age = age WHERE 1 = 0")
        .await
        .expect("execute failed");
    let raw = QueryLogger::history();
    QueryLogger::clear_history();
    QueryLogger::disable();

    assert!(
        crud.iter().any(|entry| entry.sql.starts_with("INSERT")),
        "{crud:#?}"
    );
    assert!(
        crud.iter()
            .any(|entry| entry.sql.starts_with("SELECT") && entry.sql.contains("test_users")),
        "{crud:#?}"
    );
    // Logged by the builder, which tags it with the table, and not again by
    // the engine.
    assert_eq!(builder.len(), 1, "{builder:#?}");
    assert!(
        builder[0].table.is_some() && builder[0].sql.starts_with("SELECT"),
        "{builder:#?}"
    );
    assert_eq!(raw.len(), 1, "{raw:#?}");
    assert!(raw[0].sql.starts_with("UPDATE"), "{raw:#?}");
}

#[tideorm::model(table = "coded_items")]
pub struct CodedItem {
    #[tideorm(primary_key)]
    pub code: String,
    pub label: String,
}

/// `insert_all` of models that set their own keys, a text code or a generated
/// UUID, returns every one in input order, batched where the backend can.
#[tokio::test]
async fn insert_all_of_models_keyed_by_the_client_keeps_their_order() {
    if !setup().await {
        return;
    }

    fresh_table("coded_items", |t| {
        t.string("code").primary_key();
        t.string("label").not_null();
    })
    .await;
    // Descending, so a batch read back in key order would come out reversed;
    // 20,000 rows of two columns pass SQLite's 32,766 parameters, so there
    // the batch takes two statements.
    let wanted: Vec<usize> = (0..20_000).rev().collect();
    let items = wanted
        .iter()
        .map(|i| CodedItem {
            code: format!("code-{i:05}"),
            label: format!("item {i}"),
        })
        .collect();
    let inserted = CodedItem::insert_all(items)
        .await
        .expect("insert_all failed");
    assert_eq!(inserted.len(), wanted.len());
    for (item, i) in inserted.iter().zip(&wanted) {
        assert_eq!(item.code, format!("code-{i:05}"));
        assert_eq!(item.label, format!("item {i}"));
    }
    assert_eq!(CodedItem::count().await.expect("count failed"), 20_000);

    // Nil keys are generated, one distinct key per row. More rows than
    // Vitess returns from one statement by default (10,000), which the MySQL
    // family's read-back of a batch must stay under.
    fresh_uuid_keyed_codes().await;
    let codes = (0..10_050)
        .map(|i| UuidKeyedCode {
            id: Uuid::nil(),
            code: format!("c{i}"),
            hits: i,
        })
        .collect();
    let inserted = UuidKeyedCode::insert_all(codes)
        .await
        .expect("insert_all failed");
    assert!(inserted.iter().all(|row| !row.id.is_nil()));
    assert!(
        inserted
            .iter()
            .enumerate()
            .all(|(i, row)| row.hits == i as i64 && row.code == format!("c{i}"))
    );
    let stored = UuidKeyedCode::find(inserted[123].id)
        .await
        .expect("find failed");
    assert_eq!(stored.expect("row should exist").code, "c123");
}

/// A union operand and a CTE body keep their own ordering and limit: the two
/// oldest users are two rows, not every user.
#[tokio::test]
async fn a_union_operand_and_a_cte_body_keep_their_limit() {
    if !setup().await {
        return;
    }

    // Ages 21 to 26.
    seed_users(6).await;
    let oldest_two = || TestUser::query().order_desc("age").limit(2);

    let ages: Vec<i32> = TestUser::query()
        .where_eq("age", 21)
        .union(oldest_two())
        .order_asc("age")
        .get()
        .await
        .expect("a union with a limited operand failed")
        .into_iter()
        .map(|user| user.age)
        .collect();
    assert_eq!(ages, vec![21, 25, 26]);

    let oldest = TestUser::query()
        .with_query("oldest", oldest_two())
        .where_raw("id IN (SELECT id FROM oldest)")
        .count()
        .await
        .expect("a query over a limited CTE failed");
    assert_eq!(oldest, 2);
}

#[tideorm::model(table = "join_authors")]
pub struct JoinAuthor {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub name: String,
    pub mentor_id: Option<i64>,
}

/// `right_join`, `right_join_as` and a self-join through `left_join_as` keep
/// the rows of their outer side that match nothing.
#[tokio::test]
async fn right_and_aliased_left_joins_keep_the_unmatched_rows() {
    if !setup().await {
        return;
    }

    fresh_table("join_authors", |t| {
        t.id();
        t.string("name").not_null();
        t.big_integer("mentor_id");
    })
    .await;
    fresh_table("join_books", |t| {
        t.id();
        t.string("title").not_null();
        t.big_integer("author_id").not_null();
    })
    .await;
    for (name, mentor_id) in [("Ada", None), ("Grace", Some(1))] {
        JoinAuthor {
            id: 0,
            name: name.to_string(),
            mentor_id,
        }
        .save()
        .await
        .expect("save failed");
    }
    for (title, author_id) in [("Notes", 1_i64), ("Compilers", 2), ("Orphan", 9)] {
        Database::execute_with_params(
            &format!(
                "INSERT INTO join_books (title, author_id) VALUES ({}, {})",
                param(1),
                param(2)
            ),
            vec![title.into(), author_id.into()],
        )
        .await
        .expect("insert failed");
    }

    let pairs = |query: QueryBuilder<JoinAuthor>, left: &'static str, right: &'static str| async move {
        let mut rows: Vec<(String, Option<String>)> = query
            .get_json()
            .await
            .expect("join failed")
            .into_iter()
            .map(|row| {
                (
                    row[left].as_str().expect("left column").to_string(),
                    row[right].as_str().map(str::to_string),
                )
            })
            .collect();
        rows.sort();
        rows
    };
    let books = vec![
        ("Compilers".to_string(), Some("Grace".to_string())),
        ("Notes".to_string(), Some("Ada".to_string())),
        ("Orphan".to_string(), None),
    ];

    let right = JoinAuthor::query()
        .right_join("join_books", "join_authors.id", "join_books.author_id")
        .select_raw("join_books.title AS title")
        .select_raw("join_authors.name AS author");
    assert_eq!(pairs(right, "title", "author").await, books);

    let right_aliased = JoinAuthor::query()
        .right_join_as("join_books", "b", "join_authors.id", "b.author_id")
        .select_raw("b.title AS title")
        .select_raw("join_authors.name AS author");
    assert_eq!(pairs(right_aliased, "title", "author").await, books);

    // The orphan's row has NULL in every author column, which is no model.
    assert!(
        JoinAuthor::query()
            .right_join("join_books", "join_authors.id", "join_books.author_id")
            .get()
            .await
            .is_err()
    );

    let mentors = JoinAuthor::query()
        .left_join_as(
            "join_authors",
            "mentor",
            "join_authors.mentor_id",
            "mentor.id",
        )
        .select_raw("join_authors.name AS name")
        .select_raw("mentor.name AS mentor");
    assert_eq!(
        pairs(mentors, "name", "mentor").await,
        [
            ("Ada".to_string(), None),
            ("Grace".to_string(), Some("Ada".to_string()))
        ]
    );
}

/// `has_no_related` keeps a row whose related rows all fail the condition, and
/// a row with none at all.
#[tokio::test]
async fn has_no_related_keeps_rows_without_a_matching_related_row() {
    if !setup().await {
        return;
    }

    seed_users(3).await;
    fresh_table("user_posts", |t| {
        t.id();
        t.big_integer("user_id").not_null();
        t.string("status").not_null();
    })
    .await;
    for (user_id, status) in [(1_i64, "published"), (1, "draft"), (2, "draft")] {
        Database::execute_with_params(
            &format!(
                "INSERT INTO user_posts (user_id, status) VALUES ({}, {})",
                param(1),
                param(2)
            ),
            vec![user_id.into(), status.into()],
        )
        .await
        .expect("insert failed");
    }
    let ids = |query: QueryBuilder<TestUser>| async move {
        let mut ids: Vec<i64> = query
            .get()
            .await
            .expect("related filter failed")
            .into_iter()
            .map(|user| user.id)
            .collect();
        ids.sort_unstable();
        ids
    };

    assert_eq!(
        ids(TestUser::query().has_no_related("user_posts", "user_id", "id", "status", "published"))
            .await,
        [2, 3]
    );
    assert_eq!(
        ids(TestUser::query().has_related("user_posts", "user_id", "id", "status", "published"))
            .await,
        [1]
    );
}

/// `rename_table` keeps the rows, and a foreign key in another table follows
/// the rename and is still enforced.
#[tokio::test]
async fn rename_table_keeps_rows_and_incoming_foreign_keys() {
    if !setup().await {
        return;
    }

    let mut schema = Schema::new(backend::DATABASE_TYPE);
    for table in ["rename_children", "renamed_parents", "rename_parents"] {
        schema
            .drop_table_if_exists(table)
            .await
            .expect("drop failed");
    }
    schema
        .raw("CREATE TABLE rename_parents (id BIGINT PRIMARY KEY, name VARCHAR(50) NOT NULL)")
        .await
        .expect("create parents failed");
    schema
        .raw(
            "CREATE TABLE rename_children (id BIGINT PRIMARY KEY, parent_id BIGINT NOT NULL, \
             FOREIGN KEY (parent_id) REFERENCES rename_parents (id))",
        )
        .await
        .expect("create children failed");
    Database::execute("INSERT INTO rename_parents (id, name) VALUES (1, 'kept')")
        .await
        .expect("insert failed");

    schema
        .rename_table("rename_parents", "renamed_parents")
        .await
        .expect("rename failed");

    assert_eq!(
        Database::raw_json("SELECT name FROM renamed_parents")
            .await
            .expect("the renamed table should be readable"),
        [serde_json::json!({"name": "kept"})]
    );
    assert!(
        Database::raw_json("SELECT name FROM rename_parents")
            .await
            .is_err(),
        "the old name should be gone"
    );
    Database::execute("INSERT INTO rename_children (id, parent_id) VALUES (1, 1)")
        .await
        .expect("the foreign key should follow the rename");
    assert!(
        Database::execute("INSERT INTO rename_children (id, parent_id) VALUES (2, 99)")
            .await
            .is_err(),
        "the foreign key should still be enforced"
    );
}

/// The schema file `SchemaWriter::write_schema` writes for the database under
/// test, read back. `tag` names the scenario's file.
pub async fn exported_schema(tag: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "tideorm_schema_{tag}_{:?}_{}.sql",
        backend::DATABASE_TYPE,
        std::process::id()
    ));
    SchemaWriter::write_schema(&path)
        .await
        .expect("write_schema failed");
    let file = std::fs::read_to_string(&path).expect("schema file missing");
    let _ = std::fs::remove_file(&path);
    file
}

/// The statements of a schema file, split the way the backend reads them.
pub fn export_statements(sql: &str) -> Vec<&str> {
    schema_script::statements(
        sql,
        matches!(
            backend::DATABASE_TYPE,
            DatabaseType::MySQL | DatabaseType::MariaDB
        ),
    )
}

/// `SchemaWriter::write_schema` reads a live table back well enough to
/// recreate it: run from the file, the table takes rows again and its unique
/// index still rejects a duplicate.
#[tokio::test]
async fn write_schema_exports_a_table_that_can_be_recreated_from_the_file() {
    if !setup().await {
        return;
    }

    fresh_table("exported_rows", |t| {
        t.id();
        t.string("code").not_null();
        t.integer("score");
        t.unique_index(&["code"]);
    })
    .await;
    let file = exported_schema("rows").await;
    if matches!(
        backend::DATABASE_TYPE,
        DatabaseType::MySQL | DatabaseType::MariaDB
    ) {
        // Vitess refuses `ALTER DATABASE`, which the file would fail at.
        let vitess = on(DatabaseServer::Vitess);
        assert_eq!(file.contains("ALTER DATABASE COLLATE "), !vitess, "{file}");
    }

    let quoted = match backend::DATABASE_TYPE {
        DatabaseType::MySQL | DatabaseType::MariaDB => "`exported_rows`",
        _ => "\"exported_rows\"",
    };
    let statements: Vec<String> = export_statements(&file)
        .into_iter()
        .map(|chunk| {
            chunk
                .lines()
                .filter(|line| !line.starts_with("--"))
                .collect::<Vec<_>>()
                .join("\n")
                .trim()
                .to_string()
        })
        .filter(|statement| {
            statement.contains(quoted)
                // PostgreSQL's catalog quotes only identifiers that need it.
                || (backend::DATABASE_TYPE == DatabaseType::Postgres
                    && (statement.contains(" ON public.exported_rows ")
                        || statement.contains(" ON exported_rows ")
                        || statement.contains("exported_rows_id_seq")))
        })
        .collect();
    assert!(
        statements
            .iter()
            .any(|statement| statement.starts_with("CREATE TABLE")),
        "no CREATE TABLE for exported_rows in:\n{file}"
    );
    // MySQL and CockroachDB declare it inside CREATE TABLE.
    let cockroach = on(DatabaseServer::CockroachDb);
    assert!(
        statements.iter().any(|statement| {
            statement.starts_with("CREATE UNIQUE INDEX")
                || statement.contains("UNIQUE KEY `")
                || (cockroach
                    && statement.starts_with("CREATE TABLE")
                    && statement.contains("UNIQUE INDEX "))
        }),
        "no unique index for exported_rows in:\n{file}"
    );

    Schema::new(backend::DATABASE_TYPE)
        .drop_table("exported_rows")
        .await
        .expect("drop failed");
    // Explicit sequence definitions precede their table; ownership and
    // constraints follow it. Restore the complete exported object set.
    for statement in &statements {
        Database::execute(statement).await.unwrap_or_else(|error| {
            panic!("the exported statement did not run: {error}\n{statement}")
        });
    }

    Database::execute("INSERT INTO exported_rows (code, score) VALUES ('a', 1)")
        .await
        .expect("the recreated table should take a row");
    Database::execute("INSERT INTO exported_rows (code) VALUES ('b')")
        .await
        .expect("score should stay nullable");
    assert!(
        Database::execute("INSERT INTO exported_rows (code, score) VALUES ('a', 2)")
            .await
            .is_err(),
        "the recreated unique index should reject a duplicate"
    );

    // The restored sequence belongs to its column again, so it goes with the table.
    Schema::new(backend::DATABASE_TYPE)
        .drop_table("exported_rows")
        .await
        .expect("drop failed");
    if backend::DATABASE_TYPE == DatabaseType::Postgres {
        let left = require_db()
            .unwrap()
            .query_raw_json(
                "SELECT relname FROM pg_catalog.pg_class WHERE relname = 'exported_rows_id_seq'",
            )
            .await
            .unwrap();
        assert!(left.is_empty(), "the sequence outlived its table: {left:?}");
    }
}

#[tideorm::model(table = "tagged_rows")]
pub struct TaggedRow {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub tags: serde_json::Value,
}

/// On a JSON array, `array_remove` drops every element equal to the value and
/// keeps the others, types and order included, and leaves an array without
/// it as it was; `array_append` adds a JSON value, an object included.
/// PostgreSQL's arrays are native and take neither path.
#[tokio::test]
async fn array_append_and_remove_keep_the_rest_of_a_json_array() {
    use serde_json::json;

    if !setup().await || backend::DATABASE_TYPE == DatabaseType::Postgres {
        return;
    }
    let remove = !skip_on(
        &[DatabaseServer::TiDb],
        "JSON_TABLE, which array_remove reads",
    );

    fresh_tagged_rows().await;
    for tags in [json!(["a", 1, true, null, "b", "a", "1"]), json!(["keep"])] {
        TaggedRow { id: 0, tags }.save().await.expect("save failed");
    }

    if remove {
        TaggedRow::update_all()
            .where_gt("id", 0)
            .array_remove("tags", "a")
            .execute()
            .await
            .expect("array_remove failed");
    }
    TaggedRow::update_all()
        .where_gt("id", 0)
        .array_append("tags", json!({"x": 1}))
        .execute()
        .await
        .expect("array_append failed");

    let tags: Vec<serde_json::Value> = TaggedRow::query()
        .order_asc("id")
        .get()
        .await
        .expect("query failed")
        .into_iter()
        .map(|row| row.tags)
        .collect();
    let first = if remove {
        json!([1, true, null, "b", "1", {"x": 1}])
    } else {
        json!(["a", 1, true, null, "b", "a", "1", {"x": 1}])
    };
    assert_eq!(tags, [first, json!(["keep", {"x": 1}])]);
}

/// `array_remove` compares elements as JSON values: an object with its keys
/// in another order is equal, `1.0` is `1`, and an array with its elements
/// in another order, or one repeated, is not equal. SQLite compared the
/// elements' text, so the object stayed, and MySQL and MariaDB tested
/// containment both ways, so `[2, 1]` and `[1, 2, 2]` went with `[1, 2]`.
#[tokio::test]
async fn array_remove_compares_elements_as_json_values() {
    use serde_json::json;

    if !setup().await
        || backend::DATABASE_TYPE == DatabaseType::Postgres
        || skip_on(
            &[DatabaseServer::TiDb],
            "JSON_TABLE, which array_remove reads",
        )
    {
        return;
    }

    fresh_tagged_rows().await;
    // Written as text, so the stored object keeps its keys in this order.
    Database::execute(
        r#"INSERT INTO tagged_rows (tags) VALUES ('[{"b": 2, "a": 1}, {"a": 1}, [1, 2], [2, 1], [1, 2, 2], [[1, 2]], 1.0, 1, "1"]')"#,
    )
    .await
    .expect("insert failed");

    for value in [json!({"a": 1, "b": 2}), json!([1, 2]), json!(1)] {
        TaggedRow::update_all()
            .where_gt("id", 0)
            .array_remove("tags", value)
            .execute()
            .await
            .expect("array_remove failed");
    }

    let row = TaggedRow::query()
        .first()
        .await
        .expect("query failed")
        .expect("the row is there");
    assert_eq!(
        row.tags,
        json!([{"a": 1}, [2, 1], [1, 2, 2], [[1, 2]], "1"])
    );
}

/// The JSON array filters compare elements as JSON values: `1` is not
/// `true`, and a string holding `{"a":1}` is not that object. SQLite
/// compared `json_each` values without their type, so `[1]` matched `[true]`
/// and the string matched the object. An element is compared whole: MySQL and
/// MariaDB took an object for one holding more members. PostgreSQL's arrays are
/// native.
#[tokio::test]
async fn array_filters_compare_elements_with_their_json_type() {
    use serde_json::json;

    if !setup().await || backend::DATABASE_TYPE == DatabaseType::Postgres {
        return;
    }

    fresh_tagged_rows().await;
    for tags in [
        json!([1]),
        json!([true]),
        json!([{"a": 1}]),
        json!(["{\"a\":1}"]),
        json!([{"a": 1, "b": 2}]),
    ] {
        TaggedRow { id: 0, tags }.save().await.expect("save failed");
    }
    let tags_of = |query: QueryBuilder<TaggedRow>| async move {
        query
            .order_asc("id")
            .get()
            .await
            .expect("array filter failed")
            .into_iter()
            .map(|row| row.tags)
            .collect::<Vec<_>>()
    };

    assert_eq!(
        tags_of(TaggedRow::query().where_array_contains("tags", vec![json!(1)])).await,
        [json!([1])]
    );
    // After the test above: MariaDB's `JSON_CONTAINS` finds a scalar inside a
    // nested array too.
    TaggedRow {
        id: 0,
        tags: json!([[1, 2]]),
    }
    .save()
    .await
    .expect("save failed");
    assert_eq!(
        tags_of(TaggedRow::query().where_array_overlaps("tags", vec![json!(true)])).await,
        [json!([true])]
    );
    assert_eq!(
        tags_of(TaggedRow::query().where_array_contained_by("tags", vec![json!(1)])).await,
        [json!([1])]
    );
    assert_eq!(
        tags_of(TaggedRow::query().where_array_contains("tags", vec![json!({"a": 1})])).await,
        [json!([{"a": 1}])]
    );
    assert_eq!(
        tags_of(TaggedRow::query().where_array_contains("tags", vec![json!("{\"a\":1}")])).await,
        [json!(["{\"a\":1}"])]
    );
    assert_eq!(
        tags_of(TaggedRow::query().where_array_contains("tags", vec![json!([1, 2])])).await,
        [json!([[1, 2]])]
    );
    let subset = vec![json!([1]), json!({"b": 2}), json!([2, 1])];
    assert!(
        tags_of(TaggedRow::query().where_array_overlaps("tags", subset))
            .await
            .is_empty()
    );
    if !skip_on(
        &[DatabaseServer::TiDb],
        "JSON_TABLE, which a contained-by list holding an object reads",
    ) {
        let list = vec![json!({"b": 2, "a": 1}), json!([1])];
        assert_eq!(
            tags_of(TaggedRow::query().where_array_contained_by("tags", list)).await,
            [json!([{"a": 1, "b": 2}])]
        );
    }
}

#[tideorm::model(table = "scaled_amounts")]
pub struct ScaledAmount {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub amount: i64,
}

/// `multiply` and `divide` scale an integer column exactly and round half
/// away from zero. The factor was bound as an `f64`, so a value past 2^53
/// changed even when multiplied by `1.0`.
#[tokio::test]
async fn multiply_and_divide_scale_an_integer_column_exactly() {
    if !setup().await {
        return;
    }
    fresh_table("scaled_amounts", |t| {
        t.id();
        t.big_integer("amount").not_null();
    })
    .await;

    let past_f64 = 9_007_199_254_740_993_i64;
    // The last three overflow an `i64` if multiplied before they are divided.
    let cases: [(i64, bool, f64, i64); 10] = [
        (past_f64, false, 1.0, past_f64),
        (past_f64, true, 1.0, past_f64),
        (past_f64, false, 2.0, 18_014_398_509_481_986),
        (5, false, 0.5, 3),
        (-5, true, 2.0, -3),
        (7, false, 1.5, 11),
        (7, true, 2.5, 3),
        (
            4_000_000_000_000_000_001,
            false,
            1.5,
            6_000_000_000_000_000_002,
        ),
        (
            -4_000_000_000_000_000_001,
            false,
            1.5,
            -6_000_000_000_000_000_002,
        ),
        (
            9_000_000_000_000_000_001,
            true,
            1.5,
            6_000_000_000_000_000_001,
        ),
    ];
    for (start, divide, factor, expected) in cases {
        let row = ScaledAmount {
            id: 0,
            amount: start,
        }
        .save()
        .await
        .expect("save failed");
        let update = ScaledAmount::update_all().where_eq("id", row.id);
        let update = if divide {
            update.divide("amount", factor)
        } else {
            update.multiply("amount", factor)
        };
        update.execute().await.expect("scaling failed");

        let stored = ScaledAmount::find(row.id)
            .await
            .expect("find failed")
            .expect("the row is there");
        let operation = if divide { "/" } else { "*" };
        assert_eq!(stored.amount, expected, "{start} {operation} {factor}");
    }

    // An `i32` column too: SQLite stored `age * 1.1` as a REAL, after which
    // no row decoded.
    seed_users(3).await;
    TestUser::update_all()
        .multiply("age", 1.1)
        .where_gt("age", 0)
        .execute()
        .await
        .expect("multiply failed");
    let ages: Vec<i32> = TestUser::query()
        .order_by("id", Order::Asc)
        .get()
        .await
        .expect("rows no longer decode after multiply")
        .into_iter()
        .map(|user| user.age)
        .collect();
    assert_eq!(ages, [23, 24, 25]);
}

/// A text primary key refuses NULL on every backend. SQLite lets any key but
/// an `INTEGER` one hold NULL, and the migration left out the key's
/// `NOT NULL`, so it took two rows keyed NULL.
#[tokio::test]
async fn a_text_primary_key_refuses_null() {
    if !setup().await {
        return;
    }
    fresh_table("null_keyed_codes", |t| {
        t.string("code").primary_key();
        t.string("name");
    })
    .await;

    assert!(
        Database::execute("INSERT INTO null_keyed_codes (code, name) VALUES (NULL, 'a')")
            .await
            .is_err(),
        "a NULL key was stored"
    );
}

#[tideorm::model(table = "coded_tags", soft_delete)]
pub struct CodedTag {
    #[tideorm(primary_key)]
    pub code: String,
    pub name: String,
    pub deleted_at: Option<DateTime<Utc>>,
}

/// `save()` over a trashed row of a model keyed by the client updates it: the
/// `UPDATE` by the key reaches the trash, so it does not insert into a conflict.
#[tokio::test]
async fn saving_a_trashed_row_of_a_client_keyed_model_updates_it() {
    if !setup().await {
        return;
    }
    fresh_table("coded_tags", |t| {
        t.string("code").primary_key();
        t.string("name").not_null();
        t.soft_deletes();
    })
    .await;

    CodedTag::create(CodedTag {
        code: "a".into(),
        name: "first".into(),
        deleted_at: None,
    })
    .await
    .expect("create failed");
    CodedTag::find("a".to_string())
        .await
        .expect("find failed")
        .expect("the tag is missing")
        .delete()
        .await
        .expect("delete failed");

    let mut trashed = CodedTag::query()
        .with_trashed()
        .find("a".to_string())
        .await
        .expect("find failed")
        .expect("the trashed tag is missing");
    trashed.name = "edited".into();
    trashed
        .save()
        .await
        .expect("saving over the trashed row failed");

    let stored = CodedTag::query()
        .with_trashed()
        .find("a".to_string())
        .await
        .expect("find failed")
        .expect("the tag is missing");
    assert_eq!(stored.name, "edited");
    assert!(stored.deleted_at.is_some(), "save() does not restore");
    assert_eq!(
        CodedTag::query()
            .with_trashed()
            .count()
            .await
            .expect("count failed"),
        1
    );
}

/// Without callbacks, `save()` of a key the client sets sends the `UPDATE`
/// first and inserts only when it matched no row: nothing asks for the row
/// beforehand. A row saved unchanged writes nothing: it is only read back,
/// which finds it, so nothing is inserted either.
#[tokio::test]
async fn saving_a_client_keyed_model_updates_first_and_inserts_on_a_miss() {
    use tideorm::logging::{LogLevel, QueryLogEntry, QueryLogger};

    fn count(history: &[QueryLogEntry], verb: &str) -> usize {
        history
            .iter()
            .filter(|entry| entry.sql.starts_with(verb))
            .count()
    }

    if !setup().await {
        return;
    }
    fresh_table("coded_tags", |t| {
        t.string("code").primary_key();
        t.string("name").not_null();
        t.soft_deletes();
    })
    .await;

    QueryLogger::clear_history();
    QueryLogger::global()
        .level(LogLevel::Error)
        .history_limit(100)
        .enable();
    let saved = CodedTag {
        code: "a".into(),
        name: "first".into(),
        deleted_at: None,
    }
    .save()
    .await
    .expect("saving a new key failed");
    let inserted = QueryLogger::history();
    QueryLogger::clear_history();
    saved.save().await.expect("saving it unchanged failed");
    let unchanged = QueryLogger::history();
    QueryLogger::clear_history();
    QueryLogger::disable();

    assert!(inserted[0].sql.starts_with("UPDATE"), "{inserted:#?}");
    assert_eq!(count(&inserted, "UPDATE"), 1, "{inserted:#?}");
    assert_eq!(count(&inserted, "INSERT"), 1, "{inserted:#?}");
    assert_eq!(count(&unchanged, "UPDATE"), 0, "{unchanged:#?}");
    assert_eq!(count(&unchanged, "INSERT"), 0, "{unchanged:#?}");
    assert_eq!(count(&unchanged, "SELECT"), 1, "{unchanged:#?}");
    assert_eq!(CodedTag::query().count().await.expect("count failed"), 1);
}

#[tideorm::model(table = "hooked_tags")]
pub struct HookedTag {
    #[tideorm(primary_key)]
    pub code: String,
    pub name: String,
}

static HOOKED_TAG_EVENTS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

impl Callbacks for HookedTag {
    fn before_create(&mut self) -> tideorm::Result<()> {
        HOOKED_TAG_EVENTS.lock().unwrap().push("before_create");
        Ok(())
    }

    fn before_update(&mut self) -> tideorm::Result<()> {
        HOOKED_TAG_EVENTS.lock().unwrap().push("before_update");
        Ok(())
    }
}

/// With callbacks, `save()` of a key the client sets runs the hooks of the
/// write it makes: a key no row holds runs the create hooks alone, and a
/// stored one the update hooks alone.
#[tokio::test]
async fn saving_a_client_keyed_model_runs_the_hooks_of_its_write() {
    if !setup().await {
        return;
    }
    fresh_table("hooked_tags", |t| {
        t.string("code").primary_key();
        t.string("name").not_null();
    })
    .await;
    HOOKED_TAG_EVENTS.lock().unwrap().clear();

    let saved = HookedTag {
        code: "a".into(),
        name: "first".into(),
    }
    .save()
    .await
    .expect("saving a new key failed");
    assert_eq!(
        std::mem::take(&mut *HOOKED_TAG_EVENTS.lock().unwrap()),
        ["before_create"]
    );
    saved.save().await.expect("saving the stored key failed");
    assert_eq!(
        std::mem::take(&mut *HOOKED_TAG_EVENTS.lock().unwrap()),
        ["before_update"]
    );
}

#[tideorm::model(table = "group_members")]
pub struct GroupMember {
    #[tideorm(primary_key)]
    pub user_id: i64,
    #[tideorm(primary_key)]
    pub group_id: i64,
}

/// An upsert whose columns are all conflict columns has nothing to overwrite:
/// a second one keeps the stored row, where it failed with "None of the
/// records are inserted" (and, on MySQL, rendered invalid SQL).
#[tokio::test]
async fn an_upsert_with_nothing_to_update_keeps_the_stored_row() {
    if !setup().await {
        return;
    }
    fresh_table("group_members", |t| {
        t.big_integer("user_id").not_null();
        t.big_integer("group_id").not_null();
        t.primary_key(&["user_id", "group_id"]);
    })
    .await;

    for _ in 0..2 {
        let stored = GroupMember::on_conflict(vec!["user_id", "group_id"])
            .insert(GroupMember {
                user_id: 1,
                group_id: 2,
            })
            .await
            .expect("upsert failed");
        assert_eq!((stored.user_id, stored.group_id), (1, 2));
    }
    assert_eq!(GroupMember::query().count().await.expect("count failed"), 1);

    // Naming no column to update is the same upsert.
    let email = "kept@example.com";
    for name in ["first", "second"] {
        TimestampUser::on_conflict(vec!["email"])
            .do_nothing()
            .insert(TimestampUser {
                id: 0,
                email: email.into(),
                name: name.into(),
                login_count: 0,
                created_at: Utc::now(),
                updated_at: Utc::now(),
            })
            .await
            .expect("upsert with no update columns failed");
    }
    let stored = TimestampUser::query()
        .where_eq("email", email)
        .get()
        .await
        .expect("query failed");
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].name, "first");
}

#[tideorm::model(table = "eager_owners")]
pub struct EagerOwner {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub name: String,
    #[tideorm(has_many = "EagerPet", foreign_key = "owner_id")]
    pub pets: HasMany<EagerPet>,
}

/// The foreign key is narrower than the key it holds.
#[tideorm::model(table = "eager_pets")]
pub struct EagerPet {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub owner_id: i32,
    pub name: String,
    #[tideorm(belongs_to = "EagerOwner", foreign_key = "owner_id")]
    pub owner: BelongsTo<EagerOwner>,
}

/// Two morph relations under one name that key their children by different
/// columns: a note finds its document by `code`, which `notes` names,
/// though `photos` comes first. The first relation's key was used for both.
#[tideorm::model(table = "morph_docs")]
pub struct MorphDoc {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub code: String,
    #[tideorm(morph_name = "noteable")]
    pub photos: MorphMany<MorphPhoto>,
    #[tideorm(morph_name = "noteable", local_key = "code")]
    pub notes: MorphMany<MorphNote>,
}

#[tideorm::model(table = "morph_photos")]
pub struct MorphPhoto {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub noteable_type: String,
    pub noteable_id: i64,
}

#[tideorm::model(table = "morph_pages")]
pub struct MorphPage {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    #[tideorm(morph_name = "noteable")]
    pub notes: MorphMany<MorphNote>,
}

/// The owner key is text, whichever owner it points at.
#[tideorm::model(table = "morph_notes")]
pub struct MorphNote {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub noteable_type: String,
    pub noteable_id: String,
    pub body: String,
    #[tideorm(morph_name = "noteable")]
    pub owner: MorphTo<MorphDoc>,
}

#[tideorm::model(table = "cased_owners")]
pub struct CasedOwner {
    #[tideorm(primary_key)]
    pub code: String,
    #[tideorm(has_many = "CasedItem", foreign_key = "owner_code")]
    pub items: HasMany<CasedItem>,
}

#[tideorm::model(table = "cased_items")]
pub struct CasedItem {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub owner_code: String,
}

/// An eager load gives each parent the rows the database matches to its key,
/// as a lazy load does, under the column's collation: SQLite's NOCASE and
/// MySQL's and MariaDB's default collations match "ABC" with "abc", as does
/// the one the TiDB key column declares. The rows were regrouped by exact
/// text, so "ABC" got none. PostgreSQL compares case-sensitively, and both
/// loads agree there too.
#[tokio::test]
async fn eager_loads_match_keys_under_the_columns_collation() {
    if !setup().await {
        return;
    }
    let mut parents = vec!["ABC"];
    if backend::DATABASE_TYPE == DatabaseType::SQLite {
        for statement in [
            "DROP TABLE IF EXISTS cased_owners",
            "DROP TABLE IF EXISTS cased_items",
            "CREATE TABLE cased_owners (code TEXT PRIMARY KEY NOT NULL)",
            "CREATE TABLE cased_items (id INTEGER PRIMARY KEY, owner_code TEXT NOT NULL COLLATE NOCASE)",
        ] {
            Database::execute(statement).await.expect("setup failed");
        }
        // The owners' key compares exactly, so both are owners.
        parents.push("abc");
    } else {
        fresh_table("cased_owners", |t| {
            t.string("code").primary_key();
        })
        .await;
        fresh_table("cased_items", |t| {
            t.id();
            t.string("owner_code").not_null();
        })
        .await;
        // TiDB's default collation, utf8mb4_bin, compares exactly.
        if on(DatabaseServer::TiDb) {
            Database::execute(
                "ALTER TABLE cased_items MODIFY owner_code VARCHAR(255) NOT NULL \
                 COLLATE utf8mb4_general_ci",
            )
            .await
            .expect("collation change failed");
        }
    }
    for code in &parents {
        CasedOwner {
            code: code.to_string(),
            ..Default::default()
        }
        .save()
        .await
        .expect("saving an owner failed");
    }
    // Duplicate children must not duplicate the pairing projection; byte-distinct
    // spellings must still both map to each matching parent under NOCASE.
    for code in ["abc", "abc", "ABC", "ABC"] {
        CasedItem {
            id: 0,
            owner_code: code.into(),
        }
        .save()
        .await
        .expect("saving an item failed");
    }

    let eager = CasedOwner::query()
        .order_by("code", Order::Asc)
        .with("items")
        .get()
        .await
        .expect("eager load failed");
    let lazy = CasedOwner::query()
        .order_by("code", Order::Asc)
        .get()
        .await
        .expect("load failed");
    for (eager, lazy) in eager.iter().zip(&lazy) {
        let loaded = lazy.items.load().await.expect("lazy load failed").len();
        assert_eq!(
            eager.items.get_cached().map_or(0, <[_]>::len),
            loaded,
            "owner {}",
            lazy.code
        );
        if backend::DATABASE_TYPE != DatabaseType::Postgres {
            assert_eq!(loaded, 4, "owner {}", lazy.code);
        }
    }
}

/// Eager loading matches keys by value, as the database does, so an `i64` key
/// finds the `i32` or the text column holding it, and a `MorphTo` looks its
/// owner up by the key the owner's `MorphMany` names.
#[tokio::test]
async fn eager_loads_match_keys_by_value_and_morph_owners_by_their_key() {
    if !setup().await {
        return;
    }
    fresh_eager_tables().await;
    let mut owners = Vec::new();
    for name in ["ada", "bob"] {
        owners.push(
            EagerOwner::create(EagerOwner {
                name: name.into(),
                ..Default::default()
            })
            .await
            .expect("create owner failed"),
        );
    }
    for (owner, name) in [(0, "p1"), (0, "p2"), (1, "p3")] {
        EagerPet::create(EagerPet {
            owner_id: owners[owner].id as i32,
            name: name.into(),
            ..Default::default()
        })
        .await
        .expect("create pet failed");
    }

    let loaded = EagerOwner::query()
        .order_by("id", Order::Asc)
        .with("pets")
        .get()
        .await
        .expect("eager load failed");
    let counts: Vec<usize> = loaded
        .iter()
        .map(|owner| owner.pets.get_cached().map_or(0, <[_]>::len))
        .collect();
    assert_eq!(counts, [2, 1]);

    let pets = EagerPet::query()
        .order_by("id", Order::Asc)
        .with("owner")
        .get()
        .await
        .expect("eager load failed");
    let owner_names: Vec<Option<String>> = pets
        .iter()
        .map(|pet| pet.owner.get_cached().map(|owner| owner.name.clone()))
        .collect();
    assert_eq!(
        owner_names,
        [Some("ada".into()), Some("ada".into()), Some("bob".into())]
    );

    fresh_table("morph_docs", |t| {
        t.id();
        t.string("code").not_null();
    })
    .await;
    fresh_table("morph_pages", |t| {
        t.id();
    })
    .await;
    fresh_table("morph_notes", |t| {
        t.id();
        t.string("noteable_type").not_null();
        t.string("noteable_id").not_null();
        t.string("body").not_null();
    })
    .await;
    // An id the owners' keys do not hold, so a lookup by id finds nothing.
    let doc = MorphDoc::create(MorphDoc {
        code: "doc-a".into(),
        ..Default::default()
    })
    .await
    .expect("create doc failed");
    let page = MorphPage::create(MorphPage::default())
        .await
        .expect("create page failed");
    for (owner_type, owner_key, body) in [
        ("morph_docs", doc.code.clone(), "d1"),
        ("morph_docs", doc.code.clone(), "d2"),
        ("morph_pages", page.id.to_string(), "p1"),
    ] {
        MorphNote::create(MorphNote {
            noteable_type: owner_type.into(),
            noteable_id: owner_key,
            body: body.into(),
            ..Default::default()
        })
        .await
        .expect("create note failed");
    }

    let docs = MorphDoc::query()
        .with("notes")
        .get()
        .await
        .expect("eager load failed");
    assert_eq!(docs[0].notes.get_cached().map_or(0, <[_]>::len), 2);
    let pages = MorphPage::query()
        .with("notes")
        .get()
        .await
        .expect("eager load failed");
    assert_eq!(pages[0].notes.get_cached().map_or(0, <[_]>::len), 1);

    let note = MorphNote::query()
        .where_eq("body", "d1")
        .first()
        .await
        .expect("query failed")
        .expect("the note is missing");
    let owner = note
        .owner
        .load_as::<MorphDoc>()
        .await
        .expect("load_as failed")
        .expect("the owner is missing");
    assert_eq!(owner.code, "doc-a");
}

#[tideorm::model(table = "tree_nodes", soft_delete)]
pub struct TreeNode {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub parent_id: Option<i64>,
    pub name: String,
    pub deleted_at: Option<DateTime<Utc>>,
}

/// A `where_has` of a model on itself reads the related rows under an alias of
/// their own, so what the closure names — a nested `where_has`, a typed column
/// in an OR group, a table-qualified column — is the related row, not the
/// outer one; `has_related` on the model's own table does the same.
#[tokio::test]
async fn where_has_over_the_same_table_keeps_each_level_apart() {
    if !setup().await {
        return;
    }
    fresh_table("tree_nodes", |t| {
        t.id();
        t.big_integer("parent_id");
        t.string("name").not_null();
        t.soft_deletes();
    })
    .await;
    let node = |parent_id: Option<i64>, name: &str| TreeNode {
        parent_id,
        name: name.into(),
        ..Default::default()
    };
    let root = TreeNode::create(node(None, "root"))
        .await
        .expect("create failed");
    let child = TreeNode::create(node(Some(root.id), "child"))
        .await
        .expect("create failed");
    TreeNode::create(node(Some(child.id), "leaf"))
        .await
        .expect("create failed");
    let lone = TreeNode::create(node(None, "lone"))
        .await
        .expect("create failed");
    TreeNode::create(node(Some(lone.id), "gone"))
        .await
        .expect("create failed")
        .delete()
        .await
        .expect("delete failed");

    let ids = |query: QueryBuilder<TreeNode>| async move {
        query
            .order_asc("id")
            .pluck::<i64>("id")
            .await
            .expect("query failed")
    };

    assert_eq!(
        ids(
            TreeNode::query().where_has::<TreeNode>("parent_id", "id", |children| {
                children.where_has::<TreeNode>("parent_id", "id", |grandchildren| grandchildren)
            })
        )
        .await,
        [root.id],
        "a node with a grandchild"
    );
    assert_eq!(
        ids(
            TreeNode::query().where_has::<TreeNode>("parent_id", "id", |children| {
                children.where_any(|group| group.where_eq(TreeNode::columns.name, "leaf"))
            })
        )
        .await,
        [child.id],
        "a typed column in an OR group names the child"
    );
    assert_eq!(
        ids(
            TreeNode::query().where_has::<TreeNode>("parent_id", "id", |children| {
                children.where_eq("tree_nodes.name", "child")
            })
        )
        .await,
        [root.id],
        "a table-qualified column names the child"
    );
    assert_eq!(
        ids(TreeNode::query().where_has::<TreeNode>("parent_id", "id", |children| children)).await,
        [root.id, child.id],
        "a trashed child does not count"
    );
    assert_eq!(
        ids(TreeNode::query().has_related("tree_nodes", "parent_id", "id", "name", "leaf")).await,
        [child.id],
        "has_related on the model's own table"
    );
}

#[tideorm::model(table = "float_rows")]
pub struct FloatRow {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub price: Option<f64>,
}

/// A NaN or infinite filter value is refused: JSON writes it as `null`, which
/// a filter read as SQL NULL, so `where_eq(price, NaN)` matched the rows with
/// no price. A `u64` past `i64::MAX` in a raw fragment binds instead of
/// panicking the driver.
#[tokio::test]
async fn values_sql_cannot_compare_are_refused_or_bound_exactly() {
    if !setup().await {
        return;
    }
    fresh_table("float_rows", |t| {
        t.id();
        t.double("price");
    })
    .await;
    for price in [None, Some(1.5)] {
        FloatRow::create(FloatRow { id: 0, price })
            .await
            .expect("create failed");
    }

    let refused = [
        FloatRow::query().where_eq("price", f64::NAN).count().await,
        FloatRow::query()
            .where_in("price", [1.5, f64::INFINITY])
            .count()
            .await,
        FloatRow::query()
            .where_col(FloatRow::columns.price.eq(f64::NAN))
            .count()
            .await,
        FloatRow::update_all()
            .set("price", f64::NEG_INFINITY)
            .where_gt("id", 0)
            .execute()
            .await,
    ];
    for result in refused {
        let error = result.expect_err("a non-finite float must be refused");
        assert!(error.to_string().contains("NaN or infinite"), "{error}");
    }
    assert_eq!(
        FloatRow::query()
            .where_null("price")
            .count()
            .await
            .expect("count failed"),
        1,
        "the refused update wrote nothing"
    );

    let matched = TestUser::query()
        .where_raw_with("id = ?", vec![u64::MAX.into()])
        .count()
        .await
        .expect("a u64 past i64::MAX must bind");
    assert_eq!(matched, 0);
}

/// The lookups and writes that cannot keep a query's meaning refuse it: a key
/// lookup on a union, which would filter one branch only, and a delete whose
/// one filter is an empty JSON document, which every object contains. A soft
/// delete leaves the stamp of a row already trashed.
#[tokio::test]
async fn unions_empty_documents_and_trashed_rows_keep_their_meaning() {
    if !setup().await {
        return;
    }
    seed_users(2).await;
    let union = TestUser::query()
        .where_eq("id", 999)
        .union(TestUser::query().where_eq("id", 2))
        .find(1)
        .await;
    assert!(union.is_err(), "{union:?}");

    for name in ["a", "b"] {
        TestProduct {
            id: 0,
            name: name.into(),
            category: "c".into(),
            price: 1,
            metadata: Some(json!({ "name": name })),
        }
        .save()
        .await
        .expect("save failed");
    }
    assert_eq!(
        TestProduct::query()
            .where_json_contains("metadata", json!({}))
            .count()
            .await
            .expect("count failed"),
        2
    );
    let deleted = TestProduct::query()
        .where_json_contains("metadata", json!({}))
        .delete()
        .await;
    assert!(deleted.is_err(), "{deleted:?}");
    assert_eq!(TestProduct::query().count().await.expect("count failed"), 2);

    let trashed = TestSoftDelete::create(soft_deletable("trashed"))
        .await
        .expect("create failed");
    TestSoftDelete::create(soft_deletable("live"))
        .await
        .expect("create failed");
    let stamp = DateTime::parse_from_rfc3339("2001-01-01T00:00:00Z")
        .expect("valid timestamp")
        .with_timezone(&Utc);
    TestSoftDelete::update_all()
        .with_trashed()
        .set("deleted_at", stamp)
        .where_eq("id", trashed.id)
        .execute()
        .await
        .expect("stamping failed");
    let marked = TestSoftDelete::query()
        .with_trashed()
        .where_gt("id", 0)
        .delete()
        .await
        .expect("soft delete failed");
    assert_eq!(marked, 1, "only the live row is marked");
    let kept = TestSoftDelete::query()
        .with_trashed()
        .find(trashed.id)
        .await
        .expect("find failed")
        .expect("the trashed row is missing");
    assert_eq!(kept.deleted_at, Some(stamp));
}

#[tideorm::model(table = "renamed_accounts")]
pub struct RenamedAccount {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    #[tideorm(column = "email_address")]
    pub email: String,
    #[tideorm(column = "display")]
    pub display_name: String,
    pub s3key: String,
}

/// An upsert names columns by field or column name everywhere, and a field
/// name whose digits are followed by letters (`s3key`) compiles.
#[tokio::test]
async fn upserts_take_field_or_column_names() {
    if !setup().await {
        return;
    }
    fresh_table("renamed_accounts", |t| {
        t.id();
        t.string("email_address").not_null().unique();
        t.string("display").not_null();
        t.string("s_3_key").not_null();
    })
    .await;
    let account = |display_name: &str, s3key: &str| RenamedAccount {
        email: "x@example.com".into(),
        display_name: display_name.into(),
        s3key: s3key.into(),
        ..Default::default()
    };
    RenamedAccount::create(account("kept", "k1"))
        .await
        .expect("create failed");
    for excluded in ["display_name", "display"] {
        RenamedAccount::on_conflict(vec!["email"])
            .update_all_except(vec![excluded])
            .insert(account("overwritten", "k2"))
            .await
            .expect("upsert failed");
        let stored = RenamedAccount::query()
            .first()
            .await
            .expect("query failed")
            .expect("the account is missing");
        assert_eq!(stored.display_name, "kept", "excluded as {excluded}");
        assert_eq!(stored.s3key, "k2");
    }
    let unknown = RenamedAccount::on_conflict(vec!["email"])
        .update_all_except(vec!["nickname"])
        .insert(account("x", "k3"))
        .await;
    assert!(unknown.is_err(), "{unknown:?}");
}

/// A transaction whose closure swallowed a failed statement: PostgreSQL has
/// aborted it and would turn the commit into a rollback, so it reports the
/// failure instead of `Ok`; the other backends keep the transaction going and
/// commit the rows written before the failure.
#[tokio::test]
async fn a_transaction_a_failed_statement_aborted_does_not_report_a_commit() {
    if !setup().await {
        return;
    }
    let user = |name: &str| TimestampUser {
        id: 0,
        email: "same@example.com".into(),
        name: name.into(),
        login_count: 0,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };
    let (first, duplicate) = (user("first"), user("duplicate"));
    let result: tideorm::Result<()> = db()
        .transaction(async move |_tx| {
            TimestampUser::create(first).await?;
            let refused = TimestampUser::create(duplicate).await;
            assert!(refused.is_err(), "the email is unique");
            Ok(())
        })
        .await;
    let stored = TimestampUser::query().count().await.expect("count failed");

    if backend::DATABASE_TYPE == DatabaseType::Postgres {
        let error = result.expect_err("an aborted transaction must not report a commit");
        assert!(matches!(error, Error::Transaction { .. }), "{error:?}");
        assert_eq!(stored, 0);
    } else {
        result.expect("the transaction commits");
        assert_eq!(stored, 1);
    }
}

/// Wherever a nested transaction is cancelled, the enclosing one ends
/// consistently: with the nested work (it had committed), with the nested
/// work alone rolled back (it was starting, idle or mid-statement), or with
/// neither (it was committing or rolling back, which leaves the enclosing
/// transaction unable to go on). SQLite's driver knows how such an end came
/// out, so there the enclosing transaction goes on, with the nested work when
/// its commit ran. Never a panic, and never part of the nested work.
#[tokio::test]
async fn a_nested_transaction_cancelled_anywhere_leaves_a_consistent_outcome() {
    use std::future::Future;
    use std::task::Poll;

    if !backend::connect().await {
        return;
    }
    let db = Database::builder()
        .url(backend::database_url())
        .max_connections(1)
        .build()
        .await
        .unwrap();
    let table = format!("cancelled_nested_{}", Uuid::new_v4().simple());
    db.exec_raw(&format!("CREATE TABLE {table}(id BIGINT PRIMARY KEY)"))
        .await
        .unwrap();
    // The first poll never finishes the nested transaction, which yields
    // between its statements, so at least that attempt cancels it.
    let mut cancelled = 0;
    for polls in 1..=12 {
        db.exec_raw(&format!("DELETE FROM {table}")).await.unwrap();
        let (handle, name) = (db.clone(), table.clone());
        let result: tideorm::Result<bool> = db
            .transaction(async move |_| {
                handle
                    .exec_raw(&format!("INSERT INTO {name} VALUES (1)"))
                    .await?;
                let (inner_handle, inner_name) = (handle.clone(), name.clone());
                let mut inner = Box::pin(handle.transaction(async move |_| {
                    inner_handle
                        .exec_raw(&format!("INSERT INTO {inner_name} VALUES (2)"))
                        .await?;
                    tokio::task::yield_now().await;
                    inner_handle
                        .exec_raw(&format!("INSERT INTO {inner_name} VALUES (4)"))
                        .await?;
                    Ok(())
                }));
                let mut finished = false;
                for _ in 0..polls {
                    let polled =
                        std::future::poll_fn(|cx| Poll::Ready(inner.as_mut().poll(cx))).await;
                    if let Poll::Ready(outcome) = polled {
                        outcome?;
                        finished = true;
                        break;
                    }
                    tokio::task::yield_now().await;
                }
                drop(inner);
                handle
                    .exec_raw(&format!("INSERT INTO {name} VALUES (3)"))
                    .await?;
                Ok(finished)
            })
            .await;
        let rows: Vec<i64> = db
            .query_raw_json(&format!("SELECT id FROM {table} ORDER BY id"))
            .await
            .unwrap()
            .iter()
            .map(|row| row["id"].as_i64().unwrap())
            .collect();
        match result {
            Ok(true) => assert_eq!(rows, [1, 2, 3, 4], "after {polls} polls"),
            Ok(false) => {
                cancelled += 1;
                let kept = backend::DATABASE_TYPE == DatabaseType::SQLite && rows == [1, 2, 3, 4];
                assert!(kept || rows == [1, 3], "after {polls} polls: {rows:?}");
            }
            Err(error) => {
                cancelled += 1;
                let error = error.to_string();
                assert!(
                    error.contains("aborted") || error.contains("nested transaction"),
                    "after {polls} polls: {error}"
                );
                assert!(rows.is_empty(), "after {polls} polls: {rows:?}");
            }
        }
    }
    assert!(cancelled > 0, "no attempt cancelled the nested transaction");
    db.exec_raw(&format!("DROP TABLE {table}")).await.unwrap();
}

/// A transaction cancelled anywhere (opening, between or inside its
/// statements, or committing) is all or nothing, and its pooled connection
/// goes back with no transaction open: a write right after it is seen at once
/// from another pool.
#[tokio::test]
async fn a_transaction_cancelled_anywhere_is_all_or_nothing() {
    use std::future::Future;
    use std::task::Poll;

    if !backend::connect().await {
        return;
    }
    let pool = || {
        Database::builder()
            .url(backend::database_url())
            .max_connections(1)
            .build()
    };
    let (db, observer) = (pool().await.unwrap(), pool().await.unwrap());
    let table = format!("cancelled_outer_{}", Uuid::new_v4().simple());
    db.exec_raw(&format!("CREATE TABLE {table}(id BIGINT PRIMARY KEY)"))
        .await
        .unwrap();
    let (mut cancelled, mut finished) = (0, 0);
    for polls in 1..=30 {
        db.exec_raw(&format!("DELETE FROM {table}")).await.unwrap();
        let (handle, name) = (db.clone(), table.clone());
        let mut work = Box::pin(db.transaction(async move |_| {
            for id in 1..=3 {
                handle
                    .exec_raw(&format!("INSERT INTO {name} VALUES ({id})"))
                    .await?;
                tokio::task::yield_now().await;
            }
            Ok(())
        }));
        // Polled only when woken, as an `.await` would, and dropped at the
        // poll after its last, so each count cuts it at a later point.
        let mut left = polls;
        let done = std::future::poll_fn(|cx| {
            if left == 0 {
                return Poll::Ready(Ok(false));
            }
            left -= 1;
            work.as_mut().poll(cx).map(|outcome| outcome.map(|()| true))
        })
        .await
        .unwrap();
        drop(work);
        db.exec_raw(&format!("INSERT INTO {table} VALUES (9)"))
            .await
            .unwrap();
        let rows: Vec<i64> = observer
            .query_raw_json(&format!("SELECT id FROM {table} ORDER BY id"))
            .await
            .unwrap()
            .iter()
            .map(|row| row["id"].as_i64().unwrap())
            .collect();
        if done {
            finished += 1;
            assert_eq!(rows, [1, 2, 3, 9], "after {polls} polls");
        } else {
            // A commit cut off after the server ran it keeps the work.
            cancelled += 1;
            assert!(
                rows == [9] || rows == [1, 2, 3, 9],
                "after {polls} polls: {rows:?}"
            );
        }
    }
    assert!(
        cancelled > 0 && finished > 0,
        "{cancelled} cancelled, {finished} finished"
    );
    db.exec_raw(&format!("DROP TABLE {table}")).await.unwrap();
}

struct NamedSeed(&'static str);

#[tideorm::async_trait::async_trait]
impl Seed for NamedSeed {
    fn name(&self) -> &str {
        self.0
    }

    async fn run(&self, _db: &Database) -> tideorm::Result<()> {
        Ok(())
    }
}

/// A rollback whose last recorded seed the seeder no longer registers — one
/// renamed or removed since it ran — fails naming it, where it rolled nothing
/// back and reported success, which also left `reset()` and `refresh()`
/// doing nothing.
#[tokio::test]
async fn a_rollback_names_the_recorded_seed_it_cannot_find() {
    if !setup().await {
        return;
    }
    Schema::new(backend::DATABASE_TYPE)
        .drop_table_if_exists("_seeds")
        .await
        .expect("failed to drop the seed ledger");
    let registered = || {
        Seeder::new()
            .add(NamedSeed("first"))
            .add(NamedSeed("renamed"))
    };
    registered().run().await.expect("seeding failed");

    let current = Seeder::new().add(NamedSeed("first"));
    let error = current
        .rollback()
        .await
        .expect_err("the last seed is not registered");
    assert!(error.to_string().contains("'renamed'"), "{error}");
    assert!(current.reset().await.is_err());

    let reset = registered().reset().await.expect("reset failed");
    assert_eq!(reset.rolled_back.len(), 2);
}

/// Connect to `backend::database_url()` as `backend::connect` does, with
/// `configure` applied to the configuration first, on one pooled connection.
async fn connect_configured(
    configure: impl FnOnce(TideConfig) -> TideConfig,
) -> tideorm::Result<&'static Database> {
    configure(
        TideConfig::init()
            .database_type(backend::DATABASE_TYPE)
            .database(backend::database_url())
            .max_connections(1),
    )
    .connect()
    .await
}

#[tideorm::model(table = "seeded_notes")]
pub struct SeededNote {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub body: String,
}

struct SeededNoteSeed;

#[tideorm::async_trait::async_trait]
impl Seed for SeededNoteSeed {
    fn name(&self) -> &str {
        "seeded_notes"
    }

    async fn run(&self, _db: &Database) -> tideorm::Result<()> {
        SeededNote::create(SeededNote {
            body: "seeded".into(),
            ..Default::default()
        })
        .await?;
        Ok(())
    }
}

/// `connect()` syncs the schema before it seeds, so a seed can fill a table
/// sync creates; it seeded first, and failed with "no such table".
#[tokio::test]
async fn seeds_run_after_schema_sync_creates_their_table() {
    if !setup().await {
        return;
    }
    let mut schema = Schema::new(backend::DATABASE_TYPE);
    schema
        .drop_table_if_exists("seeded_notes")
        .await
        .expect("drop failed");
    schema
        .drop_table_if_exists("_seeds")
        .await
        .expect("dropping the seed ledger failed");

    connect_configured(|config| {
        config
            .models::<(SeededNote,)>()
            .sync(true)
            .seed(SeededNoteSeed)
            .run_seeds(true)
    })
    .await
    .expect("connect with sync and seeds failed");

    assert_eq!(SeededNote::query().count().await.expect("count failed"), 1);
}

#[tideorm::model(table = "stamped_entries")]
pub struct StampedEntry {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub name: String,
    #[tideorm(default = "CURRENT_TIMESTAMP")]
    pub stamped_at: Option<DateTime<Utc>>,
}

/// Sync adds a column with a current-time default to a table that has rows.
/// SQLite cannot `ADD COLUMN` with such a default to a table with rows, so
/// there it adds the column without one, and warns, where it failed `connect()`.
#[tokio::test]
async fn sync_adds_a_current_time_column_to_a_table_with_rows() {
    if !setup().await {
        return;
    }
    // The database the syncing connect opens again.
    connect_configured(|config| config)
        .await
        .expect("connect failed");
    fresh_table("stamped_entries", |t| {
        t.id();
        t.string("name").not_null();
    })
    .await;
    Database::execute("INSERT INTO stamped_entries (name) VALUES ('old')")
        .await
        .expect("insert failed");

    connect_configured(|config| config.models::<(StampedEntry,)>().sync(true))
        .await
        .expect("sync failed");

    let rows = StampedEntry::query().get().await.expect("read failed");
    assert_eq!(rows.len(), 1);
}

/// A sync schema `name` with a `BIGINT` primary key `id`.
fn sync_table(name: &str) -> tideorm::sync::ModelSchema {
    use tideorm::sync::{ColumnDef, ModelSchema};
    ModelSchema::new(name).column(ColumnDef::new("id", ColumnType::BigInteger).primary_key())
}

/// Drop `tables` in order and run `statements`.
async fn fresh_tables(tables: &[&str], statements: &[&str]) {
    let mut schema = Schema::new(backend::DATABASE_TYPE);
    for table in tables {
        schema
            .drop_table_if_exists(table)
            .await
            .expect("drop failed");
    }
    for sql in statements {
        Database::execute(sql).await.expect(sql);
    }
}

/// `Recreate` drops a referencing table before the table it references,
/// whatever order the models registered in. Dropping `sync_parents` first
/// failed on MySQL and MariaDB, and on SQLite while `sync_children` had rows.
#[tokio::test]
async fn recreate_sync_drops_a_referencing_table_first() {
    use tideorm::sync::{ColumnDef, SyncMode, SyncRegistry, sync_database_with};
    if !setup().await {
        return;
    }
    fresh_tables(
        &["sync_children", "sync_parents"],
        &[
            "CREATE TABLE sync_parents (id BIGINT PRIMARY KEY)",
            "CREATE TABLE sync_children (id BIGINT PRIMARY KEY, parent_id BIGINT, \
             FOREIGN KEY (parent_id) REFERENCES sync_parents (id))",
            "INSERT INTO sync_parents (id) VALUES (1)",
            "INSERT INTO sync_children (id, parent_id) VALUES (1, 1)",
        ],
    )
    .await;
    let db = require_db().expect("global database should be installed");
    SyncRegistry::clear();
    SyncRegistry::register_schema(sync_table("sync_parents"));
    SyncRegistry::register_schema(
        sync_table("sync_children").column(ColumnDef::new("parent_id", ColumnType::BigInteger)),
    );
    let result = sync_database_with(&db, SyncMode::Recreate).await;
    SyncRegistry::clear();
    result.expect("recreate failed");
    for name in ["sync_parents", "sync_children"] {
        let rows = db
            .query_raw_json(&format!("SELECT count(*) AS n FROM {name}"))
            .await
            .expect("count failed");
        assert_eq!(rows[0]["n"], 0, "{name}");
    }
}

/// `Additive` refuses a `NOT NULL` column without a default on a table with
/// rows, which it added as nullable, leaving rows the model cannot read; an
/// empty table takes the column, `NOT NULL` (SQLite added it as nullable).
#[tokio::test]
async fn additive_sync_refuses_a_required_column_on_a_table_with_rows() {
    use tideorm::sync::{ColumnDef, SyncMode, SyncRegistry, sync_database_with};
    if !setup().await {
        return;
    }
    fresh_tables(
        &["sync_filled", "sync_empty"],
        &[
            "CREATE TABLE sync_filled (id BIGINT PRIMARY KEY)",
            "INSERT INTO sync_filled (id) VALUES (1)",
            "CREATE TABLE sync_empty (id BIGINT PRIMARY KEY)",
        ],
    )
    .await;
    let db = require_db().expect("global database should be installed");
    let code = || ColumnDef::new("code", ColumnType::Text).not_null();
    SyncRegistry::clear();
    SyncRegistry::register_schema(sync_table("sync_empty").column(code()));
    SyncRegistry::register_schema(sync_table("sync_filled").column(code()));
    let result = sync_database_with(&db, SyncMode::Additive).await;
    SyncRegistry::clear();
    let message = result.expect_err("sync should refuse").to_string();
    assert!(
        message.contains("'code'") && message.contains("sync_filled"),
        "{message}"
    );
    let code = async |table: &str| {
        let columns = db.catalog().columns(table).await.expect("columns failed");
        columns.into_iter().find(|column| column.name == "code")
    };
    assert!(
        code("sync_empty")
            .await
            .is_some_and(|column| !column.nullable)
    );
    assert!(code("sync_filled").await.is_none());
}

/// Re-running `create_table_if_not_exists`, as after a half-applied
/// migration, keeps the index it made; MySQL, which has no
/// `CREATE INDEX IF NOT EXISTS`, failed on it with "Duplicate key name".
#[tokio::test]
async fn create_table_if_not_exists_runs_twice_with_an_index() {
    if !setup().await {
        return;
    }
    let mut schema = Schema::new(backend::DATABASE_TYPE);
    schema
        .drop_table_if_exists("repeated_tables")
        .await
        .expect("drop failed");
    let build = |t: &mut tideorm::migration::TableBuilder| {
        t.id();
        t.string("email").not_null();
        t.index(&["email"]);
    };
    for run in 0..2 {
        schema
            .create_table_if_not_exists("repeated_tables", build)
            .await
            .unwrap_or_else(|error| panic!("run {run} failed: {error}"));
    }
}

/// A string default is escaped the way the backend reads a literal: MySQL
/// and MariaDB take a backslash as an escape, so `C:\temp\` broke the
/// statement and `domain\user` stored `domainuser`. `now()`, PostgreSQL's
/// spelling of the current time, works on every backend.
#[tokio::test]
async fn migration_defaults_keep_backslashes_and_accept_now() {
    if !setup().await {
        return;
    }
    fresh_table("default_values", |t| {
        t.id();
        t.string("dir").default(r"C:\temp\");
        t.string("who").default(r"domain\user");
        t.string("quote").default("it's");
        t.timestamptz("at")
            .default(DefaultValue::Raw("now()".to_string()));
    })
    .await;
    Database::execute("INSERT INTO default_values (id) VALUES (1)")
        .await
        .expect("insert failed");

    let rows = Database::raw_json("SELECT dir, who, quote, at FROM default_values")
        .await
        .expect("read failed");
    assert_eq!(rows[0]["dir"], serde_json::json!(r"C:\temp\"));
    assert_eq!(rows[0]["who"], serde_json::json!(r"domain\user"));
    assert_eq!(rows[0]["quote"], serde_json::json!("it's"));
    assert!(!rows[0]["at"].is_null(), "{:?}", rows[0]);
}

/// The schema file writes a string default quoted on MySQL, whose catalog
/// reports it bare (`DEFAULT draft` did not parse), and keeps a full-text
/// index: PostgreSQL's expression index was dropped, MySQL's FULLTEXT one
/// became a plain index, and SQLite's FTS5 table was exported as ordinary
/// tables, its shadow tables with it.
#[tokio::test]
async fn write_schema_keeps_string_defaults_and_full_text_indexes() {
    if !setup().await {
        return;
    }
    let full_text = !skip_on(&[DatabaseServer::TiDb], "FULLTEXT index");
    fresh_table("exported_docs", |t| {
        t.id();
        t.string("status").default("draft");
        t.string("note").default("");
        t.text("body");
    })
    .await;
    let index = match backend::DATABASE_TYPE {
        DatabaseType::Postgres => {
            "CREATE INDEX exported_docs_fts ON exported_docs USING GIN (to_tsvector('english', body))"
        }
        DatabaseType::MySQL | DatabaseType::MariaDB => {
            "CREATE FULLTEXT INDEX exported_docs_fts ON exported_docs (body)"
        }
        _ => "CREATE VIRTUAL TABLE exported_docs_fts USING fts5(body, content='exported_docs')",
    };
    if backend::DATABASE_TYPE == DatabaseType::SQLite {
        Database::execute("DROP TABLE IF EXISTS exported_docs_fts")
            .await
            .expect("drop failed");
    }
    if full_text {
        Database::execute(index).await.expect("index failed");
    }
    let file = exported_schema("docs").await;
    if backend::DATABASE_TYPE == DatabaseType::SQLite {
        Database::execute("DROP TABLE exported_docs_fts")
            .await
            .expect("drop failed");
    }

    // CockroachDB's own `SHOW CREATE` writes the export, with defaults and
    // indexes inside CREATE TABLE and identifiers quoted only when needed.
    let cockroach = on(DatabaseServer::CockroachDb);
    let quoted = match backend::DATABASE_TYPE {
        DatabaseType::MySQL | DatabaseType::MariaDB => "`exported_docs`",
        _ if cockroach => "public.exported_docs (",
        _ => "\"exported_docs\"",
    };
    let create = export_statements(&file)
        .into_iter()
        .find(|statement| statement.contains("CREATE TABLE") && statement.contains(quoted))
        .unwrap_or_else(|| panic!("no CREATE TABLE for exported_docs in:\n{file}"));
    let column = |name: &str| {
        create
            .lines()
            .find(|line| line.contains(name))
            .unwrap_or_else(|| panic!("no {name} column in:\n{create}"))
    };
    if backend::DATABASE_TYPE == DatabaseType::Postgres && !cockroach {
        // Defaults are intentionally deferred until after CREATE TABLE so
        // inherited tables can resolve conflicting parent defaults.
        Database::execute("ALTER TABLE exported_docs ALTER COLUMN status DROP DEFAULT, ALTER COLUMN note DROP DEFAULT")
            .await.expect("clear defaults failed");
        for statement in export_statements(&file).into_iter().filter(|statement| {
            statement
                .trim_start()
                .starts_with("ALTER TABLE ONLY public.exported_docs ALTER COLUMN")
        }) {
            Database::execute(statement)
                .await
                .expect("restore default failed");
        }
        Database::execute("INSERT INTO exported_docs(id,body) VALUES(1,'test')")
            .await
            .expect("default insert failed");
        let rows = Database::raw_json("SELECT status,note FROM exported_docs WHERE id=1")
            .await
            .expect("default read failed");
        assert_eq!(rows[0]["status"], "draft");
        assert_eq!(rows[0]["note"], "");
    } else {
        assert!(column("status").contains("'draft'"), "{create}");
        assert!(column("note").contains("''"), "{create}");
    }
    match backend::DATABASE_TYPE {
        DatabaseType::Postgres if !cockroach => {
            // YugabyteDB builds a GIN index as its own `ybgin` access method.
            let method = if on(DatabaseServer::YugabyteDb) {
                "ybgin"
            } else {
                "gin"
            };
            assert!(
                file.contains(&format!(
                    "CREATE INDEX exported_docs_fts ON public.exported_docs USING {method}"
                )),
                "{file}"
            )
        }
        DatabaseType::SQLite => {
            assert!(
                file.contains("CREATE VIRTUAL TABLE exported_docs_fts USING fts5"),
                "{file}"
            );
            assert!(!file.contains("exported_docs_fts_data"), "{file}");
        }
        _ => {
            // CockroachDB and MySQL place the full-text index inside CREATE
            // TABLE. Verify the restored index and defaults by using them.
            let restore = if cockroach {
                assert!(
                    create.contains("INVERTED INDEX exported_docs_fts"),
                    "{create}"
                );
                // The table's sequence comes first.
                export_statements(&file)
                    .into_iter()
                    .filter(|statement| statement.contains("public.exported_docs"))
                    .collect()
            } else {
                vec![create]
            };
            Database::execute("DROP TABLE exported_docs").await.unwrap();
            for statement in restore {
                Database::execute(statement).await.unwrap();
            }
            Database::execute("INSERT INTO exported_docs(body) VALUES('restoredsearchtoken')")
                .await
                .unwrap();
            let search = if cockroach {
                "to_tsvector('english', body) @@ to_tsquery('english', 'restoredsearchtoken')"
            } else if full_text {
                "MATCH(body) AGAINST('restoredsearchtoken')"
            } else {
                "body = 'restoredsearchtoken'"
            };
            let rows = Database::raw_json(&format!(
                "SELECT status,note FROM exported_docs WHERE {search}"
            ))
            .await
            .unwrap();
            assert_eq!(
                rows.len(),
                1,
                "restored full-text index did not find the row"
            );
            assert_eq!(rows[0]["status"], "draft");
            assert_eq!(rows[0]["note"], "");
        }
    }
}

/// CockroachDB's export restores into a database of another name: its
/// `SHOW CREATE` names a view's tables `database.schema.table`, and writes a
/// comment on `public` beside a `CREATE SCHEMA public` that every database
/// already has; the file keeps neither. A schema of its own, an enum, a
/// routine and a trigger come back too, each before what uses it.
#[tokio::test]
async fn write_schema_of_cockroachdb_restores_into_another_database() {
    if !backend::connect().await || !on(DatabaseServer::CockroachDb) {
        return;
    }
    // Dependents first: the routine reads the table, which owns the trigger.
    // The schema goes whole: CockroachDB refuses even `DROP .. IF EXISTS` of
    // a name in a schema that does not exist.
    let cleanup = [
        "DROP SCHEMA IF EXISTS crdb_export_extra CASCADE",
        "DROP VIEW IF EXISTS crdb_export_visible",
        "DROP TABLE IF EXISTS crdb_export_items",
        "DROP FUNCTION IF EXISTS crdb_export_stamp",
    ];
    for statement in cleanup.into_iter().chain([
        "CREATE TABLE crdb_export_items (id INT8 PRIMARY KEY, name STRING NOT NULL)",
        "CREATE VIEW crdb_export_visible AS SELECT id, name FROM crdb_export_items",
        "COMMENT ON SCHEMA public IS 'exported schema'",
        "CREATE SCHEMA crdb_export_extra",
        "CREATE TYPE crdb_export_extra.crdb_export_mood AS ENUM ('calm', 'busy')",
        "CREATE TABLE crdb_export_extra.crdb_export_moods (id INT8 PRIMARY KEY, mood crdb_export_extra.crdb_export_mood NOT NULL)",
        "CREATE FUNCTION crdb_export_extra.crdb_export_count() RETURNS INT8 LANGUAGE SQL AS $$ SELECT count(*) FROM crdb_export_items $$",
        "CREATE FUNCTION crdb_export_stamp() RETURNS TRIGGER LANGUAGE PLpgSQL AS $$ BEGIN NEW.name := upper(NEW.name); RETURN NEW; END $$",
        "CREATE TRIGGER crdb_export_upper BEFORE INSERT ON crdb_export_items FOR EACH ROW EXECUTE FUNCTION crdb_export_stamp()",
    ]) {
        Database::execute(statement).await.expect(statement);
    }
    let file = exported_schema("cockroach_rename").await;
    Database::execute("COMMENT ON SCHEMA public IS NULL")
        .await
        .expect("comment cleared");
    let database = Database::raw_json("SELECT current_database() AS name")
        .await
        .expect("database name read");
    let database = database[0]["name"].as_str().expect("a database name");

    let statements: Vec<&str> = export_statements(&file)
        .into_iter()
        .filter(|statement| {
            statement.contains("crdb_export_") || statement.starts_with("COMMENT ON SCHEMA public")
        })
        .collect();
    let view = statements
        .iter()
        .find(|statement| statement.starts_with("CREATE VIEW"))
        .unwrap_or_else(|| panic!("no view in:\n{file}"));
    assert!(view.contains("crdb_export_items"), "{view}");
    assert!(!view.contains(&format!("{database}.")), "{view}");
    assert!(
        statements.contains(&"COMMENT ON SCHEMA public IS 'exported schema'"),
        "{file}"
    );
    assert!(!file.contains("CREATE SCHEMA public"), "{file}");

    let restored = format!("tideorm_restored_{}", Uuid::new_v4().simple());
    Database::execute(&format!("CREATE DATABASE {restored}"))
        .await
        .expect("create database failed");
    let mut url = url::Url::parse(backend::database_url()).expect("database URL");
    url.set_path(&restored);
    let target = Database::builder()
        .url(url.as_str())
        .max_connections(1)
        .build()
        .await
        .expect("connect to the restored database");
    for statement in &statements {
        target
            .exec_raw(statement)
            .await
            .unwrap_or_else(|error| panic!("{error}\n{statement}"));
    }
    let checks = async {
        // The trigger upper-cases the name, the routine counts the row, and
        // the enum takes only its own labels.
        target
            .exec_raw("INSERT INTO crdb_export_items VALUES (1, 'restored')")
            .await?;
        target
            .exec_raw("INSERT INTO crdb_export_extra.crdb_export_moods VALUES (1, 'busy')")
            .await?;
        let refused = target
            .exec_raw("INSERT INTO crdb_export_extra.crdb_export_moods VALUES (2, 'angry')")
            .await
            .is_err();
        let rows = target
            .query_raw_json(
                "SELECT name, crdb_export_extra.crdb_export_count() AS counted FROM crdb_export_visible",
            )
            .await?;
        Ok::<_, tideorm::Error>((rows, refused))
    }
    .await;
    target.close().await.expect("close failed");
    Database::execute(&format!("DROP DATABASE {restored} CASCADE"))
        .await
        .expect("drop database failed");
    let (rows, refused) = checks.expect("the restored objects work");
    assert_eq!(
        rows,
        [serde_json::json!({"name": "RESTORED", "counted": 1})]
    );
    assert!(refused, "the restored enum took a label it does not have");
    for statement in cleanup {
        Database::execute(statement).await.expect(statement);
    }
}

#[tideorm::model(table = "coded_buyers")]
pub struct CodedBuyer {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub code: Option<String>,
    #[tideorm(
        has_many = "CodedOrder",
        foreign_key = "buyer_code",
        local_key = "code"
    )]
    pub orders: HasMany<CodedOrder>,
}

#[tideorm::model(table = "coded_orders")]
pub struct CodedOrder {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub buyer_code: Option<String>,
    pub name: String,
}

/// An owner whose `local_key` is NULL has no related rows; the lookup read
/// the NULL as `IS NULL` and loaded every row that points nowhere.
#[tokio::test]
async fn a_null_local_key_relates_no_rows() {
    if !setup().await {
        return;
    }
    fresh_table("coded_buyers", |t| {
        t.id();
        t.string("code");
    })
    .await;
    fresh_table("coded_orders", |t| {
        t.id();
        t.string("buyer_code");
        t.string("name").not_null();
    })
    .await;
    for (code, name) in [(None, "orphan"), (Some("x"), "x's")] {
        CodedOrder::create(CodedOrder {
            buyer_code: code.map(str::to_string),
            name: name.into(),
            ..Default::default()
        })
        .await
        .expect("create order failed");
    }
    let buyer = CodedBuyer::create(CodedBuyer::default())
        .await
        .expect("create buyer failed");

    assert!(buyer.orders.load().await.expect("load failed").is_empty());
    assert_eq!(buyer.orders.count().await.expect("count failed"), 0);
    assert!(!buyer.orders.exists().await.expect("exists failed"));
}

#[tideorm::model(table = "keyed_categories")]
pub struct KeyedCategory {
    #[tideorm(primary_key, auto_increment)]
    pub category_id: i64,
    pub parent_id: Option<i64>,
    pub name: String,
    #[tideorm(foreign_key = "parent_id")]
    pub parent: SelfRef<KeyedCategory>,
    #[tideorm(foreign_key = "parent_id")]
    pub children: SelfRefMany<KeyedCategory>,
}

/// A self-referencing relation keys by the primary key, whatever its column
/// is called; `parent.load()` ran `WHERE id = ?` and `load_tree` failed.
#[tokio::test]
async fn a_self_reference_keys_by_a_primary_key_not_named_id() {
    if !setup().await {
        return;
    }
    fresh_table("keyed_categories", |t| {
        t.big_increments("category_id");
        t.big_integer("parent_id");
        t.string("name").not_null();
    })
    .await;
    let root = KeyedCategory::create(KeyedCategory {
        name: "root".into(),
        ..Default::default()
    })
    .await
    .expect("create failed");
    let child = KeyedCategory::create(KeyedCategory {
        parent_id: Some(root.category_id),
        name: "child".into(),
        ..Default::default()
    })
    .await
    .expect("create failed");

    let parent = child.parent.load().await.expect("parent load failed");
    assert_eq!(parent.map(|parent| parent.name).as_deref(), Some("root"));
    let tree = root.children.load_tree(3).await.expect("load_tree failed");
    assert_eq!(tree.len(), 1);
}

#[tideorm::model(table = "tenant_tree_nodes")]
pub struct TenantTreeNode {
    #[tideorm(primary_key)]
    pub id: i64,
    #[tideorm(primary_key)]
    pub tenant: i64,
    pub code: String,
    pub parent_code: Option<String>,
    #[tideorm(foreign_key = "parent_code", local_key = "code")]
    pub children: SelfRefMany<TenantTreeNode>,
}

/// `load_tree` matches the walked rows back by the whole primary key; joining
/// on its first column alone also returned another tenant's row with the same id.
#[tokio::test]
async fn a_tree_walk_matches_rows_by_the_whole_composite_key() {
    if !setup().await {
        return;
    }
    fresh_table("tenant_tree_nodes", |t| {
        t.big_integer("id").not_null();
        t.big_integer("tenant").not_null();
        t.string("code").not_null();
        t.string("parent_code");
        t.primary_key(&["id", "tenant"]);
    })
    .await;
    for (id, tenant, code, parent) in [
        (1, 1, "root", None),
        (2, 1, "child", Some("root")),
        (3, 1, "grandchild", Some("child")),
        (2, 2, "other_child", None),
        (3, 2, "other_grandchild", None),
    ] {
        TenantTreeNode::create(TenantTreeNode {
            id,
            tenant,
            code: code.into(),
            parent_code: parent.map(str::to_string),
            ..Default::default()
        })
        .await
        .expect("create failed");
    }
    let root = TenantTreeNode::query()
        .where_eq("code", "root")
        .first()
        .await
        .expect("root query failed")
        .expect("root row missing");

    let tree = root.children.load_tree(3).await.expect("load_tree failed");
    let codes: Vec<_> = tree.iter().map(|node| node.code.as_str()).collect();
    assert_eq!(codes, ["child", "grandchild"]);
}

#[tideorm::model(table = "renamed_link_labels")]
pub struct RenamedLinkLabel {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub name: String,
}

#[tideorm::model(table = "renamed_link_articles")]
pub struct RenamedLinkArticle {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub title: String,
    #[tideorm(
        has_many_through = "RenamedLinkLabel",
        pivot = "renamed_links",
        foreign_key = "article_id",
        related_key = "label_id"
    )]
    pub labels: HasManyThrough<RenamedLinkLabel, RenamedLink>,
}

#[tideorm::model(table = "renamed_links")]
pub struct RenamedLink {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    #[tideorm(column = "aid")]
    pub article_id: i64,
    #[tideorm(column = "lid")]
    pub label_id: i32,
}

/// Pivot keys may name fields of renamed columns, and a pivot key of another
/// integer type than the owner's still links it: `attach` and `load` named
/// the field as a column, and PostgreSQL's eager load refused an INT4 key
/// read as INT8. A pair the pivot holds twice is one related row.
#[tokio::test]
async fn pivots_resolve_renamed_keys_and_other_key_types() {
    if !setup().await {
        return;
    }
    fresh_table("renamed_link_labels", |t| {
        t.id();
        t.string("name").not_null();
    })
    .await;
    fresh_table("renamed_link_articles", |t| {
        t.id();
        t.string("title").not_null();
    })
    .await;
    fresh_table("renamed_links", |t| {
        t.id();
        t.big_integer("aid").not_null();
        t.integer("lid").not_null();
    })
    .await;
    let article = RenamedLinkArticle::create(RenamedLinkArticle {
        title: "a".into(),
        ..Default::default()
    })
    .await
    .expect("create failed");
    let label = RenamedLinkLabel::create(RenamedLinkLabel {
        name: "l".into(),
        ..Default::default()
    })
    .await
    .expect("create failed");

    article
        .labels
        .attach(label.id)
        .await
        .expect("attach failed");
    RenamedLink::create(RenamedLink {
        article_id: article.id,
        label_id: label.id as i32,
        ..Default::default()
    })
    .await
    .expect("second pivot row failed");

    assert_eq!(article.labels.load().await.expect("load failed").len(), 1);
    assert_eq!(article.labels.count().await.expect("count failed"), 1);
    let eager = RenamedLinkArticle::query()
        .with("labels")
        .get()
        .await
        .expect("eager load failed");
    assert_eq!(
        eager[0].labels.get_cached().map(|labels| labels.len()),
        Some(1)
    );
}

#[tideorm::model(table = "natural_accounts")]
pub struct NaturalAccount {
    #[tideorm(primary_key)]
    pub id: Uuid,
    pub email: String,
    pub role: String,
    pub name: String,
}

/// `update_all_except` keeps the key of the row it conflicts with, as the
/// default upsert does; it wrote the new key over it.
#[tokio::test]
async fn update_all_except_keeps_the_stored_key() {
    if !setup().await {
        return;
    }
    fresh_table("natural_accounts", |t| {
        t.uuid("id").primary_key();
        t.string("email").not_null();
        t.string("role").not_null();
        t.string("name").not_null();
        t.unique_index(&["email"]);
    })
    .await;
    let first = NaturalAccount::create(NaturalAccount {
        id: Uuid::new_v4(),
        email: "a@example.com".into(),
        role: "admin".into(),
        name: "first".into(),
    })
    .await
    .expect("create failed");

    NaturalAccount::on_conflict(vec!["email"])
        .update_all_except(vec!["role"])
        .insert(NaturalAccount {
            id: Uuid::new_v4(),
            email: "a@example.com".into(),
            role: "user".into(),
            name: "second".into(),
        })
        .await
        .expect("upsert failed");

    let stored = NaturalAccount::query()
        .first()
        .await
        .expect("query failed")
        .expect("the account is missing");
    assert_eq!(stored.id, first.id);
    assert_eq!(
        (stored.name.as_str(), stored.role.as_str()),
        ("second", "admin")
    );
}

#[tideorm::model(table = "assigned_documents")]
pub struct AssignedDocument {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub data: serde_json::Value,
    pub payload: Option<Vec<u8>>,
}

/// A batch `set()` binds a JSON column's document as JSON and bytes as
/// bytes: PostgreSQL refused JSON bound as text, and SQLite and MySQL stored
/// the bytes' JSON text in the BLOB.
#[tokio::test]
async fn batch_set_binds_json_and_bytes_as_their_types() {
    if !setup().await {
        return;
    }
    fresh_table("assigned_documents", |t| {
        t.id();
        t.jsonb("data").not_null();
        t.binary("payload");
    })
    .await;
    let document = AssignedDocument::create(AssignedDocument {
        data: serde_json::json!({ "a": 0 }),
        ..Default::default()
    })
    .await
    .expect("create failed");

    AssignedDocument::update_all()
        .set("data", serde_json::json!({ "a": 1, "tags": ["x"] }))
        .set("payload", vec![0xDE_u8, 0xAD])
        .where_eq("id", document.id)
        .execute()
        .await
        .expect("update failed");

    let stored = AssignedDocument::find(document.id)
        .await
        .expect("find failed")
        .expect("the document is missing");
    assert_eq!(stored.data, serde_json::json!({ "a": 1, "tags": ["x"] }));
    assert_eq!(stored.payload, Some(vec![0xDE, 0xAD]));
}

#[tideorm::model(table = "renamed_profiles")]
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RenamedProfile {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub display_name: Option<String>,
}

/// A model whose own `Serialize` renames fields is read from the database on
/// every query rather than from the cache, whose copy TideORM's `Deserialize`
/// read back without the renamed fields.
#[tokio::test]
async fn a_renaming_serialize_derive_does_not_corrupt_cache_hits() {
    if !setup().await {
        return;
    }
    fresh_table("renamed_profiles", |t| {
        t.id();
        t.string("display_name");
    })
    .await;
    RenamedProfile::create(RenamedProfile {
        display_name: Some("Ada".into()),
        ..Default::default()
    })
    .await
    .expect("create failed");

    QueryCache::global().enable();
    let ttl = std::time::Duration::from_secs(60);
    let first = RenamedProfile::query().cache(ttl).get().await;
    let second = RenamedProfile::query().cache(ttl).get().await;
    QueryCache::global().disable();
    for rows in [first, second] {
        let rows = rows.expect("read failed");
        assert_eq!(rows[0].display_name.as_deref(), Some("Ada"));
    }
}

#[tideorm::model(table = "refused_notes")]
pub struct RefusedNote {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub body: String,
}

impl Callbacks for RefusedNote {
    fn before_save(&mut self) -> tideorm::Result<()> {
        Err(Error::validation("body", "saves are refused"))
    }
}

/// An upsert keyed by an auto-increment key the database has not numbered
/// yet inserts the row; it stored the placeholder `0` (PostgreSQL, SQLite),
/// or inserted a row and then failed to reload it (MySQL). Like every
/// upsert it runs no callback, where going through `create()` ran them.
#[tokio::test]
async fn an_upsert_on_an_unnumbered_key_creates_the_row() {
    if !setup().await {
        return;
    }
    let created = TestUser::insert_or_update(user("zero@example.com", "zero", 1, true), vec!["id"])
        .await
        .expect("upsert failed");
    assert_ne!(created.id, 0);
    let ids: Vec<i64> = TestUser::query().pluck("id").await.expect("pluck failed");
    assert_eq!(ids, vec![created.id]);

    fresh_table("refused_notes", |t| {
        t.id();
        t.string("body").not_null();
    })
    .await;
    let note = || RefusedNote {
        id: 0,
        body: "kept".into(),
    };
    assert!(RefusedNote::create(note()).await.is_err());
    let upserted = RefusedNote::insert_or_update(note(), vec!["id"])
        .await
        .expect("the upsert ran a callback");
    assert_ne!(upserted.id, 0);
}

#[tideorm::model(table = "guarded_rows", soft_delete)]
pub struct GuardedRow {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub name: String,
    pub deleted_at: Option<DateTime<Utc>>,
}

impl Callbacks for GuardedRow {
    fn before_delete(&self) -> tideorm::Result<()> {
        if self.name == "admin" {
            return Err(Error::validation("name", "the admin cannot be deleted"));
        }
        Ok(())
    }
}

/// `soft_delete()` is `delete()` on a soft-delete model: its delete callbacks
/// run, and a deleted row keeps its stamp. It updated the row directly.
#[tokio::test]
async fn soft_delete_runs_the_delete_callbacks_and_keeps_the_stamp() {
    if !setup().await {
        return;
    }
    fresh_table("guarded_rows", |t| {
        t.id();
        t.string("name").not_null();
        t.timestamptz("deleted_at");
    })
    .await;
    let admin = GuardedRow::create(GuardedRow {
        name: "admin".into(),
        ..Default::default()
    })
    .await
    .expect("create failed");
    assert!(admin.clone().soft_delete().await.is_err());
    assert!(
        GuardedRow::find(admin.id)
            .await
            .expect("find failed")
            .is_some()
    );

    let guest = GuardedRow::create(GuardedRow {
        name: "guest".into(),
        ..Default::default()
    })
    .await
    .expect("create failed");
    let deleted = guest.soft_delete().await.expect("soft delete failed");
    let stamp = deleted.deleted_at.expect("the row is stamped");
    let again = deleted
        .soft_delete()
        .await
        .expect("second soft delete failed");
    assert_eq!(again.deleted_at, Some(stamp), "the first stamp stays");
}

/// `save_with_many` saves each child, so one already stored is updated; it
/// inserted it again.
#[tokio::test]
async fn save_with_many_updates_stored_children() {
    if !setup().await {
        return;
    }
    fresh_eager_tables().await;
    let owner = EagerOwner::create(EagerOwner {
        name: "o".into(),
        ..Default::default()
    })
    .await
    .expect("create failed");
    let mut pet = EagerPet::create(EagerPet {
        owner_id: owner.id as i32,
        name: "p".into(),
        ..Default::default()
    })
    .await
    .expect("create failed");
    pet.name = "renamed".into();

    owner
        .save_with_many(vec![pet], "owner_id")
        .await
        .expect("save_with_many failed");
    let names: Vec<String> = EagerPet::query().pluck("name").await.expect("pluck failed");
    assert_eq!(names, vec!["renamed".to_string()]);
}

#[tideorm::model(table = "timed_events")]
pub struct TimedEvent {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub at: DateTime<Utc>,
}

/// Aggregates read as the columns they summarize: a second MAX of a
/// timestamp decodes like the first, and a count of a joined boolean column
/// is a number. A MIN or MAX of a boolean is left to backends that have one.
#[tokio::test]
async fn aggregates_decode_each_value_by_its_column() {
    if !setup().await {
        return;
    }
    fresh_table("timed_events", |t| {
        t.id();
        t.timestamptz("at").not_null();
    })
    .await;
    let now = Utc::now();
    for at in [now - chrono::Duration::hours(1), now] {
        TimedEvent::create(TimedEvent {
            at,
            ..Default::default()
        })
        .await
        .expect("create failed");
    }
    let (first, last): (Option<DateTime<Utc>>, Option<DateTime<Utc>>) = TimedEvent::query()
        .aggregates(&[Aggregate::min("at"), Aggregate::max("at")])
        .await
        .expect("aggregates failed");
    assert!(first.expect("a first event") < last.expect("a last event"));

    for (email, active) in [("a@example.com", true), ("b@example.com", false)] {
        TestUser::create(user(email, "n", 1, active))
            .await
            .expect("create failed");
    }
    for email in ["a@example.com", "b@example.com"] {
        CallbackUser::create(CallbackUser {
            email: email.into(),
            name: "c".into(),
            ..Default::default()
        })
        .await
        .expect("create failed");
    }
    let distinct = CallbackUser::query()
        .inner_join("test_users", "callback_users.email", "test_users.email")
        .count_distinct("test_users.active")
        .await
        .expect("count_distinct failed");
    assert_eq!(distinct, 2);
}

/// A union reads a plucked column, and orders by a column, off its result
/// rows: `pluck` rewrote the first query's projection only, and an
/// `ORDER BY "table"."column"` is refused on a union.
#[tokio::test]
async fn a_union_plucks_and_orders_by_result_columns() {
    if !setup().await {
        return;
    }
    for (email, name) in [
        ("a@example.com", "ann"),
        ("b@example.com", "bob"),
        ("c@example.com", "cat"),
    ] {
        TestUser::create(user(email, name, 1, true))
            .await
            .expect("create failed");
    }
    let union = || {
        TestUser::query()
            .where_eq("name", "cat")
            .union(TestUser::query().where_eq("name", "ann"))
    };

    let mut names: Vec<String> = union().pluck("name").await.expect("pluck failed");
    names.sort();
    assert_eq!(names, vec!["ann".to_string(), "cat".to_string()]);

    let ordered = union()
        .order_asc("test_users.name")
        .get()
        .await
        .expect("ordered union failed");
    let ordered: Vec<&str> = ordered.iter().map(|user| user.name.as_str()).collect();
    assert_eq!(ordered, vec!["ann", "cat"]);
}

/// `count()` of a grouped join counts its groups when two grouping columns
/// share a name, which the derived table named twice on MySQL.
#[tokio::test]
async fn a_grouped_join_counts_groups_whose_columns_share_a_name() {
    if !setup().await {
        return;
    }
    for (email, name) in [("a@example.com", "ann"), ("b@example.com", "bob")] {
        TestUser::create(user(email, name, 1, true))
            .await
            .expect("create failed");
        CallbackUser::create(CallbackUser {
            email: email.into(),
            name: name.into(),
            ..Default::default()
        })
        .await
        .expect("create failed");
    }
    let groups = TestUser::query()
        .inner_join("callback_users", "test_users.email", "callback_users.email")
        .group_by("test_users.name")
        .group_by("callback_users.name")
        .count()
        .await
        .expect("count failed");
    assert_eq!(groups, 2);
}

/// `chunk()` of a join with a `limit()` hands over the limited rows; its last
/// batch, cut short by the limit, was taken for a run of one key and failed.
#[tokio::test]
async fn chunk_of_a_limited_join_hands_over_the_limited_rows() {
    if !setup().await {
        return;
    }
    for index in 0..12 {
        let email = format!("user{index:02}@example.com");
        TestUser::create(user(&email, &format!("u{index:02}"), 1, true))
            .await
            .expect("create failed");
        CallbackUser::create(CallbackUser {
            email,
            name: "c".into(),
            ..Default::default()
        })
        .await
        .expect("create failed");
    }

    for chunk_size in [100, 1] {
        let mut seen = 0;
        TestUser::query()
            .inner_join("callback_users", "test_users.email", "callback_users.email")
            .limit(10)
            .chunk(chunk_size, |batch| {
                seen += batch.len();
                async { Ok(()) }
            })
            .await
            .unwrap_or_else(|error| panic!("chunk({chunk_size}) failed: {error}"));
        assert_eq!(seen, 10, "chunk({chunk_size})");
    }
}

/// A `get_json()` output is typed by where it comes from: an expression
/// named like a model field is read as what it is, and a model column under
/// an alias by the column's type. `COUNT(*) AS active` came back `true` on
/// SQLite, read as the model's boolean `active`.
#[tokio::test]
async fn projected_outputs_are_typed_by_their_source_not_their_name() {
    if !setup().await {
        return;
    }
    seed_users(3).await;

    let counted = TestUser::query()
        .select_raw("COUNT(*) AS active")
        .get_json()
        .await
        .expect("count failed");
    assert_eq!(counted, vec![json!({ "active": 3 })]);

    let aliased = TestUser::query()
        .select(vec!["active AS enabled"])
        .where_eq("id", 2)
        .get_json()
        .await
        .expect("read failed");
    assert_eq!(aliased, vec![json!({ "enabled": true })]);
}

#[tideorm::model(table = "optional_email_contacts")]
pub struct OptionalEmailContact {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub email: Option<String>,
    pub name: String,
}

/// An upsert on a unique column holding NULL inserts, since NULL matches no
/// stored row, and returns the row it inserted. It read the row back by
/// `email = NULL`, which finds none, and reported a failure after writing.
#[tokio::test]
async fn an_upsert_on_a_null_conflict_value_returns_the_row_it_inserted() {
    if !setup().await {
        return;
    }
    fresh_table("optional_email_contacts", |t| {
        t.id();
        t.string("email").unique();
        t.string("name").not_null();
    })
    .await;
    let contact = |email: Option<&str>, name: &str| OptionalEmailContact {
        id: 0,
        email: email.map(str::to_string),
        name: name.to_string(),
    };

    let first = OptionalEmailContact::insert_or_update(contact(None, "first"), vec!["email"])
        .await
        .expect("the first upsert failed");
    let second = OptionalEmailContact::insert_or_update(contact(None, "second"), vec!["email"])
        .await
        .expect("the second upsert failed");
    assert_ne!(first.id, second.id);
    assert_eq!(
        (first.name.as_str(), second.name.as_str()),
        ("first", "second")
    );
    assert_eq!(
        OptionalEmailContact::count().await.expect("count failed"),
        2
    );

    // A value still finds its row.
    let set =
        OptionalEmailContact::insert_or_update(contact(Some("a@x.test"), "set"), vec!["email"])
            .await
            .expect("upsert failed");
    let reset =
        OptionalEmailContact::insert_or_update(contact(Some("a@x.test"), "reset"), vec!["email"])
            .await
            .expect("upsert failed");
    assert_eq!((set.id, reset.name.as_str()), (reset.id, "reset"));
}

#[tideorm::model(table = "distinct_amounts")]
pub struct DistinctAmount {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub amount: i64,
}

/// An aggregate over a `distinct()` or `union()` query reads a column by the
/// name the projection gives it. `sum("amount")` over `amount AS total` read
/// a column the derived table does not have, which SQLite took for the text
/// `'amount'` and summed to 0.
#[tokio::test]
async fn aggregates_over_a_fixed_projection_read_its_aliases() {
    if !setup().await {
        return;
    }
    fresh_table("distinct_amounts", |t| {
        t.id();
        t.big_integer("amount").not_null();
    })
    .await;
    for amount in [10, 20, 20] {
        DistinctAmount { id: 0, amount }
            .save()
            .await
            .expect("save failed");
    }
    let totals = || {
        DistinctAmount::query()
            .select(vec!["amount AS total"])
            .distinct()
    };

    let sum: i64 = totals().sum("amount").await.expect("sum failed");
    assert_eq!(sum, 30);
    let largest: Option<i64> = totals().max("amount").await.expect("max failed");
    assert_eq!(largest, Some(20));

    let error = totals()
        .sum::<i64>("id")
        .await
        .expect_err("a column the projection leaves out is refused");
    assert!(
        error.to_string().contains("'id' is not one of them"),
        "{error}"
    );

    let unioned: Vec<i64> = DistinctAmount::query()
        .select(vec!["amount AS total"])
        .where_eq("amount", 10)
        .union(
            DistinctAmount::query()
                .select(vec!["amount AS total"])
                .where_eq("amount", 20),
        )
        .order_by("amount", Order::Asc)
        .pluck("amount")
        .await
        .expect("pluck failed");
    assert_eq!(unioned, vec![10, 20]);
}

/// On PostgreSQL, MySQL and MariaDB the schema file keeps what makes rows
/// valid: foreign keys, `CHECK` constraints, generated columns, a unique
/// index's `INCLUDE` columns, and a text default that merely starts like
/// `CURRENT_TIMESTAMP`. Restored from the file, the tables refuse what the
/// originals refused.
#[tokio::test]
async fn write_schema_keeps_constraints_and_generated_columns() {
    if !setup().await || backend::DATABASE_TYPE == DatabaseType::SQLite {
        return;
    }
    let create = if backend::DATABASE_TYPE == DatabaseType::Postgres {
        [
            "CREATE TABLE exported_parents (id BIGSERIAL PRIMARY KEY, email TEXT NOT NULL, \
             label TEXT NOT NULL DEFAULT 'CURRENT_TIMESTAMP is text')",
            "CREATE UNIQUE INDEX exported_parents_email ON exported_parents (email) \
             INCLUDE (label)",
            "CREATE TABLE exported_children (id BIGSERIAL PRIMARY KEY, \
             parent_id BIGINT NOT NULL REFERENCES exported_parents (id) ON DELETE CASCADE, \
             price NUMERIC(10,2) NOT NULL, quantity INTEGER NOT NULL, \
             total NUMERIC GENERATED ALWAYS AS (price * quantity) STORED, \
             status TEXT NOT NULL DEFAULT 'new', \
             CONSTRAINT exported_children_quantity CHECK (quantity >= 0), \
             CONSTRAINT exported_children_status CHECK (status IN ('new', 'done')))",
        ]
    } else {
        [
            "CREATE TABLE exported_parents (id BIGINT AUTO_INCREMENT PRIMARY KEY, \
             email VARCHAR(100) NOT NULL, \
             label VARCHAR(100) NOT NULL DEFAULT 'CURRENT_TIMESTAMP is text') ENGINE=InnoDB",
            "CREATE UNIQUE INDEX exported_parents_email ON exported_parents (email)",
            "CREATE TABLE exported_children (id BIGINT AUTO_INCREMENT PRIMARY KEY, \
             parent_id BIGINT NOT NULL, price DECIMAL(10,2) NOT NULL, quantity INT NOT NULL, \
             total DECIMAL(20,2) GENERATED ALWAYS AS (price * quantity) STORED, \
             status VARCHAR(10) NOT NULL DEFAULT 'new', \
             CONSTRAINT exported_children_parent FOREIGN KEY (parent_id) \
             REFERENCES exported_parents (id) ON DELETE CASCADE, \
             CONSTRAINT exported_children_quantity CHECK (quantity >= 0), \
             CONSTRAINT exported_children_status CHECK (status IN ('new', 'done'))) \
             ENGINE=InnoDB",
        ]
    };
    let drop = || async {
        for table in ["exported_children", "exported_parents"] {
            Database::execute(&format!("DROP TABLE IF EXISTS {table}"))
                .await
                .expect("drop failed");
        }
    };
    drop().await;
    for statement in create {
        Database::execute(statement).await.expect("setup failed");
    }
    let file = exported_schema("constraints").await;

    drop().await;
    for statement in export_statements(&file).into_iter().filter(|statement| {
        statement.contains("exported_parents") || statement.contains("exported_children")
    }) {
        Database::execute(statement.trim())
            .await
            .unwrap_or_else(|error| panic!("{error}\n{statement}\nin:\n{file}"));
    }

    let refuses = |sql: String| {
        let file = file.clone();
        async move {
            assert!(
                Database::execute(&sql).await.is_err(),
                "the restored schema took {sql}\n{file}"
            );
        }
    };
    Database::execute("INSERT INTO exported_parents (email) VALUES ('a@x.test')")
        .await
        .unwrap_or_else(|error| panic!("{error}\n{file}"));
    let parents = Database::raw_json("SELECT id, label FROM exported_parents")
        .await
        .expect("read failed");
    assert_eq!(
        parents[0]["label"],
        json!("CURRENT_TIMESTAMP is text"),
        "{file}"
    );
    let parent = parents[0]["id"].as_i64().expect("an id");

    refuses("INSERT INTO exported_parents (email, label) VALUES ('a@x.test', 'other')".into())
        .await;
    refuses(
        "INSERT INTO exported_children (parent_id, price, quantity) VALUES (999999, 1, 1)".into(),
    )
    .await;
    // TiDB drops a CHECK as it creates the table unless
    // `tidb_enable_check_constraint` is set globally (off by default)
    if !skip_on(&[DatabaseServer::TiDb], "CHECK constraint by default") {
        refuses(format!(
            "INSERT INTO exported_children (parent_id, price, quantity) VALUES ({parent}, 1, -1)"
        ))
        .await;
        refuses(format!(
            "INSERT INTO exported_children (parent_id, price, quantity, status) \
             VALUES ({parent}, 1, 1, 'bogus')"
        ))
        .await;
    }

    Database::execute(&format!(
        "INSERT INTO exported_children (parent_id, price, quantity) VALUES ({parent}, 2.50, 4)"
    ))
    .await
    .unwrap_or_else(|error| panic!("{error}\n{file}"));
    let children = Database::raw_json("SELECT total FROM exported_children")
        .await
        .expect("read failed");
    let total = match &children[0]["total"] {
        serde_json::Value::String(text) => text.parse::<f64>().ok(),
        other => other.as_f64(),
    };
    assert_eq!(total, Some(10.0), "{file}");

    // The foreign key kept its action.
    Database::execute("DELETE FROM exported_parents")
        .await
        .expect("delete failed");
    let left = Database::raw_json("SELECT COUNT(*) AS n FROM exported_children")
        .await
        .expect("count failed");
    assert_eq!(left[0]["n"], json!(0), "{file}");
    drop().await;
}

#[tideorm::model(table = "upsert_handles")]
pub struct UpsertHandle {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub email: String,
    pub username: String,
    pub name: String,
}

/// An upsert writes only the row its conflict columns name. MySQL's `ON
/// DUPLICATE KEY UPDATE` fires on any unique key, so an upsert on `email`
/// used to update the row a taken `username` matched, and then fail after
/// writing it, as no row held the new email.
#[tokio::test]
async fn an_upsert_writes_only_the_row_its_conflict_columns_name() {
    if !setup().await {
        return;
    }
    fresh_table("upsert_handles", |t| {
        t.id();
        t.string("email").not_null().unique();
        t.string("username").not_null().unique();
        t.string("name").not_null();
    })
    .await;
    let handle = |email: &str, username: &str, name: &str| UpsertHandle {
        id: 0,
        email: email.into(),
        username: username.into(),
        name: name.into(),
    };
    for (email, username, name) in [("a@x", "alice", "A"), ("b@x", "bob", "B")] {
        handle(email, username, name)
            .save()
            .await
            .expect("save failed");
    }
    let rows = || async {
        UpsertHandle::query()
            .order_by("id", Order::Asc)
            .get()
            .await
            .expect("read failed")
            .into_iter()
            .map(|row| format!("{} {} {}", row.email, row.username, row.name))
            .collect::<Vec<_>>()
    };

    // A new email beside a taken username is a duplicate, not an update of
    // the username's row.
    let refused = UpsertHandle::on_conflict(vec!["email"])
        .update_columns(vec!["name"])
        .insert(handle("c@x", "alice", "Z"))
        .await;
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(rows().await, ["a@x alice A", "b@x bob B"]);

    // An email that exists updates its own row, whichever row the other key
    // would match.
    let updated = UpsertHandle::on_conflict(vec!["email"])
        .update_columns(vec!["name"])
        .insert(handle("a@x", "bob", "Z"))
        .await
        .expect("upsert failed");
    assert_eq!(
        format!("{} {} {}", updated.email, updated.username, updated.name),
        "a@x alice Z"
    );
    assert_eq!(rows().await, ["a@x alice Z", "b@x bob B"]);
}

/// Insert products named by the given JSON text for `metadata`, or SQL NULL.
async fn seed_documents(documents: &[(&str, Option<&str>)]) {
    for (name, document) in documents {
        let metadata = match document {
            Some(text) => format!("'{text}'"),
            None => "NULL".to_string(),
        };
        Database::execute(&format!(
            "INSERT INTO test_products (name, category, price, metadata) \
             VALUES ('{name}', 'json', 1, {metadata})"
        ))
        .await
        .expect("failed to seed a document");
    }
}

/// The names of the products `query` reads, sorted.
async fn product_names(query: QueryBuilder<TestProduct>) -> Vec<String> {
    let mut names: Vec<String> = query
        .get()
        .await
        .expect("the query failed")
        .into_iter()
        .map(|product| product.name)
        .collect();
    names.sort();
    names
}

/// On a JSON column a JSON `null` value is the `null` document and `None` is
/// SQL NULL, so a delete by the one leaves the other.
#[tokio::test]
async fn json_null_and_sql_null_are_told_apart() {
    if !setup().await {
        return;
    }
    seed_documents(&[
        ("sql_null", None),
        ("json_null", Some("null")),
        ("document", Some(r#"{"a": 1}"#)),
    ])
    .await;

    let null = serde_json::Value::Null;
    assert_eq!(
        product_names(TestProduct::query().where_eq("metadata", null.clone())).await,
        ["json_null"]
    );
    assert_eq!(
        product_names(TestProduct::query().where_eq("metadata", Some(null.clone()))).await,
        ["json_null"]
    );
    assert_eq!(
        product_names(TestProduct::query().where_eq("metadata", None::<serde_json::Value>)).await,
        ["sql_null"]
    );
    assert_eq!(
        product_names(TestProduct::query().where_not("metadata", null.clone())).await,
        ["document"]
    );

    // Members read the same way.
    let document = serde_json::json!({"a": 1});
    assert_eq!(
        product_names(
            TestProduct::query().where_in("metadata", vec![null.clone(), document.clone()])
        )
        .await,
        ["document", "json_null"]
    );
    assert_eq!(
        product_names(TestProduct::query().where_in("metadata", vec![None, Some(null.clone())]))
            .await,
        ["json_null", "sql_null"]
    );
    assert_eq!(
        product_names(
            TestProduct::query().where_in("metadata", vec![None, Some(document.clone())])
        )
        .await,
        ["document", "sql_null"]
    );
    assert_eq!(
        product_names(TestProduct::query().where_not_in("metadata", vec![null.clone()])).await,
        ["document"]
    );

    // Leaving the JSON `null` document out is a filter, on which a mutation
    // may run, where leaving SQL NULL out of a column is none.
    let deleted = TestProduct::query()
        .where_not("metadata", null.clone())
        .delete()
        .await
        .expect("the delete failed");
    assert_eq!(deleted, 1);
    let deleted = TestProduct::query()
        .where_not_in("metadata", vec![null.clone()])
        .delete()
        .await
        .expect("the delete failed");
    assert_eq!(deleted, 0);
    assert!(
        TestProduct::query()
            .where_not("name", None::<String>)
            .delete()
            .await
            .is_err()
    );
    let deleted = TestProduct::query()
        .where_eq("metadata", null)
        .delete()
        .await
        .expect("the delete failed");
    assert_eq!(deleted, 1);
    assert_eq!(product_names(TestProduct::query()).await, ["sql_null"]);
}

/// JSON key and path existence read paths strictly on every backend: a key
/// exists only in an object, a step never looks inside an array it does not
/// index nor indexes a non-array, and the documented `a.b` form starts at
/// the root. A member holding JSON `null` exists, and a `NULL` column matches
/// neither a test nor its negation.
#[tokio::test]
async fn json_existence_agrees_across_backends() {
    if !setup().await {
        return;
    }
    seed_documents(&[
        ("object", Some(r#"{"a": {"b": [10, {"c": null}]}, "k": 1}"#)),
        ("array", Some(r#"[{"a": 1}, "k"]"#)),
        ("scalar_a", Some(r#"{"a": 5}"#)),
        ("string_k", Some(r#""k""#)),
        ("sql_null", None),
    ])
    .await;
    let query = TestProduct::query;

    // `sql_null` is in neither a test nor its negation.
    assert_eq!(
        product_names(query().where_json_key_exists("metadata", "k")).await,
        ["object"]
    );
    assert_eq!(
        product_names(query().where_json_key_not_exists("metadata", "k")).await,
        ["array", "scalar_a", "string_k"]
    );
    // `c` holds JSON `null`.
    assert_eq!(
        product_names(query().where_json_path_exists("metadata", "a.b[1].c")).await,
        ["object"]
    );
    assert_eq!(
        product_names(query().where_json_path_exists("metadata", "$.a")).await,
        ["object", "scalar_a"]
    );
    assert_eq!(
        product_names(query().where_json_path_not_exists("metadata", "a")).await,
        ["array", "string_k"]
    );
    assert!(
        product_names(query().where_json_path_exists("metadata", "$.a[0]"))
            .await
            .is_empty()
    );
    assert_eq!(
        product_names(query().where_json_path_exists("metadata", "[1]")).await,
        ["array"]
    );

    // Steps no other backend can express: an error rather than no rows. Such a
    // path is PostgreSQL's `@?`, which CockroachDB lacks.
    let wildcard = query()
        .where_json_path_exists("metadata", "$.a[*]")
        .get()
        .await;
    let cockroach = on(DatabaseServer::CockroachDb);
    assert_eq!(
        wildcard.is_err(),
        backend::DATABASE_TYPE != DatabaseType::Postgres || cockroach,
        "{wildcard:?}"
    );
}

/// A limited update started from an ordered query writes the first rows in
/// that order, as reading them would: claiming the top-priority job claims it.
#[tokio::test]
async fn a_limited_update_follows_the_query_order() {
    if !setup().await {
        return;
    }
    for (name, price) in [("low", 1), ("top", 9), ("mid", 5)] {
        TestProduct {
            id: 0,
            name: name.to_string(),
            category: "queued".to_string(),
            price,
            metadata: None,
        }
        .save()
        .await
        .expect("failed to save a job");
    }
    let claimed = TestProduct::query()
        .where_eq("category", "queued")
        .order_desc("price")
        .update_all()
        .set("category", "claimed")
        .limit(1)
        .execute()
        .await
        .expect("the claim failed");
    assert_eq!(claimed, 1);
    assert_eq!(
        product_names(TestProduct::query().where_eq("category", "claimed")).await,
        ["top"]
    );
    TestProduct::query()
        .where_eq("category", "queued")
        .order_asc("price")
        .update_all()
        .set("category", "claimed")
        .limit(1)
        .execute()
        .await
        .expect("the second claim failed");
    assert_eq!(
        product_names(TestProduct::query().where_eq("category", "claimed")).await,
        ["low", "top"]
    );
}

/// The metadata document of the product called `name`.
async fn product_document(name: &str) -> Option<serde_json::Value> {
    TestProduct::query()
        .where_eq("name", name)
        .first()
        .await
        .expect("the read failed")
        .expect("no such product")
        .metadata
}

/// `json_set` writes the same document on every backend: a path whose parent
/// is missing or of the wrong type changes nothing, an index past the end
/// appends, and an existing member or element is replaced. `array_append`
/// wraps a JSON document that is no array (PostgreSQL appends to native
/// arrays only).
#[tokio::test]
async fn json_mutations_write_the_same_document_everywhere() {
    if !setup().await {
        return;
    }
    seed_documents(&[
        ("doc", Some(r#"{"a": {"list": [1, 2]}, "k": 1}"#)),
        ("object", Some(r#"{"x": 1}"#)),
        ("scalar", Some("5")),
    ])
    .await;
    let set = |path: &'static str, value: serde_json::Value| async move {
        TestProduct::query()
            .where_eq("name", "doc")
            .update_all()
            .json_set("metadata", path, value)
            .execute()
            .await
            .expect("json_set failed");
    };
    set("$.missing.child", serde_json::json!(1)).await;
    // An index step under a missing member, which SQLite created.
    set("$.tags[0]", serde_json::json!("x")).await;
    // Index steps under a scalar (MySQL wrapped it in an array, or replaced
    // it) and under an object (PostgreSQL read the index as a key), and a
    // member step under an array (PostgreSQL failed the statement).
    set("$.k[1]", serde_json::json!(5)).await;
    set("$.k[0]", serde_json::json!(5)).await;
    set("$.a[1]", serde_json::json!(5)).await;
    set("$.a[0].list", serde_json::json!(5)).await;
    set("$.a.list.x", serde_json::json!(5)).await;
    assert_eq!(
        product_document("doc").await,
        Some(serde_json::json!({"a": {"list": [1, 2]}, "k": 1}))
    );
    set("$.a.list[5]", serde_json::json!(3)).await;
    set("$.a.list[0]", serde_json::json!(0)).await;
    set("$.k", serde_json::json!({"replaced": true})).await;
    set("$.a.new", serde_json::json!("member")).await;
    assert_eq!(
        product_document("doc").await,
        Some(serde_json::json!({
            "a": {"list": [0, 2, 3], "new": "member"},
            "k": {"replaced": true}
        }))
    );

    if backend::DATABASE_TYPE != DatabaseType::Postgres {
        for name in ["object", "scalar"] {
            TestProduct::query()
                .where_eq("name", name)
                .update_all()
                .array_append("metadata", serde_json::json!("tail"))
                .execute()
                .await
                .expect("array_append failed");
        }
        assert_eq!(
            product_document("object").await,
            Some(serde_json::json!([{"x": 1}, "tail"]))
        );
        assert_eq!(
            product_document("scalar").await,
            Some(serde_json::json!([5, "tail"]))
        );
    }
}

#[tideorm::model(table = "spaced items")]
pub struct SpacedItem {
    #[tideorm(primary_key)]
    pub id: i64,
    pub grp: String,
    pub qty: i64,
}

#[tideorm::model(table = "dotted_items")]
pub struct DottedItem {
    #[tideorm(primary_key)]
    pub id: i64,
    #[tideorm(column = "a.b")]
    pub dotted: i64,
}

/// A table name holding a space and a column name holding a `.` are the
/// model's own names, written whole on every backend: in a HAVING over a
/// group, a cursor page, and a filter, an order and a pluck.
#[tokio::test]
async fn names_with_a_space_or_a_dot_are_written_whole() {
    if !backend::connect().await {
        return;
    }

    fresh_table("spaced items", |t| {
        t.big_integer("id").primary_key();
        t.string("grp").not_null();
        t.big_integer("qty").not_null();
    })
    .await;
    let items = [(1, "a", 10), (2, "a", 15), (3, "b", 30), (4, "b", 5)];
    SpacedItem::insert_all(
        items
            .map(|(id, grp, qty)| SpacedItem {
                id,
                grp: grp.to_string(),
                qty,
            })
            .to_vec(),
    )
    .await
    .expect("failed to insert the items");
    let groups = SpacedItem::query()
        .select(vec!["grp"])
        .group_by("grp")
        .having(Aggregate::max("qty").gt(20))
        .get_json()
        .await
        .expect("the grouped read failed");
    assert_eq!(groups, [serde_json::json!({"grp": "b"})]);
    let first = SpacedItem::query()
        .cursor_paginate(3, None)
        .await
        .expect("the first page failed");
    let rest = SpacedItem::query()
        .cursor_paginate(3, first.next_cursor.as_deref())
        .await
        .expect("the second page failed");
    let ids = |items: &[SpacedItem]| items.iter().map(|item| item.id).collect::<Vec<_>>();
    assert_eq!(
        (ids(&first.items), ids(&rest.items)),
        (vec![1, 2, 3], vec![4])
    );

    fresh_table("dotted_items", |t| {
        t.big_integer("id").primary_key();
        t.big_integer("a.b").not_null();
    })
    .await;
    let rows = [(1, 10), (2, 30), (3, 20)];
    DottedItem::insert_all(rows.map(|(id, dotted)| DottedItem { id, dotted }).to_vec())
        .await
        .expect("failed to insert the dotted rows");
    let plucked = DottedItem::query()
        .where_gt("a.b", 15)
        .order_desc("a.b")
        .pluck(DottedItem::DOTTED)
        .await
        .expect("the pluck failed");
    assert_eq!(plucked, [30, 20]);
}

/// A failed migration takes back the DDL it ran where DDL is transactional:
/// PostgreSQL, SQLite and CockroachDB, whose connections keep DDL inside the
/// transaction and let it alter a table it created there. The MySQL family
/// and YugabyteDB commit each DDL statement as it runs.
#[tokio::test]
async fn a_failed_migration_takes_its_ddl_back() {
    use tideorm::migration::{ColumnType, Migrator};

    struct Fails;

    #[async_trait]
    impl Migration for Fails {
        fn version(&self) -> &str {
            "20261115_002"
        }

        fn name(&self) -> &str {
            "fails_after_its_ddl"
        }

        async fn up(&self, schema: &mut Schema) -> tideorm::Result<()> {
            schema
                .create_table("ddl_taken_back", |t| {
                    t.id();
                })
                .await?;
            schema
                .alter_table("ddl_taken_back", |t| {
                    t.add_column("extra", ColumnType::Integer);
                })
                .await?;
            Err(Error::query("the migration fails after its DDL"))
        }

        async fn down(&self, _schema: &mut Schema) -> tideorm::Result<()> {
            Ok(())
        }
    }

    if !setup().await
        || matches!(
            backend::DATABASE_TYPE,
            DatabaseType::MySQL | DatabaseType::MariaDB
        )
        || skip_on(&[DatabaseServer::YugabyteDb], "transactional DDL")
    {
        return;
    }
    let ledger = "ddl_taken_back_migrations";
    fresh_tables(&["ddl_taken_back", ledger], &[]).await;
    let failure = Migrator::new()
        .migrations_table(ledger)
        .add(Fails)
        .run()
        .await
        .expect_err("the migration fails");
    assert!(failure.result.applied.is_empty(), "{failure:?}");
    let schema = Schema::new(backend::DATABASE_TYPE);
    assert!(
        !schema.has_table("ddl_taken_back").await.unwrap(),
        "the failed migration's table survived it"
    );
    fresh_tables(&[ledger], &[]).await;
}

/// `update()` writes only the columns that changed since the row was read:
/// a column another writer changed in the meantime keeps that writer's
/// value. A model with no change sends no UPDATE, so `updated_at` stays, and
/// it comes back as the row is stored.
#[tokio::test]
async fn update_writes_only_the_changed_columns() {
    if !setup().await {
        return;
    }
    let created = TimestampUser::create(TimestampUser {
        id: 0,
        email: "partial@example.com".into(),
        name: "first".into(),
        login_count: 0,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    })
    .await
    .expect("create failed");
    let set_by_another_writer = |sql: &str, value: DbValue| {
        let sql = format!("UPDATE timestamp_users SET {sql} = {}", param(1));
        async move {
            Database::execute_with_params(&sql, vec![value])
                .await
                .expect("raw update failed");
        }
    };

    let mut user = TimestampUser::find(created.id)
        .await
        .expect("find failed")
        .expect("the row exists");
    set_by_another_writer("login_count", 5.into()).await;
    user.name = "second".into();
    let user = user.update().await.expect("update failed");
    assert_eq!((user.name.as_str(), user.login_count), ("second", 5));

    let long_ago = DateTime::from_timestamp(1_000_000_000, 0).unwrap();
    set_by_another_writer("updated_at", long_ago.into()).await;
    let unchanged = user
        .update()
        .await
        .expect("an update with no change failed");
    assert_eq!(unchanged.updated_at, long_ago, "no UPDATE ran");
    assert_eq!(unchanged.name, "second");
}

#[tideorm::model(table = "ordered_authors")]
pub struct OrderedAuthor {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub name: String,
    pub status: String,
}

#[tideorm::model(table = "ordered_books")]
pub struct OrderedBook {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub author_id: i64,
    pub published: bool,
}

/// `in_order_of()` orders by a list through a `CASE` of bound values, and
/// `order_by_related_count()`/`with_count()` count related rows in a
/// correlated subquery, read back as integers; `sole()`, `stream()` and
/// `simple_paginate()` read through the same statements.
#[tokio::test]
async fn listed_orders_and_related_counts_render_on_every_backend() {
    if !setup().await {
        return;
    }
    fresh_table("ordered_authors", |t| {
        t.id();
        t.string("name").not_null();
        t.string("status").not_null();
    })
    .await;
    fresh_table("ordered_books", |t| {
        t.id();
        t.big_integer("author_id").not_null();
        t.boolean("published").not_null();
    })
    .await;
    let mut ids = Vec::new();
    for (name, status) in [
        ("Ada", "done"),
        ("Grace", "urgent"),
        ("Edsger", "open"),
        ("Barbara", "urgent"),
    ] {
        let author = OrderedAuthor {
            id: 0,
            name: name.into(),
            status: status.into(),
        }
        .save()
        .await
        .expect("failed to save an author");
        ids.push(author.id);
    }
    for (author, published) in [(0, true), (0, true), (0, false), (1, false)] {
        OrderedBook {
            id: 0,
            author_id: ids[author],
            published,
        }
        .save()
        .await
        .expect("failed to save a book");
    }
    let names = |authors: &[OrderedAuthor]| -> Vec<String> {
        authors.iter().map(|author| author.name.clone()).collect()
    };

    let listed = OrderedAuthor::query()
        .in_order_of(OrderedAuthor::STATUS, ["urgent", "open", "done"])
        .order_asc(OrderedAuthor::ID)
        .get()
        .await
        .expect("in_order_of failed");
    assert_eq!(names(&listed), ["Grace", "Barbara", "Edsger", "Ada"]);
    let page = OrderedAuthor::query()
        .in_order_of(OrderedAuthor::ID, [ids[3], ids[1], ids[0]])
        .paginate(1, 2)
        .await
        .expect("a page of in_order_of failed");
    assert_eq!(
        (names(&page.items), page.total),
        (vec!["Barbara".to_string(), "Grace".to_string()], 3)
    );

    let by_books = OrderedAuthor::query()
        .order_by_related_count::<OrderedBook>(
            OrderedBook::AUTHOR_ID,
            OrderedAuthor::ID,
            Order::Desc,
            |books| books,
        )
        .order_asc(OrderedAuthor::ID)
        .get()
        .await
        .expect("order_by_related_count failed");
    assert_eq!(names(&by_books), ["Ada", "Grace", "Edsger", "Barbara"]);

    let counted = OrderedAuthor::query()
        .order_asc(OrderedAuthor::ID)
        .limit(3)
        .with_count::<OrderedBook>(
            "books",
            OrderedBook::AUTHOR_ID,
            OrderedAuthor::ID,
            |books| books,
        )
        .with_count::<OrderedBook>(
            "published",
            OrderedBook::AUTHOR_ID,
            OrderedAuthor::ID,
            |books| books.where_eq(OrderedBook::PUBLISHED, true),
        )
        .get()
        .await
        .expect("with_count failed");
    let counts: Vec<(String, u64, u64)> = counted
        .iter()
        .map(|(author, counts)| (author.name.clone(), counts["books"], counts["published"]))
        .collect();
    assert_eq!(
        counts,
        [
            ("Ada".to_string(), 3, 2),
            ("Grace".to_string(), 1, 0),
            ("Edsger".to_string(), 0, 0),
        ]
    );

    let grace = OrderedAuthor::query()
        .where_eq(OrderedAuthor::NAME, "Grace")
        .sole()
        .await
        .expect("sole failed");
    assert_eq!(grace.id, ids[1]);
    assert!(
        OrderedAuthor::query()
            .where_eq(OrderedAuthor::STATUS, "urgent")
            .sole()
            .await
            .is_err()
    );

    let mut streamed = Vec::new();
    let mut rows = OrderedAuthor::query().stream(3).expect("stream failed");
    while let Some(author) = rows.next().await.expect("a streamed batch failed") {
        streamed.push(author.name);
    }
    assert_eq!(streamed, ["Ada", "Grace", "Edsger", "Barbara"]);

    let second = OrderedAuthor::query()
        .order_asc(OrderedAuthor::ID)
        .simple_paginate(2, 2)
        .await
        .expect("simple_paginate failed");
    assert_eq!(
        (names(&second.items), second.has_more),
        (vec!["Edsger".to_string(), "Barbara".to_string()], false)
    );
}

#[tideorm::model(table = "dated_events")]
pub struct DatedEvent {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub on_day: NaiveDate,
    pub at_local: NaiveDateTime,
    pub at_utc: DateTime<Utc>,
}

/// The date filters bind their bounds as the column's own type: a date, a
/// timestamp without a zone, one with a zone.
#[tokio::test]
async fn date_filters_compare_each_column_as_its_type() {
    if !setup().await {
        return;
    }
    fresh_table("dated_events", |t| {
        t.id();
        t.date("on_day").not_null();
        t.datetime("at_local").not_null();
        t.timestamptz("at_utc").not_null();
    })
    .await;
    let at = |year, month, day, hour| {
        NaiveDate::from_ymd_opt(year, month, day)
            .unwrap()
            .and_hms_opt(hour, 0, 0)
            .unwrap()
    };
    // Whole seconds: MySQL's DATETIME keeps no fraction and rounds one.
    let now = chrono::Timelike::with_nanosecond(&Utc::now().naive_utc(), 0).unwrap();
    let event = |at: NaiveDateTime| DatedEvent {
        id: 0,
        on_day: at.date(),
        at_local: at,
        at_utc: at.and_utc(),
    };
    // Compared by the ids the rows got: CockroachDB's are not 1, 2, 3, ..
    let inserted = DatedEvent::insert_all(vec![
        event(at(2024, 3, 9, 0)),
        event(at(2024, 3, 9, 23)),
        event(at(2024, 3, 10, 0)),
        event(at(2023, 12, 31, 23)),
        event(now + chrono::Duration::days(3)),
        event(now - chrono::Duration::seconds(5)),
    ])
    .await
    .expect("failed to insert the events");
    let ids = async |query: QueryBuilder<DatedEvent>| -> Vec<i64> {
        query
            .order_asc(DatedEvent::ID)
            .pluck(DatedEvent::ID)
            .await
            .expect("a date filter failed")
    };
    // The ids of the events numbered `events` (1 for the first inserted), in
    // the order the queries read them.
    let events = |events: &[usize]| -> Vec<i64> {
        let mut ids: Vec<i64> = events.iter().map(|n| inserted[n - 1].id).collect();
        ids.sort_unstable();
        ids
    };
    let day = NaiveDate::from_ymd_opt(2024, 3, 9).unwrap();
    assert_eq!(
        ids(DatedEvent::query().where_date(DatedEvent::ON_DAY, day)).await,
        events(&[1, 2])
    );
    assert_eq!(
        ids(DatedEvent::query().where_date(DatedEvent::AT_LOCAL, day)).await,
        events(&[1, 2])
    );
    assert_eq!(
        ids(DatedEvent::query().where_date(DatedEvent::AT_UTC, day)).await,
        events(&[1, 2])
    );
    assert_eq!(
        ids(DatedEvent::query().where_year(DatedEvent::AT_UTC, 2023)).await,
        events(&[4])
    );
    assert_eq!(
        ids(DatedEvent::query().where_year(DatedEvent::ON_DAY, 2024)).await,
        events(&[1, 2, 3])
    );
    assert_eq!(
        ids(DatedEvent::query().where_future(DatedEvent::AT_UTC)).await,
        events(&[5])
    );
    assert_eq!(
        ids(DatedEvent::query().where_future(DatedEvent::AT_LOCAL)).await,
        events(&[5])
    );
    assert_eq!(
        ids(DatedEvent::query().where_past(DatedEvent::AT_UTC)).await,
        events(&[1, 2, 3, 4, 6])
    );
    // The last event is five seconds old, so today unless the day just began.
    if now.time() > chrono::NaiveTime::from_hms_opt(0, 0, 5).unwrap() {
        assert_eq!(
            ids(DatedEvent::query().where_past(DatedEvent::ON_DAY)).await,
            events(&[1, 2, 3, 4])
        );
        assert_eq!(
            ids(DatedEvent::query().where_today(DatedEvent::AT_UTC)).await,
            events(&[6])
        );
        assert_eq!(
            ids(DatedEvent::query().where_today(DatedEvent::ON_DAY)).await,
            events(&[6])
        );
    } else {
        eprintln!("skipped the day's date filters: the day began five seconds ago");
    }
}

/// `first_or_create()` creates on a savepoint of its own, so a unique
/// violation leaves an enclosing transaction usable (PostgreSQL would abort
/// it otherwise), and `update_or_create()` writes what its closure changed.
/// `find_many()` and `increment()` run on the same rows.
#[tokio::test]
async fn first_or_create_survives_a_unique_violation_in_a_transaction() {
    if !setup().await {
        return;
    }
    let blank = || TimestampUser {
        id: 0,
        email: String::new(),
        name: "first".into(),
        login_count: 0,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };
    let created = TimestampUser::query()
        .where_eq(TimestampUser::EMAIL, "ada@example.com")
        .first_or_create(blank())
        .await
        .expect("first_or_create failed");
    assert!(created.was_created());
    let ada = created.into_model();
    let found = TimestampUser::query()
        .where_eq(TimestampUser::EMAIL, "ada@example.com")
        .first_or_create(blank())
        .await
        .expect("a second first_or_create failed");
    assert_eq!((found.was_created(), found.model().id), (false, ada.id));

    require_db()
        .unwrap()
        .transaction(async |_| {
            // Its filters match no row, and the copy breaks the unique email.
            let refused = TimestampUser::query()
                .where_eq(TimestampUser::EMAIL, "ada@example.com")
                .where_eq(TimestampUser::NAME, "someone else")
                .first_or_create(blank())
                .await;
            assert!(
                refused.as_ref().is_err_and(Error::is_unique_violation),
                "{refused:?}"
            );
            let renamed = TimestampUser::query()
                .where_eq(TimestampUser::EMAIL, "ada@example.com")
                .update_or_create(blank(), |user| user.name = "Ada".into())
                .await?;
            assert!(!renamed.was_created());
            assert_eq!(renamed.model().name, "Ada");
            Ok(())
        })
        .await
        .expect("the transaction did not survive the refused insert");

    let grace = TimestampUser::query()
        .where_eq(TimestampUser::EMAIL, "grace@example.com")
        .update_or_create(blank(), |user| user.name = "Grace".into())
        .await
        .expect("update_or_create failed")
        .into_model();
    let both = TimestampUser::find_many(vec![grace.id, 999_999, ada.id])
        .await
        .expect("find_many failed");
    assert_eq!(
        both.iter()
            .map(|user| user.name.as_str())
            .collect::<Vec<_>>(),
        ["Grace", "Ada"]
    );
    let counted = grace
        .increment(TimestampUser::LOGIN_COUNT, 2)
        .await
        .expect("increment failed")
        .decrement(TimestampUser::LOGIN_COUNT, 1)
        .await
        .expect("decrement failed");
    assert_eq!(counted.login_count, 1);
}
