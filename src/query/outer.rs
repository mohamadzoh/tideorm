//! The tables of enclosing queries, which the conditions inside a `where_has`
//! closure may name beside the related rows'.

use std::collections::BTreeSet;

use super::QueryView;
use super::builder::schema_and_table;
use super::view::ModelInfo;
use crate::model::EncryptedColumn;
use crate::orm::ColumnType;

/// One name a correlated subquery can reach an enclosing query's table by.
#[derive(Debug, Clone)]
pub(crate) struct OuterTable {
    /// What a reference writes before the column.
    pub(in crate::query) qualifier: String,
    /// The alias the statement reads the table under, when it has one.
    alias: Option<String>,
    /// The table, with its schema, as the model registry knows it.
    table: String,
    /// The enclosing query's model; `None` for a table it joins.
    pub(in crate::query) model: Option<&'static ModelInfo>,
}

impl OuterTable {
    /// The name the statement knows the table by.
    pub(in crate::query) fn sql_name(&self) -> &str {
        self.alias.as_deref().unwrap_or(&self.qualifier)
    }

    /// The database column `name`, a column or a field of the model, stands for.
    pub(in crate::query) fn column<'n>(&self, name: &'n str) -> &'n str {
        self.model
            .and_then(|model| model.canonical_column_name(name))
            .unwrap_or(name)
    }

    pub(in crate::query) fn column_type(&self, column: &str) -> Option<ColumnType> {
        match self.model {
            Some(model) => model.column_type(column),
            None => crate::sync::registered_column_type(&self.table, column),
        }
    }

    pub(in crate::query) fn encrypted_column(&self, column: &str) -> Option<EncryptedColumn> {
        match self.model {
            Some(model) => model.encrypted_column(column),
            None => {
                let (schema, table) = schema_and_table(&self.table);
                crate::sync::registered_encrypted_column(schema, table, column)
            }
        }
    }
}

impl<'a> QueryView<'a> {
    /// The enclosing query's table `qualifier` names, when this query has no
    /// join by that name.
    pub(in crate::query) fn outer_table(&self, qualifier: &str) -> Option<&'a OuterTable> {
        if self.join_named(qualifier).is_some() {
            return None;
        }
        self.clauses
            .outer
            .iter()
            .find(|outer| outer.qualifier == qualifier)
    }

    /// What a subquery of this query can name from it: its own table, its
    /// joins and what it was given itself, the nearest first. A name whose
    /// alias the subquery takes for its own rows (`shadowed`) is out of reach.
    pub(in crate::query) fn tables_in_scope(&self, shadowed: &str) -> Vec<OuterTable> {
        let table = self.model.table_name();
        let alias = (self.self_join_depth > 0).then(|| self.own_table_ref().into_owned());
        let qualified = self
            .model
            .schema_name()
            .map(|schema| format!("{schema}.{table}"));
        let full_name = qualified.clone().unwrap_or_else(|| table.to_string());
        let mut tables: Vec<OuterTable> = std::iter::once(table.to_string())
            .chain(qualified)
            .map(|qualifier| OuterTable {
                qualifier,
                alias: alias.clone(),
                table: full_name.clone(),
                model: Some(self.model),
            })
            .collect();
        for join in &self.clauses.joins {
            let mut joined = |qualifier: &str| {
                tables.push(OuterTable {
                    qualifier: qualifier.to_string(),
                    alias: None,
                    table: join.table.clone(),
                    model: None,
                });
            };
            joined(join.qualifier());
            if join.alias.is_none() && join.table != join.qualifier() {
                joined(&join.table);
            }
        }
        tables.extend_from_slice(&self.clauses.outer);

        // Deduplicated first, so a hidden name never falls back to a farther row.
        let mut seen = BTreeSet::new();
        tables.retain(|outer| {
            seen.insert(outer.qualifier.clone()) && outer.alias.as_deref() != Some(shadowed)
        });
        tables
    }
}
