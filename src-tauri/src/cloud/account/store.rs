//! Where the device token lives, and the type that keeps it from leaking.
//!
//! The token is a bearer credential: whoever holds it is this PC as far as
//! `kage-api` is concerned. It is kept in one place only, behind
//! [`TokenStore`] (Windows Credential Manager in a shipped build, memory in a
//! test), and [`DeviceToken`] has no way to be printed, serialised or sent over
//! the boundary by accident.

use std::fmt;
use std::sync::Mutex;

/// A device token (`kgd_…`).
///
/// No `Display`, no `Serialize` and no `ts_rs::TS`, and a `Debug` that prints
/// nothing of the value, so a stray `{:?}` or a derive on a struct holding one
/// cannot put it in a log or an event. The only way to the text is
/// [`DeviceToken::expose`], which the request builder calls to make the
/// `Authorization` header and the credential store calls to save it.
#[derive(Clone, PartialEq, Eq)]
pub struct DeviceToken(String);

impl DeviceToken {
    pub fn new(value: String) -> Self {
        Self(value)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for DeviceToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DeviceToken(<redacted>)")
    }
}

/// A token and the server it was issued by.
///
/// Stored together so a token minted by one server is never sent to another
/// because `cloud.api_base` changed afterwards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredLink {
    pub api_base: String,
    pub token: DeviceToken,
}

/// Why the store failed. Carries a fixed message and, from the OS, an error
/// code: never the blob, which is the token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreError {
    what: &'static str,
    code: Option<u32>,
}

impl StoreError {
    pub fn new(what: &'static str) -> Self {
        Self { what, code: None }
    }

    #[cfg(target_os = "windows")]
    pub fn with_code(what: &'static str, code: u32) -> Self {
        Self {
            what,
            code: Some(code),
        }
    }
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.code {
            Some(code) => write!(f, "{} (error {code})", self.what),
            None => f.write_str(self.what),
        }
    }
}

impl std::error::Error for StoreError {}

/// Keeps at most one link.
pub trait TokenStore: Send + Sync {
    fn load(&self) -> Result<Option<StoredLink>, StoreError>;
    /// Replaces whatever is stored.
    fn save(&self, link: &StoredLink) -> Result<(), StoreError>;
    /// Deleting what is not there is not an error.
    fn delete(&self) -> Result<(), StoreError>;
}

/// The store everywhere but a shipped Windows daemon, and in every unit test.
/// It forgets everything when the process ends.
#[derive(Default)]
pub struct MemoryStore(Mutex<Option<StoredLink>>);

impl MemoryStore {
    fn cell(&self) -> Result<std::sync::MutexGuard<'_, Option<StoredLink>>, StoreError> {
        self.0
            .lock()
            .map_err(|_| StoreError::new("the in-memory token store is poisoned"))
    }
}

impl TokenStore for MemoryStore {
    fn load(&self) -> Result<Option<StoredLink>, StoreError> {
        Ok(self.cell()?.clone())
    }

    fn save(&self, link: &StoredLink) -> Result<(), StoreError> {
        *self.cell()? = Some(link.clone());
        Ok(())
    }

    fn delete(&self) -> Result<(), StoreError> {
        *self.cell()? = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(token: &str) -> StoredLink {
        StoredLink {
            api_base: "https://api.example".into(),
            token: DeviceToken::new(token.into()),
        }
    }

    #[test]
    fn the_memory_store_round_trips() {
        let store = MemoryStore::default();
        assert_eq!(store.load().unwrap(), None);
        store.save(&link("kgd_one")).unwrap();
        assert_eq!(store.load().unwrap(), Some(link("kgd_one")));
        store.save(&link("kgd_two")).unwrap();
        assert_eq!(store.load().unwrap(), Some(link("kgd_two")));
    }

    #[test]
    fn deleting_twice_is_fine() {
        let store = MemoryStore::default();
        store.save(&link("kgd_one")).unwrap();
        store.delete().unwrap();
        store.delete().unwrap();
        assert_eq!(store.load().unwrap(), None);
    }

    #[test]
    fn a_token_prints_nothing_of_itself() {
        let l = link("kgd_secret_value");
        assert_eq!(format!("{:?}", l.token), "DeviceToken(<redacted>)");
        assert!(!format!("{l:?}").contains("kgd_secret_value"));
    }
}
