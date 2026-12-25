//! The DDL every schema path renders.
//!
//! Migrations, schema export and schema sync all build their statements here,
//! so a column declared the same way comes out as the same SQL whichever of the
//! three created the table.

use std::fmt::Write as _;

use crate::config::DatabaseType;
use crate::error::{Error, Result};
use crate::internal::sql_safety::{column_list, quote_ident, quote_qualified};
use crate::model::IndexDefinition;

use super::ColumnType;
use super::types::{can_auto_increment, column_type_sql};

/// One column of a `CREATE TABLE` or an `ALTER TABLE ... ADD COLUMN`.
#[derive(Debug, Clone)]
pub(crate) struct ColumnDefinition {
    pub(crate) name: String,
    pub(crate) column_type: ColumnType,
    pub(crate) nullable: bool,
    /// Already-rendered SQL for the `DEFAULT` clause.
    pub(crate) default: Option<String>,
    /// Whether the column belongs to the primary key.
    ///
    /// The key itself is always rendered as a table constraint; this only
    /// drops the `UNIQUE` the key already implies, and its `NOT NULL` except
    /// on SQLite, where a key other than an `INTEGER` rowid holds NULLs.
    pub(crate) primary_key: bool,
    pub(crate) auto_increment: bool,
    pub(crate) unique: bool,
    pub(crate) check: Option<String>,
    pub(crate) extra: Option<String>,
}

impl ColumnDefinition {
    pub(crate) fn new(name: impl Into<String>, column_type: ColumnType) -> Self {
        Self {
            name: name.into(),
            column_type,
            nullable: true,
            default: None,
            primary_key: false,
            auto_increment: false,
            unique: false,
            check: None,
            extra: None,
        }
    }

    pub(crate) fn to_sql(&self, db_type: DatabaseType) -> String {
        let mut sql = format!(
            "{} {}",
            quote_ident(db_type, &self.name),
            self.type_sql(db_type)
        );

        // SQLite needs no clause: an INTEGER primary key is already the rowid.
        if self.auto_increment
            && matches!(db_type, DatabaseType::MySQL | DatabaseType::MariaDB)
            && can_auto_increment(&self.column_type)
        {
            sql.push_str(" AUTO_INCREMENT");
        }

        // SQLite lets a text key hold NULL, twice over, so a key keeps its
        // NOT NULL there; an `INTEGER` key still numbers a NULL insert.
        if !self.nullable && (!self.primary_key || db_type == DatabaseType::SQLite) {
            sql.push_str(" NOT NULL");
        }

        if let Some(default) = &self.default {
            let _ = write!(sql, " DEFAULT {}", self.default_sql(db_type, default));
        }

        if self.unique && !self.primary_key {
            sql.push_str(" UNIQUE");
        }

        if let Some(check) = &self.check {
            let _ = write!(sql, " CHECK ({})", check);
        }

        if let Some(extra) = &self.extra {
            let _ = write!(sql, " {}", extra);
        }

        sql
    }

    /// `default` as `db_type` accepts it for this column. A current-time
    /// default in any common spelling (`now()`, `CURRENT_TIMESTAMP()`, ..) is
    /// written `CURRENT_TIMESTAMP` on SQLite, the only one it reads, and on
    /// MySQL as precise as the column, because MySQL rejects a current-time
    /// default whose precision differs from its column's. On MySQL a
    /// `TEXT`, `BLOB` or `JSON` default (an array column is `JSON` there) is
    /// written as an expression, the only form MySQL allows on those types.
    fn default_sql(&self, db_type: DatabaseType, default: &str) -> String {
        match db_type {
            DatabaseType::Postgres => return default.to_string(),
            DatabaseType::SQLite => {
                return if is_current_timestamp(default) {
                    "CURRENT_TIMESTAMP".to_string()
                } else {
                    default.to_string()
                };
            }
            DatabaseType::MySQL | DatabaseType::MariaDB => {}
        }
        let accepted_as_is = default.eq_ignore_ascii_case("NULL")
            || (default.starts_with('(') && default.ends_with(')'));
        let type_sql = column_type_sql(&self.column_type, db_type);
        if is_current_timestamp(default)
            && let Some(now) = current_time_for(&type_sql)
        {
            return now;
        }
        match type_sql.as_str() {
            "LONGTEXT" | "LONGBLOB" | "JSON" if !accepted_as_is => format!("({default})"),
            _ => default.to_string(),
        }
    }

    /// The column type, swapped on PostgreSQL for the serial pseudo-type of
    /// the same width when the column auto-increments.
    fn type_sql(&self, db_type: DatabaseType) -> String {
        let sql = column_type_sql(&self.column_type, db_type);

        if self.auto_increment
            && db_type == DatabaseType::Postgres
            && let Some(serial) = postgres_serial_type(&sql)
        {
            return serial.to_string();
        }

        sql
    }
}

/// The longest identifier every backend keeps whole: PostgreSQL cuts names at
/// 63 bytes, MySQL rejects them past 64 characters.
const MAX_IDENTIFIER_BYTES: usize = 63;

/// A generated index name that fits [`MAX_IDENTIFIER_BYTES`].
///
/// A longer one keeps its first 54 bytes and ends in `_` and eight hex digits
/// of its FNV-1a hash, so two long names that share a prefix stay distinct
/// (PostgreSQL would cut both to the same 63 bytes and skip the second index)
/// and MySQL accepts it. The model derive shortens `#[index]` names the same
/// way, so both spell an index alike.
pub(crate) fn bounded_index_name(name: String) -> String {
    if name.len() <= MAX_IDENTIFIER_BYTES {
        return name;
    }
    let hash = name.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    });
    let mut cut = MAX_IDENTIFIER_BYTES - 9;
    while !name.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}_{:08x}", &name[..cut], hash)
}

/// The name an index on `table`'s `columns` gets when none is given:
/// `idx_<table>_<columns>`, with `_unique` for a unique one, shortened past
/// [`MAX_IDENTIFIER_BYTES`]. Migrations and models name an index alike, so
/// sync finds the index a migration created.
pub(crate) fn index_name(table: &str, columns: &[impl AsRef<str>], unique: bool) -> String {
    generated_index_name(table, columns, if unique { "_unique" } else { "" })
}

/// The name a partial index gets when none is given: [`index_name`]'s with
/// `_partial` added, so it never takes the name of the full index on the same
/// columns, which schema sync would then take for a model's full index.
pub(crate) fn partial_index_name(table: &str, columns: &[&str], unique: bool) -> String {
    let suffix = if unique {
        "_unique_partial"
    } else {
        "_partial"
    };
    generated_index_name(table, columns, suffix)
}

fn generated_index_name(table: &str, columns: &[impl AsRef<str>], suffix: &str) -> String {
    let columns: Vec<&str> = columns.iter().map(AsRef::as_ref).collect();
    bounded_index_name(format!("idx_{}_{}{}", table, columns.join("_"), suffix))
}

/// The index methods of a builder with `table()` and
/// `push_index(name, columns, unique, predicate)`, under that builder's
/// names: four for full indexes, then four for partial ones.
macro_rules! index_methods {
    (
        $index:ident, $named:ident, $unique:ident, $unique_named:ident;
        $index_where:ident, $named_where:ident, $unique_where:ident, $unique_named_where:ident
    ) => {
        /// Index `columns` under a generated name, `idx_<table>_<columns>`,
        /// shortened with a hash past 63 bytes: the name a table's own index
        /// and a later added one get alike.
        pub fn $index(&mut self, columns: &[&str]) -> &mut Self {
            let name = $crate::migration::ddl::index_name(self.table(), columns, false);
            self.push_index(name, columns, false, None)
        }

        /// Index `columns` under `name`.
        pub fn $named(&mut self, name: &str, columns: &[&str]) -> &mut Self {
            self.push_index(name.to_string(), columns, false, None)
        }

        /// A unique index on `columns`, named `idx_<table>_<columns>_unique`
        /// (shortened with a hash past 63 bytes).
        pub fn $unique(&mut self, columns: &[&str]) -> &mut Self {
            let name = $crate::migration::ddl::index_name(self.table(), columns, true);
            self.push_index(name, columns, true, None)
        }

        /// A unique index on `columns`, named `name`.
        pub fn $unique_named(&mut self, name: &str, columns: &[&str]) -> &mut Self {
            self.push_index(name.to_string(), columns, true, None)
        }

        /// A partial index on `columns`, over the rows `predicate` holds for
        /// (`CREATE INDEX .. WHERE <predicate>`), named
        /// `idx_<table>_<columns>_partial` (shortened with a hash past 63
        /// bytes).
        ///
        /// `predicate` is SQL written into the statement as given, never
        /// escaped: pass only your own SQL, never a value from a request.
        /// PostgreSQL and SQLite have partial indexes; MySQL and MariaDB do
        /// not, so there the migration fails before it runs anything instead
        /// of indexing every row. Two partial indexes on the same columns
        /// need names of their own.
        pub fn $index_where(&mut self, columns: &[&str], predicate: &str) -> &mut Self {
            let name = $crate::migration::ddl::partial_index_name(self.table(), columns, false);
            self.push_index(name, columns, false, Some(predicate))
        }

        /// A partial index on `columns` under `name`, over the rows
        /// `predicate` holds for, as the generated-name form writes it.
        pub fn $named_where(&mut self, name: &str, columns: &[&str], predicate: &str) -> &mut Self {
            self.push_index(name.to_string(), columns, false, Some(predicate))
        }

        /// A unique index on `columns` among the rows `predicate` holds for,
        /// named `idx_<table>_<columns>_unique_partial` (shortened with a hash
        /// past 63 bytes): `(&["email"], "deleted_at IS NULL")` lets deleted
        /// rows share an address the live ones keep unique.
        ///
        /// `predicate` is SQL written into the statement as given, never
        /// escaped: pass only your own SQL, never a value from a request.
        /// PostgreSQL and SQLite have partial indexes; MySQL and MariaDB do
        /// not, so there the migration fails before it runs anything instead
        /// of making every row unique. Two partial indexes on the same
        /// columns need names of their own.
        pub fn $unique_where(&mut self, columns: &[&str], predicate: &str) -> &mut Self {
            let name = $crate::migration::ddl::partial_index_name(self.table(), columns, true);
            self.push_index(name, columns, true, Some(predicate))
        }

        /// A unique index on `columns` under `name`, among the rows
        /// `predicate` holds for, as the generated-name form writes it.
        pub fn $unique_named_where(
            &mut self,
            name: &str,
            columns: &[&str],
            predicate: &str,
        ) -> &mut Self {
            self.push_index(name.to_string(), columns, true, Some(predicate))
        }
    };
}

pub(crate) use index_methods;

/// Whether `default` is the current timestamp in one of the spellings the
/// backends share between them, with a precision as MySQL and MariaDB write
/// one: `CURRENT_TIMESTAMP(6)`.
pub(super) fn is_current_timestamp(default: &str) -> bool {
    let default = default.trim().to_ascii_uppercase();
    let (name, called) = match default.split_once('(') {
        Some((name, arguments)) => match arguments.strip_suffix(')') {
            Some(digits) if digits.bytes().all(|byte| byte.is_ascii_digit()) => {
                (name.trim_end(), true)
            }
            _ => return false,
        },
        None => (default.as_str(), false),
    };
    matches!(name, "CURRENT_TIMESTAMP" | "LOCALTIMESTAMP") || (called && name == "NOW")
}

/// The current time as a column of type `type_sql` takes it, as precise as
/// the column: `CURRENT_TIMESTAMP(6)` for a `DATETIME(6)`. `None` for a type
/// that holds no timestamp.
pub(super) fn current_time_for(type_sql: &str) -> Option<String> {
    let type_sql = type_sql.trim().to_ascii_uppercase();
    let precision = ["DATETIME", "TIMESTAMP"]
        .iter()
        .find_map(|name| type_sql.strip_prefix(name))?
        .trim();
    if precision.is_empty() {
        return Some("CURRENT_TIMESTAMP".to_string());
    }
    let digits = precision.strip_prefix('(')?.strip_suffix(')')?.trim();
    (!digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| format!("CURRENT_TIMESTAMP({digits})"))
}

/// Whether SQLite can add a column with `default` to a table that has rows:
/// `ALTER TABLE .. ADD COLUMN` takes no current-time default and no
/// parenthesized expression.
pub(crate) fn sqlite_can_add_with_default(default: &str) -> bool {
    let default = default.trim();
    !(default.starts_with('(')
        || is_current_timestamp(default)
        || default.eq_ignore_ascii_case("CURRENT_DATE")
        || default.eq_ignore_ascii_case("CURRENT_TIME"))
}

/// Map a PostgreSQL integer type to the serial pseudo-type of the same width.
///
/// The width is preserved rather than widened to `BIGSERIAL`: the column keeps
/// the type the migration declared.
/// Types with no serial form are left alone.
fn postgres_serial_type(sql_type: &str) -> Option<&'static str> {
    match sql_type.trim().to_uppercase().as_str() {
        "SMALLINT" | "INT2" => Some("SMALLSERIAL"),
        // CockroachDB makes a plain `SERIAL` a 64-bit column.
        "INTEGER" | "INT" | "INT4" => Some("SERIAL4"),
        "BIGINT" | "INT8" => Some("BIGSERIAL"),
        _ => None,
    }
}

/// Render `CREATE TABLE`, one column or table constraint per line.
///
/// `table` arrives quoted, because the callers disagree on what a dotted name
/// means: migrations quote it as one identifier, while schema export and sync
/// qualify it with a schema.
///
/// A MySQL or MariaDB table is declared `utf8mb4`: it otherwise inherits the
/// database's character set, which is latin1 by default before MariaDB 11.6
/// and MySQL 8.0, and a latin1 column rejects most of what a Rust `String` can
/// hold.
pub(crate) fn create_table(
    db_type: DatabaseType,
    table: &str,
    if_not_exists: bool,
    columns: &[ColumnDefinition],
    primary_key: &[String],
    constraints: &[String],
) -> String {
    let mut lines: Vec<String> = columns
        .iter()
        .map(|column| column.to_sql(db_type))
        .collect();

    if !primary_key.is_empty() {
        lines.push(format!(
            "PRIMARY KEY ({})",
            column_list(db_type, primary_key, "")
        ));
    }

    lines.extend_from_slice(constraints);

    let exists_clause = if if_not_exists { "IF NOT EXISTS " } else { "" };
    let table_options = match db_type {
        DatabaseType::MySQL | DatabaseType::MariaDB => " DEFAULT CHARSET=utf8mb4",
        DatabaseType::Postgres | DatabaseType::SQLite => "",
    };
    format!(
        "CREATE TABLE {}{} (\n    {}\n){}",
        exists_clause,
        table,
        lines.join(",\n    "),
        table_options
    )
}

/// Render `CREATE [UNIQUE] INDEX` on the already-quoted `table`.
///
/// `IF NOT EXISTS` is dropped on MySQL, which rejects it outright - aborting a
/// `create_table_if_not_exists` migration after its table was created. MariaDB
/// accepts it.
pub(crate) fn create_index(
    db_type: DatabaseType,
    name: &str,
    table: &str,
    columns: &[impl AsRef<str>],
    unique: bool,
    if_not_exists: bool,
) -> String {
    let index_type = if unique { "UNIQUE INDEX" } else { "INDEX" };
    let exists_clause = if if_not_exists && db_type != DatabaseType::MySQL {
        "IF NOT EXISTS "
    } else {
        ""
    };

    format!(
        "CREATE {} {}{} ON {} ({})",
        index_type,
        exists_clause,
        quote_ident(db_type, name),
        table,
        column_list(db_type, columns, "")
    )
}

/// [`create_index`] for an index a migration builder declares, over the rows
/// `predicate` holds for when one is given: `.. WHERE <predicate>`, the
/// developer's SQL as given. MySQL and MariaDB have no partial indexes, and a
/// full index in its place would refuse rows the predicate leaves out, so
/// there a predicate is an error.
pub(crate) fn create_index_where(
    db_type: DatabaseType,
    table: &str,
    index: &IndexDefinition,
    predicate: Option<&str>,
    if_not_exists: bool,
) -> Result<String> {
    let sql = create_index(
        db_type,
        &index.name,
        table,
        &index.columns,
        index.unique,
        if_not_exists,
    );
    match (predicate, db_type) {
        (None, _) => Ok(sql),
        (Some(predicate), DatabaseType::Postgres | DatabaseType::SQLite) => {
            Ok(format!("{sql} WHERE {predicate}"))
        }
        (Some(predicate), DatabaseType::MySQL | DatabaseType::MariaDB) => {
            Err(Error::backend_not_supported(
                format!(
                    "{db_type} has no partial indexes, so index '{}' on {table} (WHERE \
                     {predicate}) is refused rather than created over every row. Declare it \
                     only where `Schema::database_type()` is PostgreSQL or SQLite, or index a \
                     generated column that is NULL where the predicate is false.",
                    index.name
                ),
                db_type.to_string(),
            ))
        }
    }
}

/// `DROP INDEX` of the index `name` on `table`, both in `schema` when one is
/// given. MySQL and MariaDB name the table, and take no `IF EXISTS` (MySQL has
/// none); the others name the index, which lives in its table's schema.
pub(crate) fn drop_index(
    db_type: DatabaseType,
    schema: Option<&str>,
    table: &str,
    name: &str,
    if_exists: bool,
) -> String {
    let qualified = |object: &str| quote_qualified(db_type, schema, object);
    match db_type {
        DatabaseType::MySQL | DatabaseType::MariaDB => format!(
            "DROP INDEX {} ON {}",
            quote_ident(db_type, name),
            qualified(table)
        ),
        DatabaseType::Postgres | DatabaseType::SQLite => format!(
            "DROP INDEX {}{}",
            if if_exists { "IF EXISTS " } else { "" },
            qualified(name)
        ),
    }
}

/// Render `ALTER TABLE ... ADD COLUMN` on the already-quoted `table`.
pub(crate) fn add_column(db_type: DatabaseType, table: &str, column: &ColumnDefinition) -> String {
    format!(
        "ALTER TABLE {} ADD COLUMN {}",
        table,
        column.to_sql(db_type)
    )
}

/// A migration's table `name` as its schema and table: `app.users` is the
/// table `users` in PostgreSQL's schema, or MySQL's and MariaDB's database,
/// `app`. SQLite keeps the tables in its main database, as schema sync does,
/// so there the schema part is dropped.
pub(crate) fn table_parts(db_type: DatabaseType, name: &str) -> (Option<&str>, &str) {
    match name.split_once('.') {
        Some((schema, table)) if db_type != DatabaseType::SQLite => (Some(schema), table),
        Some((_, table)) => (None, table),
        None => (None, name),
    }
}

/// A migration's table `name` quoted for a statement, schema-qualified when
/// [`table_parts`] finds a schema.
pub(crate) fn quote_table(db_type: DatabaseType, name: &str) -> String {
    let (schema, table) = table_parts(db_type, name);
    quote_qualified(db_type, schema, table)
}

/// Render the statement that renames table `from` to `to`.
///
/// MySQL and MariaDB spell it `RENAME TABLE`, where an unqualified `to`
/// stays in `from`'s database; PostgreSQL and SQLite take `ALTER TABLE ...
/// RENAME TO`, whose new name is never qualified: the table keeps its schema.
pub(crate) fn rename_table(db_type: DatabaseType, from: &str, to: &str) -> String {
    let (from_schema, _) = table_parts(db_type, from);
    let (to_schema, to_table) = table_parts(db_type, to);
    let from = quote_table(db_type, from);
    match db_type {
        DatabaseType::MySQL | DatabaseType::MariaDB => format!(
            "RENAME TABLE {from} TO {}",
            quote_qualified(db_type, to_schema.or(from_schema), to_table)
        ),
        DatabaseType::Postgres | DatabaseType::SQLite => {
            format!(
                "ALTER TABLE {from} RENAME TO {}",
                quote_ident(db_type, to_table)
            )
        }
    }
}
