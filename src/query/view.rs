//! A query seen without its model type.
//!
//! The builder's rendering and the checks before a run read the model only
//! for its names, columns and rules. Written against [`QueryView`], which
//! carries those as one [`ModelInfo`] constant per model, they compile once
//! instead of once for every model an application declares.

use crate::model::{EncryptedColumn, Model};
use crate::orm::ColumnType;

use super::QueryBuilder;
use super::clauses::Clauses;

/// What a query reads from its model, as function pointers.
#[derive(Debug)]
pub(crate) struct ModelInfo {
    type_name: fn() -> &'static str,
    table_name: fn() -> &'static str,
    schema_name: fn() -> Option<&'static str>,
    column_names: fn() -> &'static [&'static str],
    field_names: fn() -> &'static [&'static str],
    canonical_column_name: fn(&str) -> Option<&'static str>,
    canonical_column_parts: fn(&str) -> (Option<&str>, &str),
    column_named: fn(&str) -> &str,
    own_column_name: fn(&str) -> Option<&'static str>,
    own_column_reference: fn(&str) -> Option<(bool, &'static str)>,
    owns_table_reference: fn(&str) -> bool,
    column_type: fn(&str) -> Option<ColumnType>,
    encrypted_column: fn(&str) -> Option<EncryptedColumn>,
    encrypted_fields: fn() -> &'static [(&'static str, &'static str)],
    has_encrypted_fields: fn() -> bool,
    soft_delete_enabled: fn() -> bool,
    deleted_at_column: fn() -> &'static str,
    rules: fn() -> &'static crate::rules::Rules,
}

/// Holds each model's [`ModelInfo`], so a `&'static` to it costs nothing.
trait Described: Model {
    const INFO: ModelInfo = ModelInfo {
        type_name: std::any::type_name::<Self>,
        table_name: Self::table_name,
        schema_name: Self::schema_name,
        column_names: Self::column_names,
        field_names: Self::field_names,
        canonical_column_name: Self::canonical_column_name,
        canonical_column_parts: Self::canonical_column_parts,
        column_named: Self::column_named,
        own_column_name: Self::own_column_name,
        own_column_reference: Self::own_column_reference,
        owns_table_reference: Self::owns_table_reference,
        column_type: crate::internal::column_type_of::<Self>,
        encrypted_column: crate::model::__encrypted_column::<Self>,
        encrypted_fields: Self::encrypted_fields,
        has_encrypted_fields: Self::has_encrypted_fields,
        soft_delete_enabled: Self::soft_delete_enabled,
        deleted_at_column: Self::deleted_at_column,
        rules: Self::__rules,
    };
}

impl<M: Model> Described for M {}

/// `M`'s [`ModelInfo`].
pub(crate) fn model_info<M: Model>() -> &'static ModelInfo {
    &<M as Described>::INFO
}

impl ModelInfo {
    pub(crate) fn type_name(&self) -> &'static str {
        (self.type_name)()
    }
    pub(crate) fn table_name(&self) -> &'static str {
        (self.table_name)()
    }
    pub(crate) fn schema_name(&self) -> Option<&'static str> {
        (self.schema_name)()
    }
    pub(crate) fn column_names(&self) -> &'static [&'static str] {
        (self.column_names)()
    }
    pub(crate) fn field_names(&self) -> &'static [&'static str] {
        (self.field_names)()
    }
    pub(crate) fn canonical_column_name(&self, name: &str) -> Option<&'static str> {
        (self.canonical_column_name)(name)
    }
    pub(crate) fn canonical_column_parts<'n>(&self, name: &'n str) -> (Option<&'n str>, &'n str) {
        (self.canonical_column_parts)(name)
    }
    pub(crate) fn column_named<'n>(&self, name: &'n str) -> &'n str {
        (self.column_named)(name)
    }
    pub(crate) fn own_column_name(&self, name: &str) -> Option<&'static str> {
        (self.own_column_name)(name)
    }
    pub(crate) fn own_column_reference(&self, name: &str) -> Option<(bool, &'static str)> {
        (self.own_column_reference)(name)
    }
    pub(crate) fn owns_table_reference(&self, reference: &str) -> bool {
        (self.owns_table_reference)(reference)
    }
    /// [`crate::internal::column_type_of`] for this model.
    pub(crate) fn column_type(&self, column: &str) -> Option<ColumnType> {
        (self.column_type)(column)
    }
    /// [`crate::model::__encrypted_column`] for this model.
    pub(crate) fn encrypted_column(&self, column: &str) -> Option<EncryptedColumn> {
        (self.encrypted_column)(column)
    }
    pub(crate) fn encrypted_fields(&self) -> &'static [(&'static str, &'static str)] {
        (self.encrypted_fields)()
    }
    pub(crate) fn has_encrypted_fields(&self) -> bool {
        (self.has_encrypted_fields)()
    }
    pub(crate) fn soft_delete_enabled(&self) -> bool {
        (self.soft_delete_enabled)()
    }
    pub(crate) fn deleted_at_column(&self) -> &'static str {
        (self.deleted_at_column)()
    }
    pub(crate) fn rules(&self) -> &'static crate::rules::Rules {
        (self.rules)()
    }
}

/// A query's clauses and its model's [`ModelInfo`], borrowed from the builder.
#[derive(Clone, Copy)]
pub(crate) struct QueryView<'a> {
    pub(crate) model: &'static ModelInfo,
    pub(crate) database: &'a Option<crate::database::Database>,
    pub(crate) clauses: &'a Clauses,
    /// See `QueryBuilder::self_join_depth`.
    pub(crate) self_join_depth: usize,
    /// Whether the model's own columns are written with its table even without
    /// a join: in HAVING and ORDER BY, MySQL reads a bare name as the output
    /// of that name.
    pub(crate) qualify_own: bool,
}

impl<M: Model> QueryBuilder<M> {
    /// This query as its rendering and checks read it.
    pub(crate) fn view(&self) -> QueryView<'_> {
        QueryView {
            model: model_info::<M>(),
            database: &self.database,
            clauses: &self.clauses,
            self_join_depth: self.self_join_depth,
            qualify_own: false,
        }
    }
}
