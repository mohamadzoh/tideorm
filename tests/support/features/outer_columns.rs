//! `where_has` conditions that compare with the enclosing row, and `where_has`
//! in OR groups, on every backend.

use tideorm::migration::Schema;
use tideorm::prelude::*;

use super::super::backend;

#[tideorm::model(table = "feature_outer_chats")]
struct Chat {
    #[tideorm(primary_key)]
    id: i64,
    tenant: i64,
    owner_id: i64,
    last_read: i64,
    code: Uuid,
}

#[tideorm::model(table = "feature_outer_messages")]
struct Message {
    #[tideorm(primary_key)]
    id: i64,
    chat_id: i64,
    tenant: i64,
    seq: i64,
}

#[tideorm::model(table = "feature_outer_reactions")]
struct Reaction {
    #[tideorm(primary_key)]
    id: i64,
    message_id: i64,
    seq: i64,
}

#[tideorm::model(table = "feature_outer_owners")]
struct Owner {
    #[tideorm(primary_key)]
    id: i64,
    min_seq: i64,
}

fn unread(messages: QueryBuilder<Message>) -> QueryBuilder<Message> {
    messages
        .where_column_gt(Message::SEQ, Chat::LAST_READ)
        .where_column_eq(Message::TENANT, Chat::TENANT)
}

async fn ids(query: QueryBuilder<Chat>) -> Vec<i64> {
    query.order_asc(Chat::ID).pluck(Chat::ID).await.unwrap()
}

#[tokio::test]
async fn related_rows_compare_with_the_enclosing_row() {
    if !backend::connect().await {
        return;
    }
    let mut schema = Schema::new(backend::DATABASE_TYPE);
    for table in [
        "feature_outer_chats",
        "feature_outer_messages",
        "feature_outer_reactions",
        "feature_outer_owners",
    ] {
        schema.drop_table_if_exists(table).await.unwrap();
    }
    schema
        .create_table("feature_outer_chats", |t| {
            t.id();
            t.big_integer("tenant").not_null();
            t.big_integer("owner_id").not_null();
            t.big_integer("last_read").not_null();
            t.uuid("code").not_null();
        })
        .await
        .unwrap();
    schema
        .create_table("feature_outer_messages", |t| {
            t.id();
            t.big_integer("chat_id").not_null();
            t.big_integer("tenant").not_null();
            t.big_integer("seq").not_null();
        })
        .await
        .unwrap();
    schema
        .create_table("feature_outer_reactions", |t| {
            t.id();
            t.big_integer("message_id").not_null();
            t.big_integer("seq").not_null();
        })
        .await
        .unwrap();
    schema
        .create_table("feature_outer_owners", |t| {
            t.id();
            t.big_integer("min_seq").not_null();
        })
        .await
        .unwrap();

    let code = Uuid::new_v4();
    for (id, tenant, owner_id, last_read, code) in [
        (1, 1, 1, 10, code),
        (2, 1, 2, 0, Uuid::new_v4()),
        (3, 2, 1, 0, code),
    ] {
        Chat::create(Chat {
            id,
            tenant,
            owner_id,
            last_read,
            code,
        })
        .await
        .unwrap();
    }
    for (id, chat_id, tenant, seq) in [
        (1, 1, 1, 5),
        (2, 1, 1, 11),
        (3, 1, 1, 12),
        (4, 1, 2, 99),
        (5, 2, 1, 1),
        (6, 3, 2, 0),
    ] {
        Message::create(Message {
            id,
            chat_id,
            tenant,
            seq,
        })
        .await
        .unwrap();
    }
    for (id, message_id, seq) in [(1, 2, 20), (2, 5, 0)] {
        Reaction::create(Reaction {
            id,
            message_id,
            seq,
        })
        .await
        .unwrap();
    }
    for (id, min_seq) in [(1, 12), (2, 100)] {
        Owner::create(Owner { id, min_seq }).await.unwrap();
    }

    let has_unread = || Chat::query().where_has(Message::CHAT_ID, Chat::ID, unread);
    assert_eq!(ids(has_unread()).await, [1, 2]);

    let counted = Chat::query()
        .order_asc(Chat::ID)
        .with_count("unread", Message::CHAT_ID, Chat::ID, unread)
        .get()
        .await
        .unwrap();
    let counts: Vec<u64> = counted.iter().map(|(_, c)| c["unread"]).collect();
    assert_eq!(counts, [2, 1, 0]);

    // Two levels down, the outermost row is still in reach.
    let nested = Chat::query().where_has::<Message>(Message::CHAT_ID, Chat::ID, |messages| {
        messages.where_has::<Reaction>(Reaction::MESSAGE_ID, Message::ID, |reactions| {
            reactions
                .where_column_gt(Reaction::SEQ, Chat::LAST_READ)
                .where_column_gt(Reaction::SEQ, Message::SEQ)
        })
    });
    assert_eq!(ids(nested).await, [1]);

    // A table the enclosing query joined, and a value bound as the outer
    // column's type.
    let joined = Chat::query()
        .inner_join(
            "feature_outer_owners",
            "feature_outer_chats.owner_id",
            "feature_outer_owners.id",
        )
        .where_has::<Message>(Message::CHAT_ID, Chat::ID, |messages| {
            messages
                .where_column_gte(Message::SEQ, "feature_outer_owners.min_seq")
                .where_eq("feature_outer_chats.code", code.to_string())
        });
    assert_eq!(ids(joined).await, [1]);

    let either =
        Chat::query()
            .or_where_eq(Chat::ID, 3)
            .or_where_has(Message::CHAT_ID, Chat::ID, unread);
    assert_eq!(ids(either).await, [1, 2, 3]);
    let none_unread = Chat::query().or_where_doesnt_have(Message::CHAT_ID, Chat::ID, unread);
    assert_eq!(ids(none_unread).await, [3]);

    let first = |m: QueryBuilder<Message>| m.where_eq(Message::SEQ, 1);
    let branches = Chat::query()
        .begin_or()
        .or_where_eq(Chat::TENANT, 1)
        .and_where_has(Message::CHAT_ID, Chat::ID, first)
        .or_where_eq(Chat::TENANT, 2)
        .and_where_doesnt_have(Message::CHAT_ID, Chat::ID, unread)
        .end_or();
    assert_eq!(ids(branches).await, [2, 3]);
    let branches = Chat::query()
        .begin_or()
        .or_where_doesnt_have(Message::CHAT_ID, Chat::ID, unread)
        .or_where_has(Message::CHAT_ID, Chat::ID, first)
        .end_or();
    assert_eq!(ids(branches).await, [2, 3]);

    // An UPDATE and a DELETE correlate with their own table.
    let updated = has_unread()
        .update_all()
        .set(Chat::OWNER_ID, 9)
        .execute()
        .await
        .unwrap();
    assert_eq!(updated, 2);
    let deleted = Chat::query()
        .where_doesnt_have(Message::CHAT_ID, Chat::ID, unread)
        .delete()
        .await
        .unwrap();
    assert_eq!(deleted, 1);
    assert_eq!(ids(Chat::query()).await, [1, 2]);
}
