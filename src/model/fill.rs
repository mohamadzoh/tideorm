//! [`Fill`]: an input type that writes some of a model's fields.

/// An input that writes some of model `M`'s fields: a request body that may
/// set a user's name and email, and nothing else, whatever else the client
/// sends. Derive it with `#[derive(Fill)]` and `#[fill(model = M)]`.
///
/// The derive writes each field of the input into the model field of its
/// name (or the one `#[fill(to = field)]` names), so a field the input does
/// not declare cannot be written, and a name the model lacks does not
/// compile. A [`Sometimes`](crate::types::Sometimes) field writes only when
/// the request sent it; any other field always writes, converted with
/// `Into`. `#[fill(skip)]` leaves a field out.
///
/// ```
/// use tideorm::prelude::*;
/// # #[tideorm::model(table = "users")]
/// # struct User { #[tideorm(primary_key)] id: i64, name: String, email: String, nickname: Option<String>, admin: bool }
///
/// #[derive(serde::Deserialize, Fill)]
/// #[fill(model = User)]
/// struct UpdateProfile {
///     #[serde(default)]
///     name: Sometimes<String>,
///     #[serde(default)]
///     nickname: Sometimes<Option<String>>,
/// }
///
/// let mut user = User { id: 1, name: "Ada".into(), email: "ada@example.com".into(), nickname: None, admin: false };
/// // An `admin` key in the body is not a field of the input, so serde drops it.
/// let body: UpdateProfile = serde_json::from_str(r#"{"nickname": "countess", "admin": true}"#).unwrap();
/// body.fill(&mut user);
/// assert_eq!(user.name, "Ada");
/// assert_eq!(user.nickname.as_deref(), Some("countess"));
/// assert!(!user.admin);
/// ```
pub trait Fill<M> {
    /// Write this input's fields into `model`.
    fn fill(self, model: &mut M);

    /// `model` with this input's fields written into it.
    fn filled(self, mut model: M) -> M
    where
        Self: Sized,
    {
        self.fill(&mut model);
        model
    }
}
