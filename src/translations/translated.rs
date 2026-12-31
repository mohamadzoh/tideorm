//! A model field holding one value per language in its own JSON column.

use std::collections::BTreeMap;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::orm::sql_builder::{
    ArrayType, ColumnKind, ColumnType, Nullable, ValueType, ValueTypeErr,
};
use crate::orm::{TryGetableFromJson, Value};

/// One value per language, stored as `{"en": .., "ar": ..}` in a single JSON
/// column: a model field needs nothing but its type.
///
/// Use `Translated` (text) or `Option<Translated>` as a field of a
/// `#[tideorm::model]` struct; the column is the one a `serde_json::Value`
/// field gets. Writing a value of another type `T` needs
/// `T: Into<serde_json::Value>`, so that a write cannot fail, and reading it
/// needs `T: DeserializeOwned`; the two must agree on the JSON shape.
///
/// Any language code is accepted. To restrict them, check a request's codes
/// against your configured languages before setting them.
///
/// ```
/// use tideorm::translations::Translated;
///
/// let mut title = Translated::from([("en", "Shoes"), ("ar", "أحذية")]);
/// title.set("fr", "Chaussures");
/// assert_eq!(title.get("fr").map(String::as_str), Some("Chaussures"));
/// assert_eq!(title.len(), 3);
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Translated<T = String> {
    values: BTreeMap<String, T>,
}

impl<T> Translated<T> {
    /// No languages yet.
    ///
    /// ```
    /// # use tideorm::translations::Translated;
    /// assert!(Translated::<String>::new().is_empty());
    /// ```
    pub fn new() -> Self {
        Self {
            values: BTreeMap::new(),
        }
    }

    /// The value in exactly `language`.
    ///
    /// ```
    /// # use tideorm::translations::Translated;
    /// let title = Translated::from([("en", "Shoes")]);
    /// assert!(title.get("ar").is_none());
    /// ```
    pub fn get(&self, language: &str) -> Option<&T> {
        self.values.get(language)
    }

    /// The value in `language`, or else in the configured
    /// `TideConfig::fallback_language`.
    ///
    /// ```
    /// # use tideorm::translations::Translated;
    /// let title = Translated::from([("en", "Shoes")]);
    /// assert_eq!(title.get_or_fallback("de").map(String::as_str), Some("Shoes"));
    /// ```
    pub fn get_or_fallback(&self, language: &str) -> Option<&T> {
        self.get(language)
            .or_else(|| self.get(&crate::config::Config::get_fallback_language()))
    }

    /// Set the value in `language`, replacing any it had.
    ///
    /// ```
    /// # use tideorm::translations::Translated;
    /// let mut title = Translated::<String>::new();
    /// title.set("en", "Shoes");
    /// ```
    pub fn set(&mut self, language: impl Into<String>, value: impl Into<T>) {
        self.values.insert(language.into(), value.into());
    }

    /// Remove and return the value in `language`.
    ///
    /// ```
    /// # use tideorm::translations::Translated;
    /// let mut title = Translated::from([("en", "Shoes")]);
    /// assert_eq!(title.remove("en"), Some("Shoes".to_string()));
    /// ```
    pub fn remove(&mut self, language: &str) -> Option<T> {
        self.values.remove(language)
    }

    /// The languages that have a value, in order of their codes.
    ///
    /// ```
    /// # use tideorm::translations::Translated;
    /// let title = Translated::from([("fr", "Chaussures"), ("en", "Shoes")]);
    /// assert!(title.languages().eq(["en", "fr"]));
    /// ```
    pub fn languages(&self) -> impl Iterator<Item = &str> {
        self.values.keys().map(String::as_str)
    }

    /// Each language and its value, in order of the language codes.
    ///
    /// ```
    /// # use tideorm::translations::Translated;
    /// for (language, text) in Translated::from([("en", "Shoes")]).iter() {
    ///     println!("{language}: {text}");
    /// }
    /// ```
    pub fn iter(&self) -> impl Iterator<Item = (&str, &T)> {
        self.values
            .iter()
            .map(|(language, value)| (language.as_str(), value))
    }

    /// Whether no language has a value.
    ///
    /// ```
    /// # use tideorm::translations::Translated;
    /// assert!(Translated::<String>::new().is_empty());
    /// ```
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// How many languages have a value.
    ///
    /// ```
    /// # use tideorm::translations::Translated;
    /// assert_eq!(Translated::from([("en", "Shoes")]).len(), 1);
    /// ```
    pub fn len(&self) -> usize {
        self.values.len()
    }
}

impl<T> Default for Translated<T> {
    fn default() -> Self {
        Self::new()
    }
}

// Text only: a generic `T` would leave `Translated::from([("en", "x")])` with
// no way to infer it.
impl<K: Into<String>, V: Into<String>, const N: usize> From<[(K, V); N]> for Translated<String> {
    fn from(entries: [(K, V); N]) -> Self {
        entries.into_iter().collect()
    }
}

impl<K: Into<String>, V: Into<T>, T> FromIterator<(K, V)> for Translated<T> {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(entries: I) -> Self {
        Self {
            values: entries
                .into_iter()
                .map(|(language, value)| (language.into(), value.into()))
                .collect(),
        }
    }
}

// Not through `Serialize`, which can fail: a failed value could only be
// written as NULL, erasing what the column held.
impl<T: Into<serde_json::Value>> From<Translated<T>> for Value {
    fn from(translated: Translated<T>) -> Self {
        let document = translated
            .values
            .into_iter()
            .map(|(language, value)| (language, value.into()))
            .collect();
        Value::Json(Some(Box::new(serde_json::Value::Object(document))))
    }
}

impl<T> Nullable for Translated<T> {
    fn null() -> Value {
        Value::Json(None)
    }
}

impl<T: DeserializeOwned + Into<serde_json::Value>> ValueType for Translated<T> {
    fn try_from(value: Value) -> Result<Self, ValueTypeErr> {
        match value {
            Value::Json(Some(document)) => {
                serde_json::from_value(*document).map_err(|_| ValueTypeErr)
            }
            _ => Err(ValueTypeErr),
        }
    }

    fn type_name() -> String {
        "Translated".to_owned()
    }

    fn array_type() -> ArrayType {
        ArrayType::Json
    }

    fn column_type() -> ColumnType {
        ColumnType::JsonBinary
    }

    const COLUMN_KIND: ColumnKind = ColumnKind::Json;
}

// Gives the row decoding, whose errors name the column.
impl<T: DeserializeOwned> TryGetableFromJson for Translated<T> {}

#[cfg(test)]
#[path = "../../tests/unit/translated_field_tests.rs"]
mod tests;
