//! The key derivation, encoding and authenticated encryption under
//! tokens and encrypted fields.

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, Generate, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};

const DERIVED_ENCRYPTION_KEY_LEN: usize = 32;
const TOKENIZATION_KDF_SALT: &[u8] = b"tideorm::xchacha20poly1305-key::v2";
#[cfg(feature = "encrypted-fields")]
const ENCRYPTED_FIELD_SCOPE_SALT_PREFIX: &[u8] = b"tideorm::xchacha20poly1305-field-key::v1::";

pub(crate) fn derive_encryption_key(key: &str) -> [u8; 32] {
    derive_key_with_salt(key.as_bytes(), TOKENIZATION_KDF_SALT)
}

#[cfg(feature = "encrypted-fields")]
pub(super) fn derive_scoped_encryption_key(
    master_key: &[u8; 32],
    table_name: &str,
    column_name: &str,
) -> [u8; 32] {
    let mut salt = Vec::with_capacity(
        ENCRYPTED_FIELD_SCOPE_SALT_PREFIX.len() + table_name.len() + column_name.len() + 1,
    );
    salt.extend_from_slice(ENCRYPTED_FIELD_SCOPE_SALT_PREFIX);
    salt.extend_from_slice(table_name.as_bytes());
    salt.push(0);
    salt.extend_from_slice(column_name.as_bytes());

    derive_key_with_salt(master_key, &salt)
}

fn derive_key_with_salt(secret: &[u8], salt: &[u8]) -> [u8; 32] {
    let params = Params::new(64 * 1024, 3, 1, Some(DERIVED_ENCRYPTION_KEY_LEN)).unwrap();
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut derived = [0u8; DERIVED_ENCRYPTION_KEY_LEN];
    argon2
        .hash_password_into(secret, salt, &mut derived)
        .unwrap();
    derived
}

/// Base64-URL safe encoding (no padding)
pub(crate) fn base64_url_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

    let mut result = String::with_capacity((data.len() * 4).div_ceil(3));
    let mut bits = 0u32;
    let mut bit_count = 0;

    for &byte in data {
        bits = (bits << 8) | (byte as u32);
        bit_count += 8;
        while bit_count >= 6 {
            bit_count -= 6;
            result.push(ALPHABET[((bits >> bit_count) & 0x3F) as usize] as char);
        }
    }

    if bit_count > 0 {
        bits <<= 6 - bit_count;
        result.push(ALPHABET[(bits & 0x3F) as usize] as char);
    }

    result
}

/// Base64-URL safe decoding
///
/// Only canonical unpadded base64url is accepted. A non-canonical spelling is
/// treated as a tampered payload and reported as `None`, because otherwise every
/// token would have several distinct spellings that all decode to the same bytes
/// and all authenticate, which breaks any caller that uses the token string as an
/// identity (cache key, rate-limit bucket, revocation list, unique index).
pub(crate) fn base64_url_decode(encoded: &str) -> Option<Vec<u8>> {
    fn char_to_value(c: char) -> Option<u8> {
        match c {
            'A'..='Z' => Some(c as u8 - b'A'),
            'a'..='z' => Some(c as u8 - b'a' + 26),
            '0'..='9' => Some(c as u8 - b'0' + 52),
            '-' => Some(62),
            '_' => Some(63),
            _ => None,
        }
    }

    // A 4k+1 length carries six leftover bits that encode no byte at all, so it
    // can never be produced by the encoder.
    if encoded.len() % 4 == 1 {
        return None;
    }

    let mut result = Vec::with_capacity(encoded.len() / 4 * 3);
    let mut bits = 0u32;
    let mut bit_count = 0u32;

    for c in encoded.chars() {
        let value = char_to_value(c)?;
        bits = (bits << 6) | (value as u32);
        bit_count += 6;
        if bit_count >= 8 {
            bit_count -= 8;
            result.push((bits >> bit_count) as u8);
        }
    }

    // The encoder zero-fills the final partial group, so any leftover bit that is
    // set means the input is a non-canonical re-spelling of the same bytes.
    if bit_count > 0 && (bits & ((1u32 << bit_count) - 1)) != 0 {
        return None;
    }

    Some(result)
}

const NONCE_LEN: usize = 24;

/// Seal `plaintext` with XChaCha20-Poly1305 under `key` and a fresh random
/// nonce, returning `nonce || ciphertext`.
pub(crate) fn seal(key: &[u8; 32], plaintext: &[u8], aad: &[u8]) -> Option<Vec<u8>> {
    let nonce = XNonce::generate();
    let ciphertext = XChaCha20Poly1305::new(key.into())
        .encrypt(
            &nonce,
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .ok()?;

    let mut sealed = Vec::with_capacity(NONCE_LEN + ciphertext.len());
    sealed.extend_from_slice(&nonce);
    sealed.extend_from_slice(&ciphertext);
    Some(sealed)
}

/// Open a payload produced by [`seal`]. `None` means it is truncated or does
/// not authenticate under `key` and `aad`.
pub(crate) fn open(key: &[u8; 32], sealed: &[u8], aad: &[u8]) -> Option<Vec<u8>> {
    if sealed.len() <= NONCE_LEN {
        return None;
    }

    let (nonce, ciphertext) = sealed.split_at(NONCE_LEN);
    XChaCha20Poly1305::new(key.into())
        .decrypt(
            &XNonce::try_from(nonce).ok()?,
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .ok()
}
