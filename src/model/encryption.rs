use serde::{Serialize, de::DeserializeOwned};

use crate::error::{Error, Result};
use crate::types::encrypted;

use super::{ModelMeta, UpdateValue};

/// The payload sealing `value`'s JSON, or `None` (NULL) for a `null`
/// document.
pub(crate) fn encrypt_model_field<T: Serialize>(
    value: &T,
    table_name: &str,
    field_name: &str,
    column_name: &str,
) -> Result<Option<String>> {
    // Straight to text: a `serde_json::Value` in between would copy the field.
    let plaintext = serde_json::to_vec(value).map_err(|error| {
        Error::conversion(format!(
            "Failed to serialize encrypted field '{}' before write: {}",
            encrypted_field_label(field_name, column_name),
            error
        ))
    })?;
    if plaintext == b"null" {
        return Ok(None);
    }
    seal(&plaintext, table_name, field_name, column_name).map(Some)
}

/// The field a column's text `stored` decrypts into; `None` for NULL when
/// the field cannot hold `null`.
pub(crate) fn decrypt_model_field<T: DeserializeOwned>(
    stored: Option<String>,
    table_name: &str,
    field_name: &str,
    column_name: &str,
) -> Result<Option<T>> {
    let Some(text) = stored else {
        return Ok(serde_json::from_value(serde_json::Value::Null).ok());
    };
    let decrypted = decrypt_text(&text, table_name, field_name, column_name)?;
    serde_json::from_value(decrypted)
        .map(Some)
        // Not serde's message, which quotes the plaintext: errors travel to logs.
        .map_err(|_| {
            Error::conversion(format!(
                "Failed to deserialize decrypted field '{}': the stored value does not fit {}",
                encrypted_field_label(field_name, column_name),
                std::any::type_name::<T>()
            ))
        })
}

/// A JSON row's encrypted value: a string decrypted into the document it
/// seals, `null` as itself.
pub(crate) fn decrypt_json_value(
    value: serde_json::Value,
    table_name: &str,
    field_name: &str,
    column_name: &str,
) -> Result<serde_json::Value> {
    match value {
        serde_json::Value::Null => Ok(value),
        serde_json::Value::String(text) => decrypt_text(&text, table_name, field_name, column_name),
        _ => Err(Error::configuration(format!(
            "Encrypted field '{}' must load from a string or null database column",
            encrypted_field_label(field_name, column_name)
        ))),
    }
}

/// The document a stored payload seals; plaintext is refused.
fn decrypt_text(
    text: &str,
    table_name: &str,
    field_name: &str,
    column_name: &str,
) -> Result<serde_json::Value> {
    if !encrypted::is_encrypted_json_value(text) {
        return Err(Error::conversion(format!(
            "Encrypted field '{}' loaded plaintext data; expected a TideORM encrypted payload or null",
            encrypted_field_label(field_name, column_name)
        )));
    }
    encrypted::decrypt_json_value_for_attribute(text, table_name, column_name)
        .map_err(|error| annotate_crypto_error(error, "decrypt", field_name, column_name))
}

fn seal(plaintext: &[u8], table_name: &str, field_name: &str, column_name: &str) -> Result<String> {
    encrypted::encrypt_json_for_attribute(plaintext, table_name, column_name)
        .map_err(|error| annotate_crypto_error(error, "encrypt", field_name, column_name))
}

pub(crate) fn prepare_batch_update_value<M: ModelMeta>(
    field_or_column: &str,
    value: UpdateValue,
) -> Result<UpdateValue> {
    // A name is the column it names, as the update writes it: one field's
    // name that is another field's column names that column.
    let Some(super::EncryptedColumn {
        field: field_name,
        column: column_name,
        ..
    }) = super::__encrypted_column::<M>(field_or_column)
    else {
        return Ok(value);
    };

    let encrypt = |value| encrypt_batch_value::<M>(value, field_name, column_name);
    let operation = match value {
        UpdateValue::Value(value) => return Ok(UpdateValue::Value(encrypt(value)?)),
        UpdateValue::Coalesce(value) => return Ok(UpdateValue::Coalesce(encrypt(value)?)),
        UpdateValue::UnsafeRaw(_) => "trusted raw SQL",
        UpdateValue::Expression(_) => "set_from",
        UpdateValue::Increment(_) => "increment",
        UpdateValue::Decrement(_) => "decrement",
        UpdateValue::Multiply(_) => "multiply",
        UpdateValue::Divide(_) => "divide",
        UpdateValue::ArrayAppend(_) => "array append",
        UpdateValue::ArrayRemove(_) => "array remove",
        UpdateValue::JsonSet(_, _) => "json set",
    };
    unsupported_batch_operation(operation, field_name, column_name)
}

fn encrypt_batch_value<M: ModelMeta>(
    value: crate::DbValue,
    field_name: &str,
    column_name: &str,
) -> Result<crate::DbValue> {
    let document = crate::internal::value_document(&value);
    // Any other value would be stored, then fail every load of the row.
    if !M::__encrypted_field_holds(field_name, &document) {
        return Err(Error::query(format!(
            "Encrypted field '{}' cannot hold a JSON {}",
            encrypted_field_label(field_name, column_name),
            json_kind(&document)
        )));
    }
    if document.is_null() {
        return Ok(value);
    }
    seal(
        &serde_json::to_vec(&document)?,
        M::table_name(),
        field_name,
        column_name,
    )
    .map(crate::DbValue::from)
}

fn json_kind(value: &serde_json::Value) -> &'static str {
    match value {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "boolean",
        serde_json::Value::Number(_) => "number",
        serde_json::Value::String(_) => "string",
        serde_json::Value::Array(_) => "array",
        serde_json::Value::Object(_) => "object",
    }
}

fn unsupported_batch_operation<T>(
    operation: &str,
    field_name: &str,
    column_name: &str,
) -> Result<T> {
    Err(Error::query(format!(
        "Batch operation '{}' is not supported for encrypted field '{}'",
        operation,
        encrypted_field_label(field_name, column_name)
    )))
}

fn encrypted_field_label(field_name: &str, column_name: &str) -> String {
    if field_name == column_name {
        field_name.to_string()
    } else {
        format!("{} ({})", field_name, column_name)
    }
}

/// Name the field in a payload error while keeping its error class.
///
/// The payload helpers only produce configuration (no key), conversion (JSON)
/// and tokenization (payload or cipher) errors; anything else passes through.
fn annotate_crypto_error(
    error: Error,
    operation: &str,
    field_name: &str,
    column_name: &str,
) -> Error {
    let message = format!(
        "Failed to {} encrypted field '{}': {}",
        operation,
        encrypted_field_label(field_name, column_name),
        error
    );

    match error {
        Error::Configuration { .. } => Error::configuration(message),
        Error::Conversion { .. } => Error::conversion(message),
        Error::Tokenization { .. } => Error::tokenization(message),
        other => other,
    }
}

#[cfg(test)]
#[path = "../../tests/unit/model_encryption_tests.rs"]
mod tests;
