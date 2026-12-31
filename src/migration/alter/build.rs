//! The statements an [`AlterTableBuilder`] runs.

use std::collections::HashMap;

use crate::config::DatabaseType;
use crate::error::{Error, Result};
use crate::internal::sql_safety::{quote_ident, quote_qualified};
use crate::migration::ddl::is_current_timestamp;
use crate::migration::{column_type_sql, ddl};

use super::mysql_columns::{
    KeptAttributes, added_column_attributes, holds_text, restate_attributes,
};
use super::{AlterOperation, AlterTableBuilder, ColumnChange};

impl AlterTableBuilder {
    /// The name of the unique index a unique `column` added on SQLite comes
    /// with.
    fn sqlite_column_index(&self, column: &str) -> String {
        ddl::index_name(self.table(), &[column], true)
    }

    fn sqlite_index_reference(&self, name: &str) -> String {
        quote_qualified(
            self.database_type,
            self.sqlite_index_schema.as_deref(),
            name,
        )
    }

    pub(crate) fn build(&self) -> Result<Vec<String>> {
        let mut statements = Vec::with_capacity(self.operations.len());
        let mut indexes = self.sqlite_column_indexes.clone();
        // Each column an earlier operation touched, by its lowercased name
        // now: its MySQL declaration, or `None` when it has none left. A
        // column not here is as the table stores it.
        let mut columns: HashMap<String, Option<KeptAttributes>> = HashMap::new();
        for operation in &self.operations {
            // SQLite refuses to drop a column an index covers, such as the
            // unique index a unique column added on SQLite comes with. Only
            // this table's: SQLite names indexes per database, so another
            // table's index can have the name this one's would get.
            if let AlterOperation::DropColumn(name) = operation
                && self.database_type == DatabaseType::SQLite
            {
                for (_, existing) in indexes.iter().filter(|(column, _)| column == name) {
                    statements.push(format!(
                        "DROP INDEX {}",
                        self.sqlite_index_reference(existing)
                    ));
                }
                indexes.retain(|(column, _)| column != name);
            }
            statements.extend(self.build_operation(operation, &mut columns)?);
            if let Some(column) = self.sqlite_unique_addition(operation) {
                let index = self.sqlite_column_index(&column.name);
                statements.push(format!(
                    "CREATE UNIQUE INDEX {} ON {} ({})",
                    self.sqlite_index_reference(&index),
                    quote_ident(self.database_type, self.table()),
                    quote_ident(self.database_type, &column.name),
                ));
                indexes.push((column.name.clone(), index));
            }
            match operation {
                AlterOperation::RenameColumn(from, to) => {
                    for (column, _) in &mut indexes {
                        if column == from {
                            column.clone_from(to);
                        }
                    }
                }
                // A partial one is never dropped with its column, as in
                // `Schema::sqlite_column_indexes`: SQLite refuses the drop.
                AlterOperation::AddIndex(index, None) if index.columns.len() == 1 => {
                    indexes.push((index.columns[0].clone(), index.name.clone()));
                }
                AlterOperation::DropIndex(name) => indexes.retain(|(_, index)| index != name),
                _ => {}
            }
        }
        Ok(statements)
    }

    /// The column `operation` adds when it is a unique one added on SQLite,
    /// which refuses `ADD COLUMN .. UNIQUE`: the column is added without the
    /// constraint and a unique index enforces it.
    fn sqlite_unique_addition<'a>(
        &self,
        operation: &'a AlterOperation,
    ) -> Option<&'a ddl::ColumnDefinition> {
        match operation {
            AlterOperation::AddColumn(column, _)
                if self.database_type == DatabaseType::SQLite
                    && column.unique
                    && !column.primary_key =>
            {
                Some(column)
            }
            _ => None,
        }
    }

    /// The error for what SQLite's `ALTER TABLE` cannot do, with what to do
    /// instead besides rebuilding the table.
    fn sqlite_cannot(&self, what: &str, alternative: &str) -> Error {
        Error::backend_not_supported(
            format!(
                "SQLite cannot {what} on table '{}'. Instead, {alternative}rebuild the table in \
                 a migration whose `foreign_keys_off()` is true: create a new table with the \
                 target definition, copy the rows across, drop the old table and rename the \
                 new one.",
                self.name
            ),
            "SQLite",
        )
    }

    fn build_operation(
        &self,
        operation: &AlterOperation,
        columns: &mut HashMap<String, Option<KeptAttributes>>,
    ) -> Result<Vec<String>> {
        let db_type = self.database_type;
        let table = ddl::quote_table(db_type, &self.name);

        let sql = match operation {
            AlterOperation::AddColumn(column, key) => {
                columns.insert(
                    column.name.to_ascii_lowercase(),
                    added_column_attributes(column, db_type),
                );
                let mut plain;
                let column = match self.sqlite_unique_addition(operation) {
                    Some(column) => {
                        plain = column.clone();
                        plain.unique = false;
                        &plain
                    }
                    None => column,
                };
                let mut sql = ddl::add_column(db_type, &table, column);
                match key {
                    // SQLite adds no table constraint, but takes the key with
                    // the column.
                    Some(key) if db_type == DatabaseType::SQLite => {
                        sql.push(' ');
                        sql.push_str(&key.column_constraint_sql(db_type, self.table()));
                    }
                    Some(key) => {
                        return Ok(vec![
                            sql,
                            format!(
                                "ALTER TABLE {} ADD {}",
                                table,
                                key.constraint_sql(db_type, self.table())
                            ),
                        ]);
                    }
                    None => {}
                }
                sql
            }
            AlterOperation::DropColumn(name) => {
                columns.insert(name.to_ascii_lowercase(), None);
                format!(
                    "ALTER TABLE {} DROP COLUMN {}",
                    table,
                    quote_ident(db_type, name)
                )
            }
            AlterOperation::RenameColumn(from, to) => {
                let from_key = from.to_ascii_lowercase();
                let definition = self.column_declaration(columns, &from_key);
                columns.insert(from_key, None);
                columns.insert(to.to_ascii_lowercase(), definition);
                format!(
                    "ALTER TABLE {} RENAME COLUMN {} TO {}",
                    table,
                    quote_ident(db_type, from),
                    quote_ident(db_type, to)
                )
            }
            AlterOperation::ChangeColumn(name, change) => {
                return self.change_column_sql(&table, name, change, columns);
            }
            AlterOperation::AddIndex(index, predicate) => {
                ddl::create_index_where(db_type, &table, index, predicate.as_deref(), false)?
            }
            AlterOperation::DropIndex(name) => {
                let (schema, table) = ddl::table_parts(db_type, &self.name);
                ddl::drop_index(db_type, schema, table, name, false)
            }
            AlterOperation::AddForeignKey(key) => {
                if db_type == DatabaseType::SQLite {
                    return Err(self.sqlite_cannot(
                        &format!("add foreign key '{}'", key.name(self.table())),
                        "add the key with a new column (`add_column(..).references(..)`) or ",
                    ));
                }
                format!(
                    "ALTER TABLE {} ADD {}",
                    table,
                    key.constraint_sql(db_type, self.table())
                )
            }
            AlterOperation::DropForeignKey(name) => match db_type {
                DatabaseType::Postgres => format!(
                    "ALTER TABLE {} DROP CONSTRAINT {}",
                    table,
                    quote_ident(db_type, name)
                ),
                DatabaseType::MySQL | DatabaseType::MariaDB => format!(
                    "ALTER TABLE {} DROP FOREIGN KEY {}",
                    table,
                    quote_ident(db_type, name)
                ),
                DatabaseType::SQLite => {
                    return Err(self.sqlite_cannot(&format!("drop foreign key '{name}'"), ""));
                }
            },
        };

        Ok(vec![sql])
    }

    /// The MySQL declaration of the column `key` after the operations in
    /// `columns`.
    fn column_declaration(
        &self,
        columns: &HashMap<String, Option<KeptAttributes>>,
        key: &str,
    ) -> Option<KeptAttributes> {
        columns
            .get(key)
            .map_or_else(|| self.kept_attributes.get(key).cloned(), Clone::clone)
    }

    /// The statements that make `change` to the column `name` of the quoted
    /// `table`: none for an empty change.
    fn change_column_sql(
        &self,
        table: &str,
        name: &str,
        change: &ColumnChange,
        columns: &mut HashMap<String, Option<KeptAttributes>>,
    ) -> Result<Vec<String>> {
        let db_type = self.database_type;
        let column = quote_ident(db_type, name);
        let sql = match db_type {
            DatabaseType::Postgres => {
                let mut actions = Vec::new();
                if let Some(None) = &change.default {
                    actions.push(format!("ALTER COLUMN {column} DROP DEFAULT"));
                }
                if let Some(column_type) = &change.column_type {
                    actions.push(format!(
                        "ALTER COLUMN {column} TYPE {}",
                        column_type_sql(column_type, db_type)
                    ));
                }
                if let Some(Some(default)) = &change.default {
                    actions.push(format!("ALTER COLUMN {column} SET DEFAULT {default}"));
                }
                match change.nullable {
                    Some(true) => actions.push(format!("ALTER COLUMN {column} DROP NOT NULL")),
                    Some(false) => actions.push(format!("ALTER COLUMN {column} SET NOT NULL")),
                    None => {}
                }
                if actions.is_empty() {
                    return Ok(Vec::new());
                }
                format!("ALTER TABLE {} {}", table, actions.join(", "))
            }
            DatabaseType::MySQL | DatabaseType::MariaDB => {
                let key = name.to_ascii_lowercase();
                let kept = self.column_declaration(columns, &key);
                // `SET DEFAULT` takes no current time, which only a restated
                // column does.
                let current_time =
                    matches!(&change.default, Some(Some(default)) if is_current_timestamp(default));
                if !change.restates() && !(current_time && kept.is_some()) {
                    let sql = match &change.default {
                        Some(Some(default)) => {
                            // MySQL takes a `TEXT`, `BLOB` or `JSON` default
                            // only as an expression.
                            let expression = kept.as_ref().is_some_and(|kept| {
                                let type_sql = kept.column_type.to_ascii_lowercase();
                                type_sql.ends_with("text")
                                    || type_sql.ends_with("blob")
                                    || type_sql == "json"
                            }) && !default.eq_ignore_ascii_case("NULL")
                                && !default.starts_with('(');
                            let default = if expression {
                                format!("({default})")
                            } else {
                                default.clone()
                            };
                            format!(
                                "ALTER TABLE {table} ALTER COLUMN {column} SET DEFAULT {default}"
                            )
                        }
                        Some(None) => {
                            format!("ALTER TABLE {table} ALTER COLUMN {column} DROP DEFAULT")
                        }
                        None => return Ok(Vec::new()),
                    };
                    if let Some(mut kept) = kept {
                        kept.rest = restate_attributes(
                            &kept.rest,
                            None,
                            change.default.as_ref(),
                            &kept.column_type,
                        );
                        columns.insert(key, Some(kept));
                    }
                    return Ok(vec![sql]);
                }
                // A bare `MODIFY COLUMN` would drop NOT NULL, the default and
                // AUTO_INCREMENT from a column not read.
                let Some(kept) = kept else {
                    return Err(Error::query(format!(
                        "cannot change column '{}' of table '{}': MySQL restates a column \
                         whole, and the table has no such column to restate",
                        name, self.name
                    )));
                };
                let type_sql = change.column_type.as_ref().map_or_else(
                    || kept.column_type.clone(),
                    |column_type| column_type_sql(column_type, db_type),
                );
                // A character set or collation stays with a column that still
                // holds text, which would otherwise take the table's; any
                // other type refuses one.
                let character = if holds_text(&type_sql) {
                    kept.character
                } else {
                    String::new()
                };
                let rest = restate_attributes(
                    &kept.rest,
                    change.nullable,
                    change.default.as_ref(),
                    &type_sql,
                );
                let mut sql = format!("ALTER TABLE {table} MODIFY COLUMN {column} {type_sql}");
                for attribute in [character.as_str(), rest.as_str()] {
                    if !attribute.is_empty() {
                        sql.push(' ');
                        sql.push_str(attribute);
                    }
                }
                columns.insert(
                    key,
                    Some(KeptAttributes {
                        column_type: type_sql,
                        character,
                        rest,
                    }),
                );
                sql
            }
            // Emitting a SQL comment here would let the migration be recorded
            // as applied while the column keeps its old definition.
            DatabaseType::SQLite => {
                return Err(self.sqlite_cannot(
                    &format!("change the type, nullability or default of column '{name}'"),
                    "",
                ));
            }
        };
        Ok(vec![sql])
    }
}
