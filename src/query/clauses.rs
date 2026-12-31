//! The clauses a query holds, which a [`QueryFragment`](super::QueryFragment)
//! snapshots and [`QueryBuilder::apply`](super::QueryBuilder::apply) merges
//! back.

use super::advanced::{GroupValue, HavingClause, OrderTerm};
use super::builder::{DISTINCT_SELECT_MARKER, bound_order_entry, bound_order_index};
use super::outer::OuterTable;
use super::structure::SubquerySelect;
use super::{CTE, JoinClause, OrGroup, Order, UnionClause, WhereCondition, WindowFunction};
use crate::orm::sql_builder::{LockBehavior, LockType};

/// Every clause of a query: what a [`QueryBuilder`](super::QueryBuilder)
/// holds besides its database, and all a
/// [`QueryFragment`](super::QueryFragment) carries.
///
/// Each field's doc names the rule [`merge`](Self::merge) follows for it:
///
/// - **appended** — every list slot. Merging is additive, so a merged ORDER
///   BY term becomes a *further* sort key rather than replacing the query's.
/// - **last-wins** — every single-value setter slot. Clauses that left the
///   slot unset leave the query's value alone.
/// - **first-wins** — the deferred failures, so the earliest recorded one is
///   the one reported.
#[derive(Debug, Clone, Default)]
pub(crate) struct Clauses {
    /// Structured source tables carried through query composition. **Appended.**
    pub(crate) dependencies: Vec<String>,
    /// Explicit databases of embedded operands, checked again at execution.
    pub(crate) operand_databases: Vec<crate::database::Database>,
    /// WHERE conditions combined with AND. **Appended.**
    pub(crate) conditions: Vec<WhereCondition>,
    /// Parenthesized OR groups, AND-ed with `conditions`. **Appended.**
    pub(crate) or_groups: Vec<OrGroup>,
    /// Index into `or_groups` of the group the `or_where_*` calls share; on
    /// merge it joins the query's own such group instead of being appended.
    pub(crate) simple_or_group: Option<usize>,
    /// ORDER BY terms. **Appended**, so merged terms become the least
    /// significant sort keys. An entry `order_by_raw()` added is a trusted
    /// expression behind a private marker prefix, not a column name.
    pub(crate) order_by: Vec<(String, Order)>,
    /// The ORDER BY terms holding values or a subquery, which entries of
    /// `order_by` name by index. **Appended**, the merged entries renumbered.
    pub(crate) order_terms: Vec<OrderTerm>,
    /// LIMIT. **Last-wins**, mirroring `.limit(5).limit(10)`.
    pub(crate) limit_value: Option<u64>,
    /// OFFSET. **Last-wins.**
    pub(crate) offset_value: Option<u64>,
    /// The typed half of the projection, from `select()`. **Last-wins**, and
    /// `None` means "not chosen", not "select nothing".
    pub(crate) select_columns: Option<Vec<String>>,
    /// Raw SELECT expressions, plus the sentinel `distinct()` records here, so
    /// that `DISTINCT` travels with the projection it modifies. **Appended**,
    /// the sentinel at most once.
    pub(crate) raw_select_expressions: Vec<String>,
    /// Scalar subquery projections, with their bound values. **Appended.**
    pub(crate) subquery_select_expressions: Vec<SubquerySelect>,
    /// GROUP BY columns and computed values. **Appended.**
    pub(crate) group_by: Vec<super::Expression>,
    /// HAVING conditions, AND-ed together. **Appended.**
    pub(crate) having_conditions: Vec<HavingClause>,
    /// Typed HAVING comparisons rechecked after all joins are known. **Appended.**
    pub(crate) having_comparisons: Vec<(String, &'static str)>,
    /// JOIN clauses, in the order they render. **Appended.**
    pub(crate) joins: Vec<JoinClause>,
    /// Compound-select operands. **Appended.**
    pub(crate) unions: Vec<UnionClause>,
    /// Window functions added to the projection. **Appended.**
    pub(crate) window_functions: Vec<WindowFunction>,
    /// `WITH` clause bodies, in declaration order. **Appended.**
    pub(crate) ctes: Vec<CTE>,
    /// Result-cache settings. **Last-wins.**
    pub(crate) cache_options: Option<crate::cache::CacheOptions>,
    /// A caller-supplied cache key, mixed into the structural one.
    /// **Last-wins.**
    pub(crate) cache_key: Option<String>,
    /// The first builder call that failed, reported when the query runs.
    /// **First-wins.**
    pub(crate) invalid_query_reason: Option<String>,
    /// A page number or size `page()` refused, as the field it names and why:
    /// reported as the validation error `Model::paginate` gives the same
    /// input. **First-wins.**
    pub(crate) invalid_page: Option<(&'static str, String)>,
    /// `with_trashed()`. **Last-wins** with `only_trashed`: clauses that set
    /// neither leave the scope alone.
    pub(crate) include_trashed: bool,
    /// `only_trashed()`, which takes precedence over `include_trashed`.
    pub(crate) only_trashed: bool,
    /// `lock_for_update()` or `lock_for_share()`. **Sticky**: merged clauses
    /// that lock make the query lock, and an exclusive lock beats a shared one.
    pub(crate) lock: Option<LockType>,
    /// `skip_locked()` or `nowait()`. **Last-wins.**
    pub(crate) lock_behavior: Option<LockBehavior>,
    /// Which project rules the query is held to. **Not merged**: a query
    /// keeps its own.
    pub(crate) rule_scope: crate::rules::RuleScope,
    /// What an aggregate terminal selects, each under its alias, beside any
    /// projection of the query's own. **Not merged**: only the query a
    /// terminal runs holds any.
    pub(crate) outputs: Vec<(String, GroupValue)>,
    /// What an update's `set_from()` assigns, checked as the query's own
    /// expressions are. **Not merged**: only an update's filter holds any.
    pub(crate) assigned: Vec<super::Expression>,
    /// The enclosing queries' tables a `where_has` closure's conditions may
    /// name. **Not merged**: a query keeps its own.
    pub(crate) outer: Vec<OuterTable>,
}

impl Clauses {
    /// Whether merging these clauses would change nothing. A soft-delete scope
    /// counts: `with_trashed()` alone still changes a query.
    pub(crate) fn is_empty(&self) -> bool {
        self.operand_databases.is_empty()
            && self.conditions.is_empty()
            && self.or_groups.is_empty()
            && self.order_by.is_empty()
            && self.limit_value.is_none()
            && self.offset_value.is_none()
            && self.select_columns.is_none()
            && self.raw_select_expressions.is_empty()
            && self.subquery_select_expressions.is_empty()
            && self.group_by.is_empty()
            && self.having_conditions.is_empty()
            && self.joins.is_empty()
            && self.unions.is_empty()
            && self.window_functions.is_empty()
            && self.ctes.is_empty()
            && self.cache_options.is_none()
            && self.cache_key.is_none()
            && self.invalid_query_reason.is_none()
            && self.invalid_page.is_none()
            && !self.include_trashed
            && !self.only_trashed
            && self.lock.is_none()
            && self.lock_behavior.is_none()
    }

    /// Whether `distinct()` was called.
    pub(crate) fn is_distinct(&self) -> bool {
        self.raw_select_expressions
            .iter()
            .any(|expression| expression == DISTINCT_SELECT_MARKER)
    }

    /// Merge `other` in, as replaying the builder calls that made it would,
    /// each slot by the rule its doc names.
    pub(crate) fn merge(&mut self, other: &Clauses) {
        self.dependencies.extend_from_slice(&other.dependencies);
        self.operand_databases
            .extend_from_slice(&other.operand_databases);
        self.conditions.extend_from_slice(&other.conditions);
        self.merge_or_groups(other);
        let offset = self.order_terms.len();
        self.order_terms.extend_from_slice(&other.order_terms);
        self.order_by
            .extend(other.order_by.iter().map(|(term, direction)| {
                let term = match bound_order_index(term) {
                    Some(index) => bound_order_entry(offset + index),
                    None => term.clone(),
                };
                (term, *direction)
            }));

        if other.limit_value.is_some() {
            self.limit_value = other.limit_value;
        }
        if other.offset_value.is_some() {
            self.offset_value = other.offset_value;
        }
        if other.select_columns.is_some() {
            self.select_columns.clone_from(&other.select_columns);
        }

        // The DISTINCT sentinel is a flag rather than an expression, so a
        // distinct query does not collect a second copy of it.
        let already_distinct = self.is_distinct();
        self.raw_select_expressions.extend(
            other
                .raw_select_expressions
                .iter()
                .filter(|expression| {
                    expression.as_str() != DISTINCT_SELECT_MARKER || !already_distinct
                })
                .cloned(),
        );
        self.subquery_select_expressions
            .extend_from_slice(&other.subquery_select_expressions);

        self.group_by.extend_from_slice(&other.group_by);
        self.having_conditions
            .extend_from_slice(&other.having_conditions);
        self.having_comparisons
            .extend_from_slice(&other.having_comparisons);
        self.joins.extend_from_slice(&other.joins);
        self.unions.extend_from_slice(&other.unions);
        self.window_functions
            .extend_from_slice(&other.window_functions);
        self.ctes.extend_from_slice(&other.ctes);

        if other.cache_options.is_some() {
            self.cache_options.clone_from(&other.cache_options);
        }
        if other.cache_key.is_some() {
            self.cache_key.clone_from(&other.cache_key);
        }

        if self.invalid_query_reason.is_none() {
            self.invalid_query_reason
                .clone_from(&other.invalid_query_reason);
        }
        if self.invalid_page.is_none() {
            self.invalid_page.clone_from(&other.invalid_page);
        }

        if other.only_trashed {
            self.only_trashed = true;
            self.include_trashed = false;
        } else if other.include_trashed {
            self.include_trashed = true;
            self.only_trashed = false;
        }

        if let Some(lock) = other.lock {
            self.add_lock(lock);
        }
        self.lock_behavior = other.lock_behavior.or(self.lock_behavior);
    }

    /// Lock the rows with `lock` unless the query already takes a stronger one.
    pub(crate) fn add_lock(&mut self, lock: LockType) {
        let strength = |lock| match lock {
            LockType::Update => 3,
            LockType::NoKeyUpdate => 2,
            LockType::Share => 1,
            LockType::KeyShare => 0,
        };
        if self.lock.is_none_or(|own| strength(own) < strength(lock)) {
            self.lock = Some(lock);
        }
    }

    /// Append `other`'s OR groups, merging the group its `or_where_*` calls
    /// built into this query's own.
    fn merge_or_groups(&mut self, other: &Clauses) {
        for (index, group) in other.or_groups.iter().enumerate() {
            if other.simple_or_group != Some(index) {
                self.or_groups.push(group.clone());
                continue;
            }

            match self
                .simple_or_group
                .and_then(|own| self.or_groups.get_mut(own))
            {
                Some(own) => own.conditions.extend_from_slice(&group.conditions),
                None => {
                    self.simple_or_group = Some(self.or_groups.len());
                    self.or_groups.push(group.clone());
                }
            }
        }
    }
}
