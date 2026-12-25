//! Input types that write some of a model's fields (`#[derive(Fill)]`), and
//! `Sometimes`, which tells a field the input left out from one it set.

use crate::fixtures::memory_database;
use tideorm::prelude::*;

#[tideorm::model(table = "fill_users")]
struct User {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    name: String,
    email: String,
    nickname: Option<String>,
    age: i64,
    admin: bool,
}

#[tideorm::model(table = "fill_teams")]
struct Team {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    name: String,
    title: String,
}

/// A body that may set a name, a nickname (to `null` too) and an age, and
/// always sets a display name, written to the model's `name` for a user and
/// to `title` for a team.
#[derive(Debug, serde::Deserialize, Fill)]
#[fill(model = User)]
struct Profile {
    #[serde(default)]
    #[fill(to = name)]
    display: Sometimes<String>,
    #[serde(default)]
    nickname: Sometimes<Option<String>>,
    #[serde(default)]
    age: Sometimes<i32>,
    #[fill(skip)]
    #[allow(dead_code)]
    captcha: Option<String>,
}

#[derive(Fill)]
#[fill(model = User)]
#[fill(model = Team)]
struct Rename {
    name: &'static str,
}

fn ada() -> User {
    User {
        id: 0,
        name: "Ada".into(),
        email: "ada@example.com".into(),
        nickname: Some("countess".into()),
        age: 36,
        admin: false,
    }
}

#[test]
fn only_the_fields_a_body_sends_are_written() {
    let body: Profile =
        serde_json::from_str(r#"{"age": 37, "admin": true, "email": "x@example.com"}"#).unwrap();
    assert!(body.display.is_omitted() && body.nickname.is_omitted() && body.age.is_set());
    let user = body.filled(ada());
    assert_eq!(
        (user.name.as_str(), user.nickname.as_deref(), user.age),
        ("Ada", Some("countess"), 37)
    );
    assert!(
        !user.admin,
        "a key the input does not declare writes nothing"
    );
    assert_eq!(user.email, "ada@example.com");

    // An explicit null is a value: it clears an optional field.
    let body: Profile =
        serde_json::from_str(r#"{"display": "Lovelace", "nickname": null, "captcha": "ok"}"#)
            .unwrap();
    let mut user = ada();
    body.fill(&mut user);
    assert_eq!((user.name.as_str(), user.nickname), ("Lovelace", None));

    // One input fills every model it names.
    let mut team = Team::default();
    Rename { name: "renamed" }.fill(&mut team);
    let user = Rename { name: "renamed" }.filled(ada());
    assert_eq!(
        (team.name.as_str(), user.name.as_str()),
        ("renamed", "renamed")
    );
}

#[test]
fn sometimes_is_a_value_or_nothing() {
    let mut target = 1;
    assert!(!Sometimes::<i32>::Omitted.apply(&mut target));
    assert!(Sometimes::Set(2).apply(&mut target));
    assert_eq!(target, 2);
    let mut wide: i64 = 0;
    assert!(Sometimes::Set(7_i32).apply_into(&mut wide));
    assert_eq!(wide, 7);
    assert_eq!(Sometimes::Set(3).map(|n| n * 2).into_option(), Some(6));
    assert_eq!(Sometimes::<i32>::default(), Sometimes::Omitted);
    assert_eq!(Sometimes::from("x").as_ref().into_option(), Some(&"x"));

    #[derive(serde::Serialize, serde::Deserialize)]
    struct Patch {
        #[serde(default, skip_serializing_if = "Sometimes::is_omitted")]
        name: Sometimes<String>,
        #[serde(default)]
        note: Sometimes<Option<String>>,
    }
    let patch: Patch = serde_json::from_str(r#"{"note": null}"#).unwrap();
    assert!(patch.name.is_omitted());
    assert_eq!(patch.note, Sometimes::Set(None));
    assert_eq!(serde_json::to_string(&patch).unwrap(), r#"{"note":null}"#);
    let patch = Patch {
        name: "Ada".to_string().into(),
        note: Sometimes::Omitted,
    };
    assert_eq!(
        serde_json::to_string(&patch).unwrap(),
        r#"{"name":"Ada","note":null}"#
    );
}

#[test]
fn a_missing_key_without_serde_default_is_an_error_not_a_null() {
    #[derive(Debug, serde::Deserialize)]
    struct Patch {
        #[allow(dead_code)]
        note: Sometimes<Option<String>>,
    }
    // Read as an `Option`, the missing key would be `Set(None)`: a NULL
    // written over the column.
    let error = serde_json::from_str::<Patch>("{}").unwrap_err();
    assert!(
        error.to_string().contains("missing field `note`"),
        "{error}"
    );
    let patch: Patch = serde_json::from_str(r#"{"note": null}"#).unwrap();
    assert_eq!(patch.note, Sometimes::Set(None));
    let patch: Patch = serde_json::from_str(r#"{"note": "hi"}"#).unwrap();
    assert_eq!(patch.note, Sometimes::Set(Some("hi".to_string())));
}

/// An input field named `model` is read off the input, not taken for the
/// model the impl writes.
#[derive(Fill)]
#[fill(model = Car)]
struct CarBody {
    model: String,
    #[fill(to = maker)]
    brand: Sometimes<String>,
}

#[tideorm::model(table = "fill_cars")]
struct Car {
    #[tideorm(primary_key, auto_increment)]
    id: i64,
    model: String,
    maker: String,
}

#[test]
fn an_input_field_named_model_fills_the_models_field() {
    let car = CarBody {
        model: "Model T".into(),
        brand: Sometimes::Set("Ford".into()),
    }
    .filled(Car::default());
    assert_eq!(
        (car.model.as_str(), car.maker.as_str()),
        ("Model T", "Ford")
    );
}

#[tokio::test]
async fn a_filled_model_updates_only_what_the_body_changed() {
    let db = memory_database(
        "CREATE TABLE fill_users(id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, \
             email TEXT NOT NULL, nickname TEXT, age INTEGER NOT NULL, admin BOOLEAN NOT NULL);
         CREATE TABLE fill_teams(id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, title TEXT NOT NULL)",
    )
    .await;
    let mut user = db.scope(User::create(ada())).await.unwrap();
    // Another writer changes the email meanwhile; the update leaves it.
    db.exec_raw("UPDATE fill_users SET email = 'new@example.com'")
        .await
        .unwrap();
    let body: Profile = serde_json::from_str(r#"{"age": 40}"#).unwrap();
    body.fill(&mut user);
    let user = db.scope(user.update()).await.unwrap();
    assert_eq!((user.age, user.email.as_str()), (40, "new@example.com"));
}
