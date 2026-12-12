//! The device token in Windows Credential Manager.
//!
//! A generic credential, persisted for this machine. The blob is the token's
//! UTF-8 bytes; the user name field holds the server address it was issued by,
//! which is not secret. The target name carries the build's identifier, so a
//! devtools build never reads the release build's token.
//!
//! Windows only, so `just check` on Linux does not compile it. The test at the
//! bottom, run by the Windows CI job, is what proves it.

use super::store::{DeviceToken, StoreError, StoredLink, TokenStore};
use windows::Win32::Foundation::ERROR_NOT_FOUND;
use windows::Win32::Security::Credentials::{
    CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW,
    CredWriteW,
};
use windows::core::{HRESULT, PCWSTR, PWSTR};

pub struct CredentialStore {
    /// The target name, NUL-terminated UTF-16.
    target: Vec<u16>,
}

impl CredentialStore {
    pub fn new() -> Self {
        Self::with_target(&format!("{}/cloud/device-token", crate::daemon::IDENTIFIER))
    }

    pub fn with_target(target: &str) -> Self {
        Self {
            target: target.encode_utf16().chain(std::iter::once(0)).collect(),
        }
    }

    fn target(&self) -> PCWSTR {
        PCWSTR(self.target.as_ptr())
    }
}

fn os_error(what: &'static str, e: &windows::core::Error) -> StoreError {
    StoreError::with_code(what, e.code().0 as u32)
}

fn is_not_found(e: &windows::core::Error) -> bool {
    e.code() == HRESULT::from(ERROR_NOT_FOUND)
}

impl TokenStore for CredentialStore {
    fn load(&self) -> Result<Option<StoredLink>, StoreError> {
        let mut found: *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY: `target` is NUL-terminated and outlives the call; on success
        // `found` points at a credential that stays valid until `CredFree`.
        let read = unsafe { CredReadW(self.target(), CRED_TYPE_GENERIC, None, &mut found) };
        match read {
            Ok(()) => {}
            Err(e) if is_not_found(&e) => return Ok(None),
            Err(e) => return Err(os_error("could not read the device token", &e)),
        }
        if found.is_null() {
            return Err(StoreError::new("could not read the device token"));
        }
        // SAFETY: `found` is non-null and was filled in by `CredReadW`. The
        // blob and the user name are copied out before `CredFree` releases
        // them, and `CredFree` runs on every path below.
        let copied = unsafe {
            let cred = &*found;
            let blob = if cred.CredentialBlob.is_null() || cred.CredentialBlobSize == 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(cred.CredentialBlob, cred.CredentialBlobSize as usize)
                    .to_vec()
            };
            let user = if cred.UserName.is_null() {
                Ok(String::new())
            } else {
                cred.UserName.to_string()
            };
            CredFree(found as *const _);
            (blob, user)
        };
        let (blob, user) = copied;
        let token = String::from_utf8(blob)
            .map_err(|_| StoreError::new("the stored device token is not valid text"))?;
        let api_base =
            user.map_err(|_| StoreError::new("the stored server address is not valid text"))?;
        if token.is_empty() {
            return Err(StoreError::new("the stored device token is empty"));
        }
        Ok(Some(StoredLink {
            api_base,
            token: DeviceToken::new(token),
        }))
    }

    fn save(&self, link: &StoredLink) -> Result<(), StoreError> {
        let mut blob = link.token.expose().as_bytes().to_vec();
        let mut user: Vec<u16> = link
            .api_base
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut target = self.target.clone();
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(target.as_mut_ptr()),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            UserName: PWSTR(user.as_mut_ptr()),
            ..Default::default()
        };
        // SAFETY: every pointer in `credential` points into a buffer that lives
        // to the end of this function, and `CredWriteW` copies what it needs.
        let written = unsafe { CredWriteW(&credential, 0) };
        // The blob is the token; do not leave a copy of it behind.
        blob.fill(0);
        written.map_err(|e| os_error("could not store the device token", &e))
    }

    fn delete(&self) -> Result<(), StoreError> {
        // SAFETY: `target` is NUL-terminated and outlives the call.
        match unsafe { CredDeleteW(self.target(), CRED_TYPE_GENERIC, None) } {
            Ok(()) => Ok(()),
            Err(e) if is_not_found(&e) => Ok(()),
            Err(e) => Err(os_error("could not delete the device token", &e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deletes the credential when it goes out of scope, so a failed assertion
    /// does not leave one in the CI user's store.
    struct Cleanup(CredentialStore);

    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = self.0.delete();
        }
    }

    fn unique() -> Cleanup {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        Cleanup(CredentialStore::with_target(&format!(
            "gg.kagerec.test/cloud/{}-{nanos}",
            std::process::id()
        )))
    }

    fn link(token: &str, base: &str) -> StoredLink {
        StoredLink {
            api_base: base.into(),
            token: DeviceToken::new(token.into()),
        }
    }

    /// The check for the real store: the whole life of one credential.
    #[test]
    fn a_token_survives_a_round_trip_through_credential_manager() {
        let store = unique();
        let store = &store.0;

        assert_eq!(store.load().unwrap(), None, "nothing is stored yet");

        store
            .save(&link("kgd_first", "https://api.example"))
            .unwrap();
        assert_eq!(
            store.load().unwrap(),
            Some(link("kgd_first", "https://api.example"))
        );

        store
            .save(&link("kgd_second", "http://127.0.0.1:8080"))
            .unwrap();
        assert_eq!(
            store.load().unwrap(),
            Some(link("kgd_second", "http://127.0.0.1:8080"))
        );

        store.delete().unwrap();
        assert_eq!(store.load().unwrap(), None);
        store.delete().unwrap();
    }
}
