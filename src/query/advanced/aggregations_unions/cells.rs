//! One aggregate result row, decoded cell by cell as the target type asks:
//! numeric text as a number only where a number is asked for, so a
//! `Decimal` next to an `i64` in one row still reads its exact text.

use serde::de::value::SeqDeserializer;
use serde::de::{Deserializer, IntoDeserializer, Visitor};
use serde_json::Value;

use super::number_from_text;

/// An aggregate result row: a sequence of [`Cell`]s, or `None` read as
/// `Some` so an `Option<(..)>` target reads the row too.
pub(super) struct Row<I>(pub(super) I);

impl<'de, 'a, I: Iterator<Item = Cell<'a>>> Deserializer<'de> for Row<I> {
    type Error = serde_json::Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        SeqDeserializer::new(self.0).deserialize_any(visitor)
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_some(self)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        visitor.visit_newtype_struct(self)
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf
        unit unit_struct seq tuple tuple_struct map struct enum identifier ignored_any
    }
}

/// A cell of an aggregate result row.
pub(super) struct Cell<'a> {
    /// The value the database returned.
    pub(super) raw: Value,
    /// Whether numeric text may read as the number it spells: not for a text
    /// column's value, which is text even when it spells a number.
    pub(super) numbers: bool,
    /// Whether a target that takes any value (`serde_json::Number`, an
    /// untagged enum) reads numeric text as a number too: not at first, as
    /// a `Decimal` takes any value and reads text exactly.
    pub(super) any_as_number: bool,
    /// The value as the model column it was read off writes it (an enum's
    /// stored `string_value` as its variant), for a boolean or an enum.
    pub(super) document: &'a dyn Fn(&Value) -> Option<Value>,
}

impl Cell<'_> {
    fn number(self) -> Value {
        match self.numbers.then(|| number_from_text(&self.raw)).flatten() {
            Some(number) => number,
            None => self.raw,
        }
    }

    /// [`number`](Self::number) for a target that takes any value: numeric text
    /// a float would round stays text, so a `Decimal` read beside such a
    /// target keeps every digit.
    fn exact_number(self) -> Value {
        let number = self.numbers.then(|| number_from_text(&self.raw)).flatten();
        match (number, self.raw.as_str()) {
            (Some(number), Some(text)) if spells(&number, text) => number,
            _ => self.raw,
        }
    }

    fn document(self) -> Value {
        (self.document)(&self.raw).unwrap_or(self.raw)
    }
}

/// Whether `number` is the decimal value `text` spells: `3.5` for `3.50`, but
/// not a float's nearest value for digits it cannot hold.
fn spells(number: &Value, text: &str) -> bool {
    use std::str::FromStr;
    let decimal = |text: &str| rust_decimal::Decimal::from_str(text.trim()).ok();
    number.is_i64()
        || number.is_u64()
        || decimal(text).is_some_and(|exact| decimal(&number.to_string()) == Some(exact))
}

macro_rules! read_number {
    ($($method:ident)*) => {$(
        fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
            self.number().$method(visitor)
        }
    )*};
}

impl<'de> Deserializer<'de> for Cell<'_> {
    type Error = serde_json::Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        if self.any_as_number {
            self.exact_number().deserialize_any(visitor)
        } else {
            self.raw.deserialize_any(visitor)
        }
    }

    read_number!(
        deserialize_i8 deserialize_i16 deserialize_i32 deserialize_i64 deserialize_i128
        deserialize_u8 deserialize_u16 deserialize_u32 deserialize_u64 deserialize_u128
        deserialize_f32 deserialize_f64
    );

    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.raw.deserialize_str(visitor)
    }

    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.raw.deserialize_string(visitor)
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.document().deserialize_bool(visitor)
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        if self.raw.is_null() {
            visitor.visit_none()
        } else {
            visitor.visit_some(self)
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        self.document().deserialize_enum(name, variants, visitor)
    }

    serde::forward_to_deserialize_any! {
        char bytes byte_buf unit unit_struct seq tuple tuple_struct map struct
        identifier ignored_any
    }
}

impl<'de, 'a> IntoDeserializer<'de, serde_json::Error> for Cell<'a> {
    type Deserializer = Self;

    fn into_deserializer(self) -> Self {
        self
    }
}
