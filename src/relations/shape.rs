//! [`RelationShape`]: the order and filter a relation field declares, which
//! every read of it applies.

use crate::model::Model;
use crate::query::{Order, QueryBuilder};

/// What a `has_one` or `has_many` field's `latest = ".."`, `oldest = ".."`
/// and `filter = ".."` attributes declare: the column its rows are ordered
/// by, and the function that narrows them. Its lazy reads and `with()` both
/// apply it. Built by the derive.
#[doc(hidden)]
pub struct RelationShape<E: Model> {
    pub(crate) order: Option<(&'static str, Order)>,
    pub(crate) filter: Option<fn(QueryBuilder<E>) -> QueryBuilder<E>>,
}

impl<E: Model> RelationShape<E> {
    /// The shape that orders by `order` and narrows with `filter`.
    pub const fn new(
        order: Option<(&'static str, Order)>,
        filter: Option<fn(QueryBuilder<E>) -> QueryBuilder<E>>,
    ) -> Self {
        Self { order, filter }
    }

    /// `query` ordered and narrowed as the relation declares.
    pub(crate) fn apply(&self, query: QueryBuilder<E>) -> QueryBuilder<E> {
        self.apply_with(query, |query| query)
    }

    /// `query` ordered and narrowed as the relation declares, then by
    /// `extra` (a `load_with` closure): the `latest` or `oldest` order first,
    /// with NULLs last, so an order the filter or `extra` adds only breaks
    /// its ties, and the primary key last, so a to-one relation reads the
    /// same row on every backend and every call.
    pub(crate) fn apply_with(
        &self,
        mut query: QueryBuilder<E>,
        extra: impl FnOnce(QueryBuilder<E>) -> QueryBuilder<E>,
    ) -> QueryBuilder<E> {
        if let Some((column, order)) = self.order {
            query = query.order_nulls_last(column, order);
        }
        if let Some(filter) = self.filter {
            query = filter(query);
        }
        query = extra(query);
        if let Some((_, order)) = self.order {
            for key in E::primary_key_names() {
                query = query.order_by(*key, order);
            }
        }
        query
    }

    /// Whether the relation reads its rows as they are, unordered and
    /// unfiltered: any of them is the one a to-one relation holds.
    #[cfg(feature = "entity-manager")]
    pub(crate) fn is_plain(&self) -> bool {
        self.order.is_none() && self.filter.is_none()
    }

    /// Whether the relation narrows its rows with a function of the
    /// developer's, which the project's raw-SQL rules hold.
    pub(crate) fn has_filter(&self) -> bool {
        self.filter.is_some()
    }
}

impl<E: Model> Default for RelationShape<E> {
    fn default() -> Self {
        Self::new(None, None)
    }
}

impl<E: Model> Clone for RelationShape<E> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<E: Model> Copy for RelationShape<E> {}

impl<E: Model> std::fmt::Debug for RelationShape<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelationShape")
            .field("order", &self.order)
            .field("filter", &self.filter.is_some())
            .finish()
    }
}
