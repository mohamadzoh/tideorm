//! Model relations.
//!
//! Relations are declared as *struct fields* — this is the defining shape of the
//! library. A `#[tideorm(..)]` attribute on the field tells the derive which
//! columns link the two models, and the derive's `with_relations()` rebuilds the
//! wrapper from the model's own column values every time a model is loaded:
//!
//! ```ignore
//! #[tideorm::model(table = "users")]
//! pub struct User {
//!     #[tideorm(primary_key, auto_increment)]
//!     pub id: i64,
//!     #[tideorm(has_one = "Profile", foreign_key = "user_id")]
//!     pub profile: HasOne<Profile>,
//!     #[tideorm(has_many = "Post", foreign_key = "user_id")]
//!     pub posts: HasMany<Post>,
//! }
//!
//! let posts = user.posts.load().await?;
//! ```
//!
//! ## Choosing a wrapper
//!
//! | Wrapper | Shape |
//! |---|---|
//! | [`HasOne`] / [`HasMany`] | The foreign key lives on the *related* table. |
//! | [`BelongsTo`] | The foreign key lives on *this* table. |
//! | [`HasManyThrough`] | Reached through a pivot table. |
//! | [`MorphOne`] / [`MorphMany`] / [`MorphTo`] | Linked by a `(type, id)` column pair. |
//! | [`SelfRef`] / [`SelfRefMany`] | Parent and children within one table. |
//!
//! ## Loading
//!
//! Every wrapper has `load()`, and most also have `load_with(|q| ..)` to add
//! ordering, paging or extra filters to the relation's own query. That is
//! per-model — lazy loading in a loop is N+1. Eager loading
//! (`User::query().with("posts.comments")`) resolves each level for all parents
//! at once instead; see [`EagerQueryBuilder`].
//!
//! ## Cross-cutting behaviour worth knowing
//!
//! - **Serde destroys the wrappers' runtime state.** Only the cached payload
//!   survives a round trip; the keys and connection that make a relation
//!   loadable do not. A model rebuilt from JSON has dead relations until
//!   [`__rebuild_relations`](crate::internal::InternalModel::__rebuild_relations)
//!   re-derives them from the fresh column values, which is what TideORM's own
//!   JSON paths do. Any new such path must call it too.
//! - **`load()` prefers the database.** Every wrapper that keeps a cache —
//!   [`HasOne`], [`HasMany`], [`BelongsTo`], [`HasManyThrough`], [`MorphOne`],
//!   [`MorphMany`] and the self-referencing wrappers — queries whenever a
//!   connection is reachable and serves its cache only without one, so a
//!   deserialized payload cannot pass itself off as database state. Read an
//!   eager-loaded value with `get_cached()`. [`MorphTo`] keeps no cache.
//! - **Eager loading respects soft deletes**, applying the *related* model's
//!   scope, and batches nested levels rather than recursing per parent.
//! - **[`MorphTo`], [`SelfRef`] and [`SelfRefMany`] have no eager path.**
//!   Requesting one with `.with(..)` is an error naming the limitation, not a
//!   silent empty result.

mod direct;
mod eager;
mod helpers;
mod many_to_many;
mod polymorphic;
mod self_referencing;
mod shape;
mod state;

pub use direct::{BelongsTo, HasMany, HasOne};
// `EagerLoadModel` is exported from this module and from nowhere else on
// purpose: it is `#[doc(hidden)]` machinery that macro-generated code names
// through the fully qualified `::tideorm::relations::EagerLoadModel` path, both
// to implement `__eager_load`. It is
// deliberately absent from the crate root and the prelude — see the matching
// note in `lib.rs` — so do not "restore" it there for symmetry with the other
// relation exports.
pub use eager::{
    EagerLoadModel, EagerQueryBuilder, EagerRelation, Relation, RelationPath, RelationTree,
    load_missing, load_relations,
};

#[cfg(feature = "fulltext")]
pub(crate) use helpers::soft_delete_clause;
pub use many_to_many::HasManyThrough;
pub use polymorphic::{MorphMany, MorphOne, MorphTo};
pub use self_referencing::{SelfRef, SelfRefMany};
#[doc(hidden)]
pub use shape::RelationShape;
#[cfg(feature = "entity-manager")]
pub(crate) use state::RelationState;

#[doc(hidden)]
pub use eager::keys::{__eager_keyed_many, __eager_keyed_one, __eager_through};
#[doc(hidden)]
pub use eager::{__eager_load_nested_many, __eager_load_nested_one};

#[cfg(test)]
#[path = "../../tests/unit/relations_tests.rs"]
mod tests;
