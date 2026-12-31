//! Scenarios of the query and model features every backend target runs, one
//! file per feature. The including target supplies `mod backend` and
//! `mod schema_script`, as `integration_parity.rs` describes.

mod column_updates;
mod expressions;
mod insert_missing;
mod null_lookups;
mod ordering;
mod outer_columns;
mod own_errors;
mod read_only_models;
mod row_locks;
mod schema_check;
mod text_search;
#[cfg(feature = "translations")]
mod translated_fields;
mod typed_columns;
