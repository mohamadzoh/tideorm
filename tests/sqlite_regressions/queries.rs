//! Query-builder reads.

#[path = "queries/aggregates.rs"]
mod aggregates;

#[path = "queries/builder_api.rs"]
mod builder_api;

#[path = "queries/chunk.rs"]
mod chunk;

#[path = "queries/computed_aggregates.rs"]
mod computed_aggregates;

#[path = "queries/cursor_pages.rs"]
mod cursor_pages;

#[path = "queries/distinct.rs"]
mod distinct;

#[path = "queries/decimals.rs"]
mod decimals;

#[path = "queries/enum_columns.rs"]
mod enum_columns;

#[path = "queries/expressions.rs"]
mod expressions;

#[path = "queries/filters.rs"]
mod filters;

#[path = "queries/grouped_aggregates.rs"]
mod grouped_aggregates;

#[path = "queries/json_rows.rs"]
mod json_rows;

#[path = "queries/ordering.rs"]
mod ordering;

#[path = "queries/projections.rs"]
mod projections;

#[path = "queries/quoted_names.rs"]
mod quoted_names;

#[path = "queries/refusals.rs"]
mod refusals;

#[path = "queries/schema_columns.rs"]
mod schema_columns;

#[path = "queries/terminals.rs"]
mod terminals;

#[path = "queries/text_search.rs"]
mod text_search;
