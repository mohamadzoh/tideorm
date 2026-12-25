use tideorm::HasOne;

#[tideorm::model(table = "posts")]
struct Post {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    user_id: i64,
    published_at: String,
}

#[tideorm::model(table = "users")]
struct User {
    #[tideorm(primary_key, auto_increment)]
    id: i64,

    #[tideorm(has_one = "Post", foreign_key = "user_id", latest = "publshed_at")]
    latest_post: HasOne<Post>,
}

fn main() {}
