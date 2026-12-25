//! [`Sometimes`]: a request field that may be left out, apart from one sent
//! as `null`.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A field of a request body that the client may leave out: `Omitted` when
/// the key is missing, `Set` with its value when it is sent. A PATCH body
/// of `Sometimes` fields changes only what it names, and a
/// `Sometimes<Option<T>>` keeps three cases apart: left out, sent as `null`
/// (`Set(None)`), and sent with a value.
///
/// Give each such field `#[serde(default)]`, so a missing key reads as
/// `Omitted`; without it a missing key is a "missing field" error, never a
/// value. Serializing writes a `Set` value as the value itself; add
/// `#[serde(skip_serializing_if = "Sometimes::is_omitted")]` to leave an
/// `Omitted` field out, which is otherwise written as `null` and so reads
/// back as `Set(None)`.
///
/// ```
/// use tideorm::prelude::*;
///
/// #[derive(serde::Deserialize)]
/// struct UpdateUser {
///     #[serde(default)]
///     name: Sometimes<String>,
///     #[serde(default)]
///     nickname: Sometimes<Option<String>>,
/// }
///
/// let body: UpdateUser = serde_json::from_str(r#"{"nickname": null}"#).unwrap();
/// assert!(body.name.is_omitted());
/// assert_eq!(body.nickname, Sometimes::Set(None));
///
/// let mut name = "Ada".to_string();
/// body.name.apply(&mut name);
/// assert_eq!(name, "Ada");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Sometimes<T> {
    /// The field was left out.
    #[default]
    Omitted,
    /// The field was sent, with this value.
    Set(T),
}

impl<T> Sometimes<T> {
    /// Whether the field was sent.
    pub fn is_set(&self) -> bool {
        matches!(self, Self::Set(_))
    }

    /// Whether the field was left out.
    pub fn is_omitted(&self) -> bool {
        matches!(self, Self::Omitted)
    }

    /// The value sent, if any.
    pub fn into_option(self) -> Option<T> {
        match self {
            Self::Set(value) => Some(value),
            Self::Omitted => None,
        }
    }

    /// The value sent, borrowed.
    pub fn as_ref(&self) -> Sometimes<&T> {
        match self {
            Self::Set(value) => Sometimes::Set(value),
            Self::Omitted => Sometimes::Omitted,
        }
    }

    /// The value sent, passed through `f`.
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Sometimes<U> {
        match self {
            Self::Set(value) => Sometimes::Set(f(value)),
            Self::Omitted => Sometimes::Omitted,
        }
    }

    /// Write the value sent into `target`, and report whether there was one;
    /// an omitted field leaves `target` as it is.
    pub fn apply(self, target: &mut T) -> bool {
        match self {
            Self::Set(value) => {
                *target = value;
                true
            }
            Self::Omitted => false,
        }
    }

    /// Write the value sent into `target` as `U`, converted with `Into`
    /// (a `String` into an `Option<String>` field, say); an omitted field
    /// leaves `target` as it is.
    pub fn apply_into<U>(self, target: &mut U) -> bool
    where
        T: Into<U>,
    {
        self.map(Into::into).apply(target)
    }
}

impl<T> From<T> for Sometimes<T> {
    fn from(value: T) -> Self {
        Self::Set(value)
    }
}

impl<T: Serialize> Serialize for Sometimes<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Set(value) => value.serialize(serializer),
            Self::Omitted => serializer.serialize_none(),
        }
    }
}

// Read as a newtype, so a missing key without `#[serde(default)]` is a
// "missing field" error: read as `T` directly, a `Sometimes<Option<T>>`
// would take serde's missing-field `None` as a value sent, `Set(None)`.
impl<'de, T: Deserialize<'de>> Deserialize<'de> for Sometimes<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SetValue<T>(std::marker::PhantomData<T>);

        impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for SetValue<T> {
            type Value = Sometimes<T>;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a value")
            }

            fn visit_newtype_struct<D: Deserializer<'de>>(
                self,
                deserializer: D,
            ) -> Result<Self::Value, D::Error> {
                T::deserialize(deserializer).map(Sometimes::Set)
            }
        }

        deserializer.deserialize_newtype_struct("Sometimes", SetValue(std::marker::PhantomData))
    }
}
