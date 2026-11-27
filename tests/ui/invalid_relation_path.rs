use tideorm::prelude::*;

#[tideorm::model(table = "users")]
struct User {
    #[tideorm(primary_key, auto_increment)]
    id: i64,

    #[tideorm(has_many = "Post", foreign_key = "user_id")]
    posts: HasMany<Post>,
}

#[tideorm::model(table = "posts")]
struct Post {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    user_id: i64,

    #[tideorm(belongs_to = "User", foreign_key = "user_id")]
    user: BelongsTo<User>,
}

fn main() {
    // A relation of another model.
    let _ = Post::query().with(User::relations.posts);
    // A path that does not go on from the model the first relation reaches.
    let _ = User::relations.posts.then(User::relations.posts);
    // A relation the model does not have.
    let _ = User::relations.comments;
}
