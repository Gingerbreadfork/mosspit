//! Where API keys live: the operating system's key store, never the database.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use keyring::Entry;

use crate::backend::Secret;

/// A place to keep API keys, addressed by name.
pub trait KeyStore: Send + Sync {
    fn get(&self, name: &str) -> Result<Option<Secret>, KeyError>;
    fn set(&self, name: &str, key: &Secret) -> Result<(), KeyError>;
    /// Removes a key. Removing one that isn't there is not an error.
    fn delete(&self, name: &str) -> Result<(), KeyError>;
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum KeyError {
    /// No key store is running, or it is locked.
    #[error("the system key store isn't available: {0}")]
    Unavailable(String),
    #[error("the system key store failed: {0}")]
    Failed(String),
}

/// Keys held in memory, for tests and for platforms with no key store yet.
#[derive(Debug, Default)]
pub struct MemoryKeys {
    keys: Mutex<HashMap<String, Secret>>,
}

impl MemoryKeys {
    pub fn new() -> Self {
        Self::default()
    }

    fn keys(&self) -> MutexGuard<'_, HashMap<String, Secret>> {
        // A panic while holding the lock cannot leave the map half updated.
        self.keys.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl KeyStore for MemoryKeys {
    fn get(&self, name: &str) -> Result<Option<Secret>, KeyError> {
        Ok(self.keys().get(name).cloned())
    }

    fn set(&self, name: &str, key: &Secret) -> Result<(), KeyError> {
        self.keys().insert(name.to_owned(), key.clone());
        Ok(())
    }

    fn delete(&self, name: &str) -> Result<(), KeyError> {
        self.keys().remove(name);
        Ok(())
    }
}

/// Keys in the operating system's key store.
///
/// Each call blocks until the key store answers, which can include an unlock
/// prompt, so call it from a blocking thread rather than an async task.
#[derive(Debug)]
pub struct SystemKeys {
    service: String,
}

impl SystemKeys {
    /// `service` groups this app's entries, for example "app.mosspit.client".
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }

    fn entry(&self, name: &str) -> Result<Entry, KeyError> {
        Entry::new(&self.service, name).map_err(key_error)
    }
}

impl KeyStore for SystemKeys {
    fn get(&self, name: &str) -> Result<Option<Secret>, KeyError> {
        match self.entry(name)?.get_password() {
            Ok(key) => Ok(Some(Secret::new(key))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(key_error(err)),
        }
    }

    fn set(&self, name: &str, key: &Secret) -> Result<(), KeyError> {
        self.entry(name)?
            .set_password(key.expose())
            .map_err(key_error)
    }

    fn delete(&self, name: &str) -> Result<(), KeyError> {
        match self.entry(name)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(key_error(err)),
        }
    }
}

/// Turns a keyring error into a `KeyError` whose text never includes key bytes.
fn key_error(err: keyring::Error) -> KeyError {
    use keyring::Error as E;
    match err {
        E::NoStorageAccess(_) => KeyError::Unavailable(err.to_string()),
        E::NoDefaultStore => store_unavailable(),
        E::BadEncoding(_) => KeyError::Failed("the stored key is not valid UTF-8".to_owned()),
        E::BadDataFormat(..) => KeyError::Failed("the stored key is malformed".to_owned()),
        E::Ambiguous(entries) => {
            KeyError::Failed(format!("{} entries match this name", entries.len()))
        }
        _ => KeyError::Failed(err.to_string()),
    }
}

/// Explains why the crate could not open the platform's key store.
fn store_unavailable() -> KeyError {
    match Entry::store_status() {
        Err(keyring::Error::Invalid(param, _)) if param == "platform" => {
            KeyError::Unavailable("not supported on this platform yet".to_owned())
        }
        Err(err) => KeyError::Unavailable(err.to_string()),
        Ok(()) => KeyError::Unavailable("no key store has been set up".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::thread;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn secret(value: &str) -> Secret {
        Secret::new(value)
    }

    #[test]
    fn memory_set_then_get() {
        let keys = MemoryKeys::new();
        keys.set("anthropic", &secret("sk-one")).unwrap();
        assert_eq!(keys.get("anthropic").unwrap(), Some(secret("sk-one")));
    }

    #[test]
    fn memory_set_overwrites() {
        let keys = MemoryKeys::new();
        keys.set("anthropic", &secret("sk-one")).unwrap();
        keys.set("anthropic", &secret("sk-two")).unwrap();
        assert_eq!(keys.get("anthropic").unwrap(), Some(secret("sk-two")));
    }

    #[test]
    fn memory_get_missing_is_none() {
        let keys = MemoryKeys::new();
        assert_eq!(keys.get("anthropic").unwrap(), None);
    }

    #[test]
    fn memory_delete_removes_key() {
        let keys = MemoryKeys::new();
        keys.set("anthropic", &secret("sk-one")).unwrap();
        keys.delete("anthropic").unwrap();
        assert_eq!(keys.get("anthropic").unwrap(), None);
    }

    #[test]
    fn memory_delete_missing_is_ok() {
        let keys = MemoryKeys::new();
        assert_eq!(keys.delete("anthropic"), Ok(()));
    }

    #[test]
    fn memory_names_do_not_collide() {
        let keys = MemoryKeys::new();
        keys.set("anthropic", &secret("sk-one")).unwrap();
        keys.set("openai", &secret("sk-two")).unwrap();
        keys.delete("openai").unwrap();
        assert_eq!(keys.get("anthropic").unwrap(), Some(secret("sk-one")));
        assert_eq!(keys.get("openai").unwrap(), None);
    }

    #[test]
    fn memory_shared_across_threads() {
        let keys: Arc<dyn KeyStore> = Arc::new(MemoryKeys::new());
        let writers: Vec<_> = ["anthropic", "openai"]
            .into_iter()
            .map(|name| {
                let keys = Arc::clone(&keys);
                thread::spawn(move || keys.set(name, &secret(name)).unwrap())
            })
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }
        assert_eq!(keys.get("anthropic").unwrap(), Some(secret("anthropic")));
        assert_eq!(keys.get("openai").unwrap(), Some(secret("openai")));
    }

    /// Deletes the test entry when dropped, so a failed assertion leaves nothing behind.
    struct Cleanup<'a> {
        keys: &'a SystemKeys,
        name: &'a str,
    }

    impl Drop for Cleanup<'_> {
        fn drop(&mut self) {
            let _ = self.keys.delete(self.name);
        }
    }

    #[test]
    #[ignore = "uses the real system key store"]
    fn system_round_trip() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let name = format!("round-trip-{}-{nanos}", std::process::id());
        let keys = SystemKeys::new("app.mosspit.test");
        let _cleanup = Cleanup {
            keys: &keys,
            name: &name,
        };

        keys.set(&name, &secret("sk-one")).unwrap();
        assert_eq!(keys.get(&name).unwrap(), Some(secret("sk-one")));

        keys.set(&name, &secret("sk-two")).unwrap();
        assert_eq!(keys.get(&name).unwrap(), Some(secret("sk-two")));

        keys.delete(&name).unwrap();
        assert_eq!(keys.get(&name).unwrap(), None);
        assert_eq!(keys.delete(&name), Ok(()));
    }
}
