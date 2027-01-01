//! Columns named by their typed constant on every backend: an aliased column
//! of a join, `set_null()`, and a new row's column defaults.

use tideorm::migration::Schema;
use tideorm::prelude::*;

use super::super::backend;

#[tideorm::model(table = "feature_typed_brands")]
struct Brand {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    name: String,
}

#[tideorm::model(table = "feature_typed_items")]
struct Item {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    name: String,
    brand_id: i64,
}

#[derive(serde::Deserialize)]
struct Listed {
    name: String,
    brand_name: String,
}

#[tokio::test]
async fn an_aliased_column_of_a_joined_table_reads_into_its_field() {
    if !backend::connect().await {
        return;
    }
    let mut schema = Schema::new(backend::DATABASE_TYPE);
    for table in ["feature_typed_items", "feature_typed_brands"] {
        schema.drop_table_if_exists(table).await.unwrap();
    }
    schema
        .create_table("feature_typed_brands", |t| {
            t.id();
            t.string("name").not_null();
        })
        .await
        .unwrap();
    schema
        .create_table("feature_typed_items", |t| {
            t.id();
            t.string("name").not_null();
            t.big_integer("brand_id").not_null();
        })
        .await
        .unwrap();
    let brand = Brand::create(Brand {
        id: 0,
        name: "Acme".into(),
    })
    .await
    .unwrap();
    Item::create(Item {
        id: 0,
        name: "Anvil".into(),
        brand_id: brand.id,
    })
    .await
    .unwrap();

    let joined = || Item::query().join::<Brand>(JoinType::Inner, Item::BRAND_ID, Brand::ID);
    let selected = joined().select((Item::NAME, Brand::NAME.alias("brand_name")));
    let added = joined()
        .select([Item::NAME])
        .add_select(Brand::NAME.alias("brand_name"));
    for query in [selected, added] {
        let rows: Vec<Listed> = query.get_as().await.unwrap();
        let rows: Vec<_> = rows
            .iter()
            .map(|row| (row.name.as_str(), row.brand_name.as_str()))
            .collect();
        assert_eq!(rows, [("Anvil", "Acme")]);
    }
}

#[tideorm::model(table = "feature_typed_offers")]
struct Offer {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    #[tideorm(default = "'new'")]
    status: String,
    #[tideorm(default = "true")]
    active: bool,
    #[tideorm(default = "5")]
    places: i32,
    note: Option<String>,
    seats: Option<i64>,
    closed_at: Option<Timestamp>,
    details: Option<serde_json::Value>,
}

#[tokio::test]
async fn a_new_row_holds_the_defaults_and_set_null_clears_any_column() {
    if !backend::connect().await {
        return;
    }
    let mut schema = Schema::new(backend::DATABASE_TYPE);
    schema
        .drop_table_if_exists("feature_typed_offers")
        .await
        .unwrap();
    schema
        .create_table("feature_typed_offers", |t| {
            t.id();
            t.string("status").not_null().default("new");
            t.boolean("active").not_null().default(true);
            t.integer("places").not_null().default(5);
            t.string("note");
            t.big_integer("seats");
            t.timestamptz("closed_at");
            t.jsonb("details");
        })
        .await
        .unwrap();

    let offer = Offer::create(Offer {
        note: Some("first".into()),
        seats: Some(3),
        closed_at: Some(Timestamp::now()),
        details: Some(serde_json::json!({"a": 1})),
        ..Default::default()
    })
    .await
    .unwrap();
    let stored = Offer::find_or_fail(offer.id).await.unwrap();
    assert_eq!(
        (stored.status.as_str(), stored.active, stored.places),
        ("new", true, 5)
    );
    assert!(stored.closed_at.is_some() && stored.details.is_some());

    let cleared = Offer::update_all()
        .set_null(Offer::NOTE)
        .set_null(Offer::SEATS)
        .set_null("closed_at")
        .set_null(Offer::DETAILS)
        .where_eq(Offer::ID, offer.id)
        .execute()
        .await
        .unwrap();
    assert_eq!(cleared, 1);
    // `where_null` sees SQL NULL alone, not a JSON `null` document.
    let empty = Offer::query()
        .where_null(Offer::NOTE)
        .where_null(Offer::SEATS)
        .where_null(Offer::CLOSED_AT)
        .where_null(Offer::DETAILS)
        .count()
        .await
        .unwrap();
    assert_eq!(empty, 1);
}
