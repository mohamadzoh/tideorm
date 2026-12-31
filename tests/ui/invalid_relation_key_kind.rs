use tideorm::relations::{BelongsTo, HasMany, HasOne, MorphMany};

#[tideorm::model(table = "posts")]
struct Post {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    user_id: i64,
}

#[tideorm::model(table = "users")]
struct User {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    pinned_slug: String,

    #[tideorm(belongs_to = "Post", foreign_key = "pinned_slug", local_key = "slug")]
    pinned: BelongsTo<Post>,

    #[tideorm(has_many = "Post", foreign_key = "user_id", owner_key = "email")]
    posts: HasMany<Post>,

    #[tideorm(has_one = "Post", foreign_key = "user_id", morph_name = "postable")]
    first_post: HasOne<Post>,

    #[tideorm(morph_name = "imageable", foreign_key = "image_id")]
    images: MorphMany<Post>,

    // Redundant, not wrong: each names the column the relation joins on.
    #[tideorm(has_many = "Post", foreign_key = "user_id", owner_key = "id")]
    more_posts: HasMany<Post>,
}

fn main() {}
