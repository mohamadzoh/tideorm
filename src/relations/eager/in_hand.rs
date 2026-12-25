//! Eager loading onto models already read: [`load_relations`] and
//! [`load_missing`].

use super::{EagerLoadModel, EagerRelation, RelationPath, RelationTree};
use crate::error::Result;

/// The tree of `relations`, and the paths it holds by root, in order.
fn tree_of<M>(
    relations: impl IntoIterator<Item = impl EagerRelation<M>>,
) -> (RelationTree, Vec<(String, Vec<RelationPath>)>) {
    let mut tree = RelationTree::new();
    let mut by_root: Vec<(String, Vec<RelationPath>)> = Vec::new();
    for relation in relations {
        let path = RelationPath::eager(relation.eager_path());
        tree.add_path(&path);
        let root = path.root().to_owned();
        match by_root.iter_mut().find(|(known, _)| *known == root) {
            Some((_, paths)) => paths.push(path),
            None => by_root.push((root, vec![path])),
        }
    }
    (tree, by_root)
}

/// Refuse relations `M` does not declare, or more or deeper than the
/// project rules allow, as `with()` refuses them.
fn ensure_allowed<M: EagerLoadModel>(tree: &RelationTree) -> Result<()> {
    M::__validate_relations(tree)?;
    crate::rules::ensure_eager_load_allowed::<M>(tree.depth(), tree.relations())
}

/// Load `relations` onto models already read, as `with()` would have loaded
/// them: one query per relation and level for all of `models` at once, the
/// rows set in each model's wrapper, where `get_cached()` reads them. A
/// relation already loaded is read again.
///
/// Run this example with the `sqlite` feature.
///
/// ```
/// use tideorm::prelude::*;
/// # #[tideorm::model(table = "users")]
/// # struct User { #[tideorm(primary_key)] id: i64, #[tideorm(has_many = "Post", foreign_key = "user_id")] posts: HasMany<Post> }
/// # #[tideorm::model(table = "posts")]
/// # struct Post { #[tideorm(primary_key)] id: i64, user_id: i64 }
/// # fn main() {
/// # #[cfg(feature = "sqlite")]
/// # tokio::runtime::Runtime::new().unwrap().block_on(async {
/// # TideConfig::init().database("sqlite::memory:").max_connections(1).models::<(User, Post)>().sync(true).connect().await?;
/// # Database::execute("INSERT INTO users (id) VALUES (1), (2)").await?;
/// # Database::execute("INSERT INTO posts (id, user_id) VALUES (1, 1), (2, 1)").await?;
/// let mut users = User::query().order_asc(User::ID).get().await?;
/// load_relations(&mut users, [User::POSTS]).await?;
/// assert_eq!(users[0].posts.get_cached().map(<[Post]>::len), Some(2));
/// assert_eq!(users[1].posts.get_cached().map(<[Post]>::len), Some(0));
/// # Ok::<(), tideorm::Error>(())
/// # }).unwrap();
/// # }
/// ```
pub async fn load_relations<M: EagerLoadModel>(
    models: &mut [M],
    relations: impl IntoIterator<Item = impl EagerRelation<M>>,
) -> Result<()> {
    let (tree, _) = tree_of(relations);
    ensure_allowed::<M>(&tree)?;
    if models.is_empty() || tree.is_empty() {
        return Ok(());
    }
    M::__eager_load(models, &tree).await
}

/// [`load_relations`] for the models whose relation has not loaded yet: a
/// model that already holds a relation, from `with()`, an earlier load or
/// rows set on it, keeps them, and a relation every model holds runs no
/// query. Whether a relation has loaded is read at its root, so
/// `"posts.comments"` loads both levels for the models without posts, and
/// nothing for the others.
///
/// Run this example with the `sqlite` feature.
///
/// ```
/// use tideorm::prelude::*;
/// # #[tideorm::model(table = "users")]
/// # struct User { #[tideorm(primary_key)] id: i64, #[tideorm(has_many = "Post", foreign_key = "user_id")] posts: HasMany<Post> }
/// # #[tideorm::model(table = "posts")]
/// # struct Post { #[tideorm(primary_key)] id: i64, user_id: i64 }
/// # fn main() {
/// # #[cfg(feature = "sqlite")]
/// # tokio::runtime::Runtime::new().unwrap().block_on(async {
/// # TideConfig::init().database("sqlite::memory:").max_connections(1).models::<(User, Post)>().sync(true).connect().await?;
/// # Database::execute("INSERT INTO users (id) VALUES (1), (2)").await?;
/// # Database::execute("INSERT INTO posts (id, user_id) VALUES (1, 1), (2, 2)").await?;
/// let mut users = User::query().where_eq(User::ID, 1).with(User::POSTS).get().await?;
/// users.extend(User::query().where_eq(User::ID, 2).get().await?);
/// // A post written since then: the user who holds posts keeps the ones read.
/// Database::execute("INSERT INTO posts (id, user_id) VALUES (3, 1)").await?;
/// load_missing(&mut users, [User::POSTS]).await?;
/// assert_eq!(users[0].posts.get_cached().map(<[Post]>::len), Some(1), "kept");
/// assert_eq!(users[1].posts.get_cached().map(<[Post]>::len), Some(1), "loaded");
/// # Ok::<(), tideorm::Error>(())
/// # }).unwrap();
/// # }
/// ```
pub async fn load_missing<M: EagerLoadModel>(
    models: &mut [M],
    relations: impl IntoIterator<Item = impl EagerRelation<M>>,
) -> Result<()> {
    let (tree, by_root) = tree_of(relations);
    ensure_allowed::<M>(&tree)?;
    for (root, paths) in by_root {
        let missing: Vec<usize> = models
            .iter()
            .enumerate()
            .filter(|(_, model)| model.__relation_is_loaded(&root) != Some(true))
            .map(|(index, _)| index)
            .collect();
        if missing.is_empty() {
            continue;
        }
        let mut subtree = RelationTree::new();
        for path in &paths {
            subtree.add_path(path);
        }
        let mut loading: Vec<M> = missing.iter().map(|&index| models[index].clone()).collect();
        M::__eager_load(&mut loading, &subtree).await?;
        for (index, model) in missing.into_iter().zip(loading) {
            models[index] = model;
        }
    }
    Ok(())
}
