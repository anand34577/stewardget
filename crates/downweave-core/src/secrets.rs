//! Authenticated secret envelopes. Only the encryption key enters the OS keyring.
//! Envelopes stay in their original string fields, preserving JSON structure.
//!
//! Protection is applied where it can work. On a system with no usable
//! credential store (a headless server, a container, a locked keyring before
//! anything was ever encrypted) and in portable folders, values stay as they
//! were before: plain text in owner-only files. Values that are already
//! encrypted are never rewritten without their key.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use aes_gcm::{Aes256Gcm, KeyInit, Nonce, aead::Aead};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::Error;
use crate::util::LockExt;

// Both keep the name the app had when they were introduced (0.16): another one
// would lock users out of the passwords they already saved.
const PREFIX: &str = "stewardget-secret:v1:";
const SERVICE: &str = "dev.stewardget.StewardGet";

pub(crate) struct Secrets {
    id: String,
    keys: Mutex<HashMap<String, [u8; 32]>>,
    envelopes: Mutex<HashMap<String, String>>,
    /// New values are stored as they are.
    plain: AtomicBool,
}

fn failure(detail: impl std::fmt::Display) -> Error {
    Error::Io(format!(
        "Could not access protected credentials. Unlock your operating system credential store and try again. Existing files are kept. {detail}"
    ))
}

impl Secrets {
    pub fn new(directory: &Path) -> Self {
        let path = directory.canonicalize().unwrap_or_else(|_| directory.to_path_buf());
        let id = hex(&Sha256::digest(path.to_string_lossy().as_bytes()));
        Self { id, keys: Mutex::new(HashMap::new()), envelopes: Mutex::new(HashMap::new()), plain: false.into() }
    }

    /// Stores new values as they are; existing envelopes still open.
    pub fn without_sealing(self) -> Self {
        self.plain.store(true, Ordering::Relaxed);
        self
    }

    fn key(&self, id: &str, create: bool) -> Result<[u8; 32], Error> {
        let mut keys = self.keys.lock_ok();
        if let Some(key) = keys.get(id) {
            return Ok(*key);
        }
        if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(failure("invalid credential reference"));
        }
        let entry = keyring::Entry::new(SERVICE, &format!("data-{id}")).map_err(failure)?;
        let bytes = match entry.get_secret() {
            Ok(bytes) => bytes,
            Err(keyring::Error::NoEntry) if create => {
                let mut key = [0; 32];
                getrandom::fill(&mut key).map_err(failure)?;
                entry.set_secret(&key).map_err(failure)?;
                let saved = entry.get_secret().map_err(failure)?;
                if saved != key {
                    return Err(failure("the stored encryption key could not be verified"));
                }
                saved
            }
            Err(error) => return Err(failure(error)),
        };
        let key: [u8; 32] = bytes.try_into().map_err(|_| failure("invalid encryption key length"))?;
        keys.insert(id.to_owned(), key);
        Ok(key)
    }

    fn seal(&self, text: &str) -> Result<String, Error> {
        if text.is_empty() {
            return Ok(String::new());
        }
        if let Some(encoded) = self.envelopes.lock_ok().get(text) {
            return Ok(encoded.clone());
        }
        if self.plain.load(Ordering::Relaxed) {
            return Ok(text.to_owned());
        }
        let key = match self.key(&self.id, true) {
            Ok(key) => key,
            // Nothing was ever encrypted here (loading it would have failed
            // first), so keeping the value as it is loses nothing.
            Err(_) => {
                self.plain.store(true, Ordering::Relaxed);
                return Ok(text.to_owned());
            }
        };
        let cipher = Aes256Gcm::new_from_slice(&key).map_err(failure)?;
        let mut nonce = [0; 12];
        getrandom::fill(&mut nonce).map_err(failure)?;
        let encrypted = cipher.encrypt(&Nonce::from(nonce), text.as_bytes()).map_err(failure)?;
        let encoded = format!("{PREFIX}{}:{}:{}", self.id, hex(&nonce), hex(&encrypted));
        self.envelopes.lock_ok().insert(text.to_owned(), encoded.clone());
        Ok(encoded)
    }

    fn open(&self, text: &str) -> Result<String, Error> {
        let Some(envelope) = text.strip_prefix(PREFIX) else {
            return Ok(text.to_owned());
        };
        let mut fields = envelope.split(':');
        let id = fields.next().ok_or_else(|| failure("missing key reference"))?;
        let nonce = unhex(fields.next().ok_or_else(|| failure("missing nonce"))?)?;
        let nonce: [u8; 12] = nonce.try_into().map_err(|_| failure("invalid nonce length"))?;
        let bytes = unhex(fields.next().ok_or_else(|| failure("missing encrypted value"))?)?;
        if fields.next().is_some() {
            return Err(failure("invalid credential envelope"));
        }
        let key = self.key(id, false)?;
        let cipher = Aes256Gcm::new_from_slice(&key).map_err(failure)?;
        let decrypted = cipher.decrypt(&Nonce::from(nonce), bytes.as_slice()).map_err(failure)?;
        let value = String::from_utf8(decrypted).map_err(failure)?;
        self.envelopes.lock_ok().insert(value.clone(), text.to_owned());
        Ok(value)
    }

    pub fn protect<T: Serialize>(&self, input: &T) -> Result<Value, Error> {
        let mut value = serde_json::to_value(input).map_err(failure)?;
        self.walk(&mut value, "", false)?;
        Ok(value)
    }

    pub fn reveal<T: Serialize + DeserializeOwned>(&self, input: T) -> Result<T, Error> {
        let mut value = serde_json::to_value(input).map_err(failure)?;
        self.walk(&mut value, "", true)?;
        serde_json::from_value(value).map_err(failure)
    }

    fn walk(&self, value: &mut Value, field: &str, decrypt: bool) -> Result<(), Error> {
        match value {
            Value::Object(fields) => {
                for (name, value) in fields {
                    self.walk(value, name, decrypt)?;
                }
            }
            Value::Array(values) if field == "headers" => {
                for pair in values {
                    if let Some(pair) = pair.as_array_mut()
                        && let Some(value) = pair.get_mut(1)
                    {
                        self.walk(value, "password", decrypt)?;
                    }
                }
            }
            Value::Array(values) => {
                for value in values {
                    self.walk(value, field, decrypt)?;
                }
            }
            Value::String(text) => {
                if decrypt {
                    *text = self.open(text)?;
                } else if sensitive(field, text) {
                    *text = self.seal(text)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

fn sensitive(field: &str, value: &str) -> bool {
    if value.is_empty() {
        return false;
    }
    if matches!(
        field,
        "password"
            | "token"
            | "api_token"
            | "mcp_token"
            | "control_token"
            | "error"
            | "notes"
            | "command"
            | "on_complete_command"
    ) {
        return true;
    }
    if matches!(field, "proxy" | "url" | "fallback_url" | "referrer" | "mirrors") {
        return url::Url::parse(value).is_ok_and(|url| {
            !url.username().is_empty()
                || url.password().is_some()
                || url.query_pairs().any(|(name, _)| {
                    let name = name.to_ascii_lowercase();
                    ["token", "password", "signature", "credential", "auth", "sig", "key"]
                        .iter()
                        .any(|key| name.contains(key))
                })
        });
    }
    false
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Result<Vec<u8>, Error> {
    if !text.len().is_multiple_of(2) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(failure("invalid encrypted value encoding"));
    }
    text.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let digit = |b: u8| if b <= b'9' { b - b'0' } else { b.to_ascii_lowercase() - b'a' + 10 };
            Ok((digit(pair[0]) << 4) | digit(pair[1]))
        })
        .collect()
}

/// Public backups omit reusable credentials while retaining source origins and paths.
pub(crate) fn redact<T: Serialize>(input: &T) -> Result<Value, Error> {
    let mut value = serde_json::to_value(input).map_err(failure)?;
    redact_value(&mut value, "");
    Ok(value)
}

fn redact_value(value: &mut Value, field: &str) {
    match value {
        Value::Object(fields) => {
            for (name, value) in fields {
                redact_value(value, name);
            }
        }
        Value::Array(values) if field == "headers" => values.clear(),
        Value::Array(values) => {
            for value in values {
                redact_value(value, field);
            }
        }
        Value::String(text) if sensitive(field, text) => {
            if matches!(field, "proxy" | "url" | "fallback_url" | "referrer" | "mirrors") {
                if let Ok(mut url) = url::Url::parse(text) {
                    let _ = url.set_username("");
                    let _ = url.set_password(None);
                    url.set_query(None);
                    *text = url.to_string();
                } else {
                    text.clear();
                }
            } else {
                text.clear();
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shareable_backups_remove_proxy_headers_and_tokens() {
        let value = serde_json::json!({"proxy":"http://user:secret@localhost:8080", "password":"secret", "api_token":"secret", "headers":[["Cookie","secret"]], "url":"https://example.org/file?token=secret"});
        let redacted = redact(&value).unwrap();
        assert!(!redacted.to_string().contains("secret"));
        assert_eq!(redacted["url"], "https://example.org/file");
        assert_eq!(redacted["proxy"], "http://localhost:8080/");
        assert!(redacted["headers"].as_array().unwrap().is_empty());
    }

    #[test]
    fn portable_folders_keep_values_readable_on_any_computer() {
        let secrets = Secrets::new(Path::new("portable-unit-test")).without_sealing();
        let value = serde_json::json!({"api_token":"secret-token"});
        assert_eq!(secrets.protect(&value).unwrap(), value);
    }

    #[test]
    fn envelopes_round_trip_old_settings_and_detect_tampering() {
        let secrets = Secrets::new(Path::new("credential-unit-test"));
        secrets.keys.lock_ok().insert(secrets.id.clone(), [7; 32]);
        let old = serde_json::json!({"proxy":"http://user:secret@localhost:8080", "api_token":"secret-token", "headers":[["Authorization","Bearer private"]], "url":"https://example.org/public"});
        assert_eq!(secrets.reveal(old.clone()).unwrap(), old);
        let protected = secrets.protect(&old).unwrap();
        let serialized = protected.to_string();
        assert!(!serialized.contains("secret-token") && !serialized.contains("Bearer private"));
        assert_eq!(secrets.reveal(protected.clone()).unwrap(), old);
        assert_eq!(secrets.protect(&old).unwrap(), protected, "unchanged secrets do not dirty every database row");
        let mut changed = protected;
        let encoded = changed["api_token"].as_str().unwrap();
        let mut bytes = encoded.as_bytes().to_vec();
        let last = bytes.last_mut().unwrap();
        *last = if *last == b'0' { b'1' } else { b'0' };
        changed["api_token"] = String::from_utf8(bytes).unwrap().into();
        assert!(secrets.reveal::<Value>(changed).is_err());
    }
}
