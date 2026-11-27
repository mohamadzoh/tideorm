//! Typed relation paths: what `with()` loads, checked as it compiles.

use std::borrow::Cow;
use std::fmt;
use std::marker::PhantomData;

/// A relation of `M` reaching `R`, or a path of relations from `M` ending at
/// `R`, for [`with`](crate::relations::EagerQueryBuilder::with).
///
/// The derive gives a model with relations a `relations` constant holding one
/// for every relation `with()` loads, named as its field: `User::relations.posts`
/// is a `Relation<User, Post>`. A misspelt relation, one of another model or
/// one `with()` cannot load does not compile, where its name as a string
/// fails when the query runs.
///
/// ```
/// use tideorm::prelude::*;
/// # #[tideorm::model(table = "users")]
/// # struct User { #[tideorm(primary_key)] id: i64, #[tideorm(has_many = "Post", foreign_key = "user_id")] posts: HasMany<Post> }
/// # #[tideorm::model(table = "posts")]
/// # struct Post { #[tideorm(primary_key)] id: i64, user_id: i64, #[tideorm(has_many = "Comment", foreign_key = "post_id")] comments: HasMany<Comment> }
/// # #[tideorm::model(table = "comments")]
/// # struct Comment { #[tideorm(primary_key)] id: i64, post_id: i64 }
/// # fn main() {
/// let path = User::relations.posts.then(Post::relations.comments);
/// assert_eq!(path.path(), "posts.comments");
/// let query = User::query().with(path);
/// # }
/// ```
pub struct Relation<M, R> {
    path: Cow<'static, str>,
    models: PhantomData<fn() -> (M, R)>,
}

impl<M, R> Relation<M, R> {
    /// The relation field `name` of `M`, reaching `R`; the derive builds
    /// each one.
    #[doc(hidden)]
    pub const fn __field(name: &'static str) -> Self {
        Self {
            path: Cow::Borrowed(name),
            models: PhantomData,
        }
    }

    /// This path, continued with `next`, a relation of the model it reaches:
    /// `User::relations.posts.then(Post::relations.comments)` loads each
    /// user's posts and each post's comments, as `"posts.comments"` does.
    pub fn then<N>(self, next: Relation<R, N>) -> Relation<M, N> {
        Relation {
            path: Cow::Owned(format!("{}.{}", self.path, next.path)),
            models: PhantomData,
        }
    }

    /// The dotted path, as `with()` takes it written as a string.
    pub fn path(&self) -> &str {
        &self.path
    }
}

impl<M, R> Clone for Relation<M, R> {
    fn clone(&self) -> Self {
        Self {
            path: self.path.clone(),
            models: PhantomData,
        }
    }
}

impl<M, R> fmt::Debug for Relation<M, R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Relation").field(&self.path).finish()
    }
}

/// What [`with`](crate::relations::EagerQueryBuilder::with) loads on `M`: a
/// relation's name or dotted path, checked when the query runs, or a
/// [`Relation`] starting from `M`, checked as it compiles.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a relation `with()` can load on `{M}`",
    label = "not a relation of `{M}`",
    note = "a typed relation starts from the model it belongs to: `{M}::relations.<field>`, \
            continued with `.then(..)`"
)]
pub trait EagerRelation<M> {
    /// The relation's dotted path.
    fn eager_path(&self) -> &str;
}

impl<M> EagerRelation<M> for &str {
    fn eager_path(&self) -> &str {
        self
    }
}

impl<M> EagerRelation<M> for String {
    fn eager_path(&self) -> &str {
        self
    }
}

impl<M> EagerRelation<M> for &String {
    fn eager_path(&self) -> &str {
        self
    }
}

impl<M, R> EagerRelation<M> for Relation<M, R> {
    fn eager_path(&self) -> &str {
        &self.path
    }
}
