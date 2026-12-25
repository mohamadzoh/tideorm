//! Callbacks and Hooks for Model Lifecycle Events
//!
//! This module defines the lifecycle hooks around validation, writes, and
//! deletes.
//!
//! If a save or delete is failing before SQL execution, check the relevant
//! `before_*` callback first. Returning `Err` from a callback stops the write
//! path immediately.
//!
//! ## Available Callbacks
//!
//! - `before_save` - Called before both create and update
//! - `after_save` - Called after both create and update
//! - `before_create` - Called before inserting a new record
//! - `after_create` - Called after inserting a new record
//! - `before_update` - Called before updating an existing record
//! - `after_update` - Called after updating an existing record
//! - `before_delete` - Called before deleting a record
//! - `after_delete` - Called after deleting a record
//! - `before_validation` - Called before validation runs
//! - `after_validation` - Called after validation passes
//!
//! Implement `Callbacks` on your model type and override only the hooks you
//! actually need.
//! [`without_callbacks`] runs writes with every hook silenced, and
//! [`after_commit`] defers work until the enclosing transaction commits.

use crate::error::Result;

/// Trait for model lifecycle callbacks
///
/// Implement this trait on your model to hook into lifecycle events.
/// All methods have default no-op implementations, so you only need
/// to override the ones you care about.
///
/// # Callback Order
///
/// For `save()` on a new model:
/// 1. `before_validation`
/// 2. `Validate::validate()`
/// 3. `after_validation`
/// 4. `before_save`
/// 5. `before_create`
/// 6. (actual INSERT)
/// 7. `after_create`
/// 8. `after_save`
///
/// For `save()` on an existing model, or `update()`:
/// 1. `before_validation`
/// 2. `Validate::validate()`
/// 3. `after_validation`
/// 4. `before_save`
/// 5. `before_update`
/// 6. (actual UPDATE)
/// 7. `after_update`
/// 8. `after_save`
///
/// For `delete()`:
/// 1. `before_delete`
/// 2. (actual DELETE)
/// 3. `after_delete`
///
/// # Stopping the Chain
///
/// If any `before_*` callback returns `Err`, the operation is aborted
/// and the error is returned to the caller.
///
/// # After the Write
///
/// Callbacks are synchronous: they cannot query the database. An `after_*`
/// callback runs once the statement has run, so an `Err` it returns reaches
/// the caller but does not undo the write; to make the two succeed or fail
/// together, run the call inside
/// [`Database::transaction`](crate::Database::transaction) and let the error
/// roll it back. Work that needs the database, such as creating related
/// records, belongs after the call returns.
pub trait Callbacks: Sized {
    /// Called before validation runs
    ///
    /// Use this to prepare data for validation.
    fn before_validation(&mut self) -> Result<()> {
        Ok(())
    }

    /// Called after validation passes
    ///
    /// Use this to perform actions that depend on valid data.
    fn after_validation(&self) -> Result<()> {
        Ok(())
    }

    /// Called before both create and update operations, after validation
    ///
    /// Use this for common pre-save logic such as normalizing data. What it
    /// changes is not validated, and a managed `created_at`/`updated_at` is
    /// stamped after it, replacing any value it sets there.
    fn before_save(&mut self) -> Result<()> {
        Ok(())
    }

    /// Called after both create and update operations complete
    ///
    /// Use this for synchronous follow-ups like recording a metric or
    /// queueing a notification; see [After the Write](Self#after-the-write).
    fn after_save(&self) -> Result<()> {
        Ok(())
    }

    /// Called before inserting a new record
    ///
    /// Use this for create-specific logic like generating UUIDs
    /// or setting default values.
    fn before_create(&mut self) -> Result<()> {
        Ok(())
    }

    /// Called after inserting a new record
    ///
    /// Use this for synchronous follow-ups like queueing a welcome email.
    /// It cannot query, so create related records after `create()` returns;
    /// see [After the Write](Self#after-the-write).
    fn after_create(&self) -> Result<()> {
        Ok(())
    }

    /// Called before updating an existing record
    ///
    /// Use this for update-specific logic like tracking changes
    /// or incrementing version numbers.
    fn before_update(&mut self) -> Result<()> {
        Ok(())
    }

    /// Called after updating an existing record
    ///
    /// Use this for synchronous follow-ups like audit logging or cache
    /// invalidation; see [After the Write](Self#after-the-write).
    fn after_update(&self) -> Result<()> {
        Ok(())
    }

    /// Called before deleting a record
    ///
    /// Use this to prevent deletion or clean up related data.
    fn before_delete(&self) -> Result<()> {
        Ok(())
    }

    /// Called after deleting a record
    ///
    /// Use this for post-delete cleanup like removing files
    /// or updating statistics. It runs only when a row was deleted: a
    /// `delete()` that matched none returns `0` without calling it.
    fn after_delete(&self) -> Result<()> {
        Ok(())
    }
}

thread_local! {
    /// How many [`without_callbacks`] scopes the current poll is inside.
    static SILENCED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether the current poll runs inside [`without_callbacks`].
fn silenced() -> bool {
    SILENCED.with(|depth| depth.get() > 0)
}

/// One [`without_callbacks`] scope, closed when it drops.
struct Silence;

impl Silence {
    fn enter() -> Self {
        SILENCED.with(|depth| depth.set(depth.get() + 1));
        Self
    }
}

impl Drop for Silence {
    fn drop(&mut self) {
        SILENCED.with(|depth| depth.set(depth.get() - 1));
    }
}

/// Run `future` with every model callback silenced: the writes it awaits
/// run no `before_*` or `after_*` hook, as a backfill or an import that
/// should not send the emails an `after_create` sends. Validation still
/// runs. The scope covers what `future` awaits, on whatever thread runs it,
/// and not a task it spawns.
///
/// Run this example with the `sqlite` feature.
///
/// ```
/// # #[cfg(feature = "sqlite")]
/// # {
/// use tideorm::prelude::*;
/// # #[tideorm::model(table = "users")]
/// # struct User { #[tideorm(primary_key, auto_increment)] id: i64, name: String }
/// impl Callbacks for User {
///     fn before_save(&mut self) -> tideorm::Result<()> {
///         self.name = self.name.to_uppercase();
///         Ok(())
///     }
/// }
/// # tokio::runtime::Runtime::new().unwrap().block_on(async {
/// # TideConfig::init().database("sqlite::memory:").max_connections(1).models::<(User,)>().sync(true).connect().await?;
/// let loud = User::create(User { id: 0, name: "ada".into() }).await?;
/// assert_eq!(loud.name, "ADA");
/// let quiet = without_callbacks(User::create(User { id: 0, name: "grace".into() })).await?;
/// assert_eq!(quiet.name, "grace");
/// # Ok::<(), tideorm::Error>(())
/// # }).unwrap();
/// # }
/// ```
pub fn without_callbacks<F: Future>(future: F) -> impl Future<Output = F::Output> {
    crate::internal::per_poll(future, Silence::enter)
}

/// Run `hook` once the transaction the calling code's statements run in
/// commits, or at once when they run in none (a pool's `db.scope()`, even
/// inside another database's transaction): the place for work that must not happen for a
/// write that rolls back, such as sending an email or queueing a job from
/// an `after_create` callback.
///
/// Inside a savepoint the hook waits for the outermost transaction: a
/// savepoint's commit hands it on, and a rollback, of the savepoint or of
/// any transaction around it, drops it unrun. Hooks run in the order they
/// were queued, after the commit and in the code that awaited it; a hook
/// that panics unwinds through that call once the rest have run, after
/// the data is committed. A commit that fails, or is cancelled before it reports,
/// runs none. Work a hook should await belongs in a task it spawns.
///
/// Run this example with the `sqlite` feature.
///
/// ```
/// # #[cfg(feature = "sqlite")]
/// # {
/// use std::sync::{Arc, Mutex};
/// use tideorm::prelude::*;
/// # #[tideorm::model(table = "users")]
/// # struct User { #[tideorm(primary_key, auto_increment)] id: i64, name: String }
/// # tokio::runtime::Runtime::new().unwrap().block_on(async {
/// # TideConfig::init().database("sqlite::memory:").max_connections(1).models::<(User,)>().sync(true).connect().await?;
/// let sent = Arc::new(Mutex::new(Vec::new()));
/// let outbox = sent.clone();
/// require_db()?.transaction(async |_| {
///     let user = User::create(User { id: 0, name: "Ada".into() }).await?;
///     after_commit(move || outbox.lock().unwrap().push(user.name));
///     assert!(sent.lock().unwrap().is_empty(), "not before the commit");
///     Ok(())
/// })
/// .await?;
/// assert_eq!(*sent.lock().unwrap(), ["Ada"]);
/// # Ok::<(), tideorm::Error>(())
/// # }).unwrap();
/// # }
/// ```
pub fn after_commit(hook: impl FnOnce() + Send + 'static) {
    crate::cache::after_commit(Box::new(hook));
}

// The `*Dispatch` traits below implement autoref specialization: a bounded impl
// on `&mut T` / `&T` (requiring `T: Callbacks`) plus an unbounded no-op fallback
// on `&&mut T` / `&&T`. `Callbacks` is optional, so this is how a model that
// does not implement it still compiles.
//
// This only resolves correctly at *concrete* call sites, which is why every
// `run_*` call lives in macro-generated code where `Self` is the real model
// type. Calling them from a generic function or a blanket impl type-checks once
// with the type parameter opaque, `T: Callbacks` cannot be proven, and the no-op
// fallback is then baked in for every instantiation — silently skipping the
// hooks even for models that do implement `Callbacks`.
//
// Generic code must therefore drive writes through `Model::create`,
// `Model::update`, `Model::save`, or `Model::delete` instead of dispatching
// callbacks itself.

#[doc(hidden)]
pub trait HasCallbacksDispatch<T> {
    fn has_callbacks(self) -> bool;
}

impl<T: Callbacks> HasCallbacksDispatch<T> for &T {
    fn has_callbacks(self) -> bool {
        true
    }
}

impl<T> HasCallbacksDispatch<T> for &&T {
    fn has_callbacks(self) -> bool {
        false
    }
}

#[doc(hidden)]
pub trait AfterCreateDispatch<T> {
    fn run_after_create(self) -> Result<()>;
}

impl<T: Callbacks> AfterCreateDispatch<T> for &T {
    fn run_after_create(self) -> Result<()> {
        if silenced() {
            return Ok(());
        }
        self.after_create()?;
        self.after_save()
    }
}

impl<T> AfterCreateDispatch<T> for &&T {
    fn run_after_create(self) -> Result<()> {
        Ok(())
    }
}

#[doc(hidden)]
pub trait BeforeValidationDispatch<T> {
    fn run_before_validation(self) -> Result<()>;
}

impl<T: Callbacks> BeforeValidationDispatch<T> for &mut T {
    fn run_before_validation(self) -> Result<()> {
        if silenced() {
            return Ok(());
        }
        self.before_validation()
    }
}

impl<T> BeforeValidationDispatch<T> for &&mut T {
    fn run_before_validation(self) -> Result<()> {
        Ok(())
    }
}

#[doc(hidden)]
pub trait AfterValidationDispatch<T> {
    fn run_after_validation(self) -> Result<()>;
}

impl<T: Callbacks> AfterValidationDispatch<T> for &T {
    fn run_after_validation(self) -> Result<()> {
        if silenced() {
            return Ok(());
        }
        self.after_validation()
    }
}

impl<T> AfterValidationDispatch<T> for &&T {
    fn run_after_validation(self) -> Result<()> {
        Ok(())
    }
}

#[doc(hidden)]
pub trait BeforeSaveDispatch<T> {
    fn run_before_save(self) -> Result<()>;
}

impl<T: Callbacks> BeforeSaveDispatch<T> for &mut T {
    fn run_before_save(self) -> Result<()> {
        if silenced() {
            return Ok(());
        }
        self.before_save()
    }
}

impl<T> BeforeSaveDispatch<T> for &&mut T {
    fn run_before_save(self) -> Result<()> {
        Ok(())
    }
}

#[doc(hidden)]
pub trait BeforeCreateOnlyDispatch<T> {
    fn run_before_create_only(self) -> Result<()>;
}

impl<T: Callbacks> BeforeCreateOnlyDispatch<T> for &mut T {
    fn run_before_create_only(self) -> Result<()> {
        if silenced() {
            return Ok(());
        }
        self.before_create()
    }
}

impl<T> BeforeCreateOnlyDispatch<T> for &&mut T {
    fn run_before_create_only(self) -> Result<()> {
        Ok(())
    }
}

#[doc(hidden)]
pub trait BeforeUpdateOnlyDispatch<T> {
    fn run_before_update_only(self) -> Result<()>;
}

impl<T: Callbacks> BeforeUpdateOnlyDispatch<T> for &mut T {
    fn run_before_update_only(self) -> Result<()> {
        if silenced() {
            return Ok(());
        }
        self.before_update()
    }
}

impl<T> BeforeUpdateOnlyDispatch<T> for &&mut T {
    fn run_before_update_only(self) -> Result<()> {
        Ok(())
    }
}

#[doc(hidden)]
pub trait AfterUpdateDispatch<T> {
    fn run_after_update(self) -> Result<()>;
}

impl<T: Callbacks> AfterUpdateDispatch<T> for &T {
    fn run_after_update(self) -> Result<()> {
        if silenced() {
            return Ok(());
        }
        self.after_update()?;
        self.after_save()
    }
}

impl<T> AfterUpdateDispatch<T> for &&T {
    fn run_after_update(self) -> Result<()> {
        Ok(())
    }
}

#[doc(hidden)]
pub trait BeforeDeleteDispatch<T> {
    fn run_before_delete(self) -> Result<()>;
}

impl<T: Callbacks> BeforeDeleteDispatch<T> for &T {
    fn run_before_delete(self) -> Result<()> {
        if silenced() {
            return Ok(());
        }
        self.before_delete()
    }
}

impl<T> BeforeDeleteDispatch<T> for &&T {
    fn run_before_delete(self) -> Result<()> {
        Ok(())
    }
}

#[doc(hidden)]
pub trait AfterDeleteDispatch<T> {
    fn run_after_delete(self) -> Result<()>;
}

impl<T: Callbacks> AfterDeleteDispatch<T> for &T {
    fn run_after_delete(self) -> Result<()> {
        if silenced() {
            return Ok(());
        }
        self.after_delete()
    }
}

impl<T> AfterDeleteDispatch<T> for &&T {
    fn run_after_delete(self) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
#[path = "../tests/unit/callbacks_tests.rs"]
mod tests;
