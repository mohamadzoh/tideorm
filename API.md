# TideORM API cheat sheet

Use `use tideorm::prelude::*;`. The generated model implements `Model` and exposes
`User::query()`. [Full API documentation](https://docs.rs/tideorm) and
[standalone examples](https://github.com/mohamadzoh/tideorm/blob/master/examples/README.md) cover the complete surface.

## Models and startup

```rust
use tideorm::prelude::*;

#[tideorm::model(table = "users")]
struct User {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    name: String,
    active: bool,
}
```

The macro generates `User::ID: Column<i64>`, `User::NAME: Column<String>`,
`User::ACTIVE: Column<bool>`, and the existing `User::columns.id` etc.
A relation field `posts` generates `User::POSTS: &'static str` for `.with(User::POSTS)`.
Renamed database columns keep the Rust field's constant name; the constant carries
the database name. Relation constants check spelling, but are still strings:
using another model's relation constant is checked at runtime. The typed
`User::relations.posts` (`Relation<User, Post>`) is checked as it compiles:
`.with(User::relations.posts.then(Post::relations.comments))` loads `"posts.comments"`,
and `Post::query().with(User::relations.posts)` does not compile.

```rust,ignore
TideConfig::init()
    .database("sqlite::memory:") // enable sqlite and runtime-tokio
    .max_connections(1)
    .auto_models()               // all models linked through normal Rust modules
    .sync(true)                  // development schema creation
    .connect().await?;
```

`auto_models()` discovers inventory metadata; no file glob is needed. It includes
models from linked dependencies. Use `.models::<User>()` or `.models::<(User, Post)>()`
to sync a subset. A `#[tideorm::model(table = "order_totals", read_only)]` maps a view:
sync leaves it alone and every write is refused. `db.check_schema().await?` (or
`check_schema_for::<(User, Post)>()`) lists the tables and columns the models read and
the database lacks.
Registration is process-wide and idempotent per schema/table. Registration alone
does not run SQL. For deployed schemas, use migrations instead of sync.

## Queries

All filters and modifiers consume and return the builder unless indicated.
`C: ColumnValue<V>` means a typed `Column<T>` takes a `T` or a `&T`, so
`where_in(User::ID, &ids)` works; a string column accepts any `impl Into<DbValue>`,
bound as its own type, or a `serde_json::Value`, read as the column's type.
`String` and `Option<String>` columns accept `&str`. Nullable columns accept
`Option<T>` (including `None::<T>`) or `T`. Integer, float and decimal columns
accept narrower numbers that convert losslessly (an `i32` for an `i64` column).

```text
where_eq<C: ColumnValue<V>, V>(column: C, value: V) -> Self
where_not / where_gt / where_gte / where_lt / where_lte: same arguments
where_in<C: ColumnValue<V>, V>(column: C, values: impl IntoIterator<Item=V>) -> Self
where_not_in: same arguments
where_between<C: ColumnValue<L> + ColumnValue<H>, L, H>(column: C, min: L, max: H) -> Self
where_not_between: same arguments
where_null / where_not_null(column: impl IntoColumnName) -> Self
where_like / where_not_like(column: impl IntoColumnName, pattern: &str) -> Self
where_contains / where_starts_with / where_ends_with(column: impl IntoColumnName, value: &str) -> Self
where_icontains(column: impl IntoColumnName, value: &str) -> Self   // where_contains, ignoring case
where_col(condition: ColumnCondition) -> Self
where_has::<R>(foreign_key, local_key, constrain: impl FnOnce(QueryBuilder<R>) -> QueryBuilder<R>) -> Self
                                                // constrain may name this query's columns; also where_doesnt_have
                                                // and the or_where_ forms of both
where_date(column: impl IntoColumnName, date: NaiveDate) / where_year(column, year: i32) -> Self
where_today / where_past / where_future(column: impl IntoColumnName) -> Self
where_raw(sql: &str) -> Self
where_raw_with(sql: &str, params: Vec<DbValue>) -> Self
when(condition: bool, f: impl FnOnce(Self) -> Self) -> Self
when_some<T>(option: Option<T>, f: impl FnOnce(Self, T) -> Self) -> Self
select(columns: impl IntoColumnNames) -> Self   // names, typed columns, or a tuple of typed columns
select_raw(sql: &str) -> Self
order_by(column: impl IntoExpression, order: Order) -> Self   // a column or a computed value
order_asc / order_desc(column: impl IntoExpression) -> Self
sort(spec: &str) -> Self                        // "-created_at,name"
order_nulls_last(column: impl IntoExpression, order: Order) -> Self   // on every backend
in_random_order() -> Self
order_by_raw_with(sql: &str, params: impl IntoIterator<Item=DbValue>, order: Order) -> Self   // trusted SQL, `?` binds
lock_for_update() / lock_for_no_key_update() / lock_for_share() -> Self   // the second on PostgreSQL only
in_order_of<C: ColumnValue<V>, V>(column: C, values: impl IntoIterator<Item=V>) -> Self
group_by(value: impl IntoExpression) -> Self   // a column, or a computed value with aggregates_per_group()
order_by_aggregate(aggregate: Aggregate, order: Order) -> Self   // needs group_by()
order_by_related_count::<R>(foreign_key, local_key, order: Order, constrain: impl FnOnce(QueryBuilder<R>) -> QueryBuilder<R>) -> Self
with_count::<R>(name: &str, foreign_key, local_key, constrain) -> CountingQuery<M>   // .get() -> Vec<(M, RelatedCounts)>
limit(n: u64) / offset(n: u64) -> Self
page(page: u64, per_page: u64) -> Self          // one-based
with(relation: impl EagerRelation<M>) -> EagerQueryBuilder<M>   // "posts.comments" or User::relations.posts
with_many(relations: impl IntoIterator<Item = impl AsRef<str>>) -> EagerQueryBuilder<M>
with_trashed() / only_trashed() -> Self
consolidate(&self) -> QueryFragment<M>
apply(fragment: &QueryFragment<M>) -> Self
validate(&self) -> Result<()>
build_sql_preview(&self) -> String             // diagnostics, not execution
build_sql_preview_for(&self, db: DatabaseType) -> String   // in that backend's dialect
debug(&self) / debug_for(&self, db: DatabaseType) -> QueryDebugInfo   // parameterized SQL, params, clauses
```

Scalar comparisons, ranges and IN lists enforce the typed column's value type,
including their OR/AND variants. SQL pattern, JSON, array and column-comparison
operators have their own argument types; they do not enforce every SQL operator's
applicability to a column type. String names remain useful for dynamic queries
and are validated against model metadata before execution.

```rust,ignore
let users = User::query()
    .where_eq(User::ACTIVE, true)               // "yes" is a compile error
    .where_contains(User::NAME, "Ada")         // literal text, escapes % and _
    .order_asc(User::ID)
    .get().await?;
```

An `Expression` is a value the database computes: `+ - *` on typed columns, numbers and other
expressions, `.coalesce(..)`, and a `CASE`. A string names a column; write text with
`Expression::value("..")`.

```rust,ignore
Order::query()
    .where_col((Order::PRICE * Order::QUANTITY - Order::PAID).gt(0))
    .order_by(Expression::when(|o| o.where_eq(Order::STATUS, "open"), 0).otherwise(1), Order::Asc)
    .get().await?;
Counter::update_all()
    .set_from(Counter::TOTAL, Counter::TOTAL + Counter::TODAY)   // reads the row as it was
    .set(Counter::TODAY, 0)
    .where_eq(Counter::ID, 1).execute().await?;

// One row per day, a day starting at midnight in the zone; bucket(unit) is UTC.
let days: Vec<(chrono::NaiveDate, i64, i64)> = Order::query()
    .group_by(Order::CREATED_AT.bucket_in(DateUnit::Day, "+03:00"))
    .having(Aggregate::sum(Order::PAID).gt(0))
    .aggregates_per_group(&[
        Aggregate::sum(Order::PRICE * Order::QUANTITY),
        Aggregate::count().filter(|o| o.where_eq(Order::STATUS, "refunded")),
    ]).await?;
```

`or_where_*` calls share one OR group ANDed with the other filters. For an OR of
AND branches, use `.begin_or().or_where_eq(...).and_where_eq(...).or_where_eq(...).end_or()`.
The same value checks apply in OR branches and batch-update filters.

## Async terminals and writes

```text
get(self) -> Result<Vec<M>>
first(self) -> Result<Option<M>>
first_or_fail(self) -> Result<M>
sole(self) -> Result<M>                         // exactly one row, or an error
first_or_create(self, model: M) -> Result<FoundOrCreated<M>>
update_or_create(self, model: M, f: impl Fn(&mut M)) -> Result<FoundOrCreated<M>>
find(self, id: M::PrimaryKey) -> Result<Option<M>>
find_or_fail(self, id: M::PrimaryKey) -> Result<M>
count(self) -> Result<u64>
exists(self) -> Result<bool>
get_json(self) -> Result<Vec<serde_json::Value>>
get_as<T: DeserializeOwned>(self) -> Result<Vec<T>>
pluck<T: DeserializeOwned>(self, column: impl ColumnRead<T>) -> Result<Vec<T>>
value<T: DeserializeOwned>(self, column: impl ColumnRead<T>) -> Result<Option<T>>
paginate(self, page: u64, per_page: u64) -> Result<Paginated<M>>
simple_paginate(self, page: u64, per_page: u64) -> Result<SimplePage<M>>   // no count
cursor_paginate(self, per_page: u64, cursor: Option<&str>) -> Result<CursorPage<M>>
stream(self, chunk_size: u64) -> Result<RowStream<M>>   // .next().await? or a futures Stream
sum<T: DeserializeOwned>(self, column: impl IntoColumnName) -> Result<T>
avg<T: DeserializeOwned>(self, column: impl IntoColumnName) -> Result<Option<T>>
min / max<T: DeserializeOwned>(self, column: impl IntoColumnName) -> Result<Option<T>>
delete(self) / delete_all(self) / soft_delete(self) / restore(self) / force_delete(self) -> Result<u64>

M::find_many(ids: Vec<M::PrimaryKey>) -> Result<Vec<M>>          // in the order of ids
M::on_conflict(columns).insert_if_absent(model) -> Result<Option<M>>   // None: a row was already there
model.replicate() -> M                                          // key reset to 0, relations unloaded
model.increment / decrement(column, by: impl Into<DbValue>) -> Result<M>   // column = column + by
load_relations / load_missing(models: &mut [M], relations) -> Result<()>   // eager loads onto models in hand
after_commit(f: impl FnOnce() + Send + 'static)                 // runs once the calling code's transaction commits
without_callbacks(future) -> impl Future                        // the writes it awaits run no callbacks
```

Check the individual terminal's documentation for projection, soft-delete and
unfiltered mutation rules. `C: ColumnRead<T>` means a typed `Column<T>` reads as
its field's type, so `pluck(User::ID)` is a `Vec<i64>` with no annotation; a
string column reads as the `T` you name. Eager terminals return the models
themselves, each requested relation loaded into its field (read it with
`get_cached()`): `get() -> Result<Vec<M>>`, `first()` and `find(id)` return
`Result<Option<M>>`, and `paginate`, `count` and the `_or_fail` forms work as on
`QueryBuilder`. Use `.query(|q| q.where_eq(...))` to modify the root query after
`.with(...)`.

```rust,ignore
let user = User { id: 0, name: "Ada".into(), active: true }.save().await?;
let mut user = User::find(user.id).await?.unwrap();
user.name = "Ada Lovelace".into();
let user = user.update().await?;
user.delete().await?;

User::query().where_eq(User::ACTIVE, false)
    .update_all().set(User::ACTIVE, true).execute().await?; // set() is typed as filters are
// set_null(User::NICKNAME) writes NULL into an `Option` field's column

require_db()?.transaction(async |_tx| {
    // Model operations use this transaction's scoped connection.
    User { id: 0, name: "Grace".into(), active: true }.save().await?;
    Ok(()) // Err rolls back
}).await?;
// An error type of your own that implements From<tideorm::Error>:
// db.try_transaction::<BuyError, _, _>(async |_tx| ..), db.try_atomically(async { .. })
```

## Cargo features and toolchain

Default features: `postgres`, `runtime-tokio`. To use only SQLite:

```toml
[dependencies]
tideorm = { version = "0.21.0", default-features = false, features = ["sqlite", "runtime-tokio"] }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

| API | Required feature |
| --- | --- |
| Models, typed columns, relations, scopes, migrations, transactions, inventory discovery | No module flag; database operations need a backend and runtime |
| PostgreSQL / MySQL and MariaDB / SQLite | `postgres` / `mysql` / `sqlite` |
| Tokio driver runtime | `runtime-tokio` |
| `EntityManager`, managed instances and `flush()` | `entity-manager` |
| `HasAttachments`, attachment helpers | `attachments` |
| `Translated` fields, `HasTranslations`, translation helpers | `translations` |
| `FullTextSearch`, highlighting helpers | `fulltext` |
| `#[tideorm(encrypted = "...")]` automatic field encryption | `encrypted-fields` |

A method missing at compile time may need its feature and the corresponding
trait from the prelude. docs.rs includes all module flags, so its API is broader
than the default build.

MSRV: **Rust 1.94**, declared in the `rust-version` of every TideORM crate
(macros, engine, SQL builder and drivers included). The
project's MSRV CI checks that version. Select it explicitly with
`cargo +1.94.0 check`.
