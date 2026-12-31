//! Naming a typed column in a query's result.

use super::{Column, IntoColumnName, IntoColumnNames};

/// A typed column and the name it takes in the result, which
/// [`Column::alias`] makes for a query's `select()` and `add_select()`.
///
/// Only a projection has names of its own: a filter that compares with a value
/// does not compile with one, and any other clause fails when the query runs.
#[derive(Debug, Clone)]
pub struct AliasedColumn {
    schema: Option<&'static str>,
    table: Option<&'static str>,
    /// `column AS alias`, as a string projection writes it.
    projection: String,
}

impl<T> Column<T> {
    /// This column under the name `alias` in the result.
    ///
    /// Two columns of one name, such as the `name` of two joined tables,
    /// need one, and so does a column read into a struct field of another
    /// name:
    ///
    /// ```
    /// use tideorm::prelude::*;
    /// # #[tideorm::model(table = "authors")]
    /// # struct Author { #[tideorm(primary_key)] id: i64, name: String }
    /// # #[tideorm::model(table = "books")]
    /// # struct Book { #[tideorm(primary_key)] id: i64, author_id: i64, name: String }
    /// #[derive(serde::Deserialize)]
    /// struct Listed { name: String, author_name: String }
    ///
    /// let query = Book::query()
    ///     .join::<Author>(JoinType::Inner, Book::AUTHOR_ID, Author::ID)
    ///     .select((Book::NAME, Author::NAME.alias("author_name")));
    /// query.validate().unwrap();
    /// // query.get_as::<Listed>().await?
    /// ```
    pub fn alias(self, alias: &str) -> AliasedColumn {
        AliasedColumn {
            schema: self.schema,
            table: self.table,
            projection: format!("{} AS {alias}", self.name),
        }
    }
}

impl IntoColumnName for AliasedColumn {
    fn column_name(&self) -> &str {
        &self.projection
    }

    fn column_table(&self) -> Option<&str> {
        self.table
    }

    fn column_schema(&self) -> Option<&str> {
        self.schema
    }
}

impl IntoColumnNames for AliasedColumn {
    fn visit_columns(&self, visit: &mut dyn FnMut(&dyn IntoColumnName)) {
        visit(self);
    }
}
