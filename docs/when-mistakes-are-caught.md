# When Mistakes Are Caught

Many mistakes in a TideORM query fail to compile. The rest are refused when the query runs, before anything is sent to the database, with an error that says what to change. This page lists both, and shows how to find the second kind in a unit test instead of in production.

## At Compile Time

- A misspelt typed column (`User::EMIAL`) or relation (`User::relations.psots`).
- A value of the wrong type for a typed column, in a filter, `set()` or `coalesce()`, and `set_null()` on a field that is not an `Option`.
- Reading a typed column as another type with `pluck()` or `value()`.
- A field type no column can hold, and a relation whose key is missing, misspelt or on the wrong side.
- A model that breaks a [project rule](project-rules.md).

A column, alias or relation named by a **string** is checked only when the query runs, so prefer the typed names.

## Checking a Query Without a Database

Build the query in a function of its own, and check it in a unit test. No connection is needed:

```rust
use tideorm::prelude::*;

#[tideorm::model(table = "invoices")]
pub struct Invoice {
    #[tideorm(primary_key, auto_increment)]
    pub id: i64,
    pub number: String,
    pub paid: bool,
}

fn unpaid(sort: &str) -> QueryBuilder<Invoice> {
    Invoice::query().where_eq(Invoice::PAID, false).sort(sort)
}

#[test]
fn unpaid_invoices_can_run() {
    // `error` holds the reason TideORM would refuse the query, or that
    // PostgreSQL has no such clause.
    let info = unpaid("-number").debug_for(DatabaseType::Postgres);
    assert!(info.error.is_none(), "{info}");

    assert!(unpaid("nmber").validate().is_err());
}
```

| Check | Finds |
|---|---|
| `query.validate()?` | What is wrong with the query itself: the first table below |
| `query.debug_for(DatabaseType::MySQL).error` | The same, and a clause that database does not have |

Neither knows which method will run the query, so neither reports the second table's refusals, such as `first_or_create()` after a `where_gt`. For those, run the function once against an empty in-memory SQLite database, as [Testing](testing.md#a-database-for-each-test) shows: with the exceptions the table names, a refusal does not depend on the rows. Whether the tables and columns exist in the real database is what [`check_schema()`](schema.md#checking-the-schema-at-startup) checks at startup.

## Refused in Any Query

| What | Do instead |
|---|---|
| A string naming a column the model does not have, or a bare column name in a join's `ON` | Use the typed column, or `table.column` |
| `order_by("name desc", ..)`: a direction inside the name | `sort("name desc")`, or pass the direction |
| `page(0, ..)` or a page size of 0 | Pages count from 1 |
| A NaN or infinite float in a filter, `having()` or `set()` | Check a parsed float with `is_finite()` |
| A raw fragment that is empty, holds a `;`, a comment or a statement keyword, or whose `?` count differs from its values (see [Raw SQL](raw-sql.md#raw-fragments-in-a-query)) | Bind values with the `_with` form |
| An encrypted column in a filter other than `where_null`/`where_not_null`, in an ordering, a group, an aggregate, `distinct()` or `union()` | See [Encrypted Fields](encrypted-fields.md#querying-encrypted-columns) |
| Arithmetic on a column that is not a number, or an `Expression` that mixes types | See [Computed Values](advanced-queries.md#computed-values) |
| `where_has` whose closure joins, pages or unions | Filter only, or read the keys first |
| `distinct()` ordered by something it does not select, by a computed value or in random order | Select the column, or order by one that is |
| `only_trashed()` on a model without soft delete | |
| `skip_locked()` on TiDB | |
| A query that breaks a project's query rule (`forbid_raw_sql` and the rest; see [Project Rules](project-rules.md)) | |

## Refused by the Method That Runs It

| Method | Refuses |
|---|---|
| `get()`, `first()` and the others that return models | A `select()` that leaves model columns out. Read those rows with `get_as()`, `get_json()` or `pluck()` |
| `get_as()`, `get_json()` | Two result columns of one name, such as a join's two `id`s: name one with `Post::ID.alias("post_id")`. Found once a row comes back |
| `find(id)` on a query | `limit()`, `offset()`, a union |
| `first_or_create()`, `update_or_create()` | Every filter but `where_eq` and `where_null` on the model's own columns, a filter on a timestamp TideORM stamps, a join, an OR group, `group_by()`, `having()`, a union, `offset()`, `skip_locked()`, `only_trashed()` |
| `chunk()`, `stream()`, `cursor_paginate()` | Any order but the primary key's; `cursor_paginate()` also `limit()` |
| `sum()`, `avg()` and the other single aggregates, `aggregates()` | `group_by()`, `having()` and window functions: use `aggregates_per_group()` |
| `get()`, `get_json()`, `count()` on a query grouped by an `Expression` | Use `aggregates_per_group()` |
| `with_count()`, `order_by_related_count()` | A union, `group_by()` |
| `pluck()` on a union | A column the union does not select |
| `with(..)` | A relation name the model does not have, and `MorphTo`, `SelfRef` and `SelfRefMany`, which only `load()` reads |

## Refused Writes

| Method | Refuses |
|---|---|
| `query().delete()`, `update_all()`, `soft_delete()`, `force_delete()` | No filter, or one that is always true, such as an empty `where_not_in`. `delete_all()` clears a table on purpose, and refuses filters |
| `query().update_all()` | A join, a union, a CTE, `group_by()`, `having()`, `limit()`, `offset()`: an `UPDATE` cannot keep them |
| `update_all()` | A value the column cannot hold, another model's typed column, a fraction added to an integer column, a zero divisor, and any setter but `set`, `set_null` and `coalesce` on an encrypted field |
| `set_from()` on MySQL and MariaDB | Two assignments that each read the column the other changes |
| `execute_returning()` | MySQL and MariaDB, which have no `UPDATE .. RETURNING` |
| `on_conflict(..)` | An encrypted conflict column, or none; `insert_if_absent()` also a list of columns to update |
| Every write | A `read_only` model; an update or delete of an `append_only` one; a `transaction_only` one outside a transaction (see [Struct Options](models.md#struct-options)) |
| Creates, updates and upserts | A model that fails its own [validation rules](validation.md), with `Error::Validation` |

## Refused on Some Databases

A clause a database lacks fails the query there; TideORM never leaves it out silently. `debug_for(..)` reports these:

| Clause | Missing on |
|---|---|
| `lock_for_no_key_update()` | MySQL, MariaDB |
| `GROUPS` window frames | MySQL, MariaDB |
| A named time zone in `bucket_in()` | SQLite |
| A JSON path with a wildcard or a filter | every database but PostgreSQL |

SQLite has no row locks, so a lock is not an error there: a transaction that writes already locks the whole database. [Databases](databases.md) covers every other difference.
