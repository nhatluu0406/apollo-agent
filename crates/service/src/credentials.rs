//! Service-private connection credentials.
//!
//! Each configured connection owns one DPAPI blob (current Windows user) beneath
//! `<data_root>\credentials\`, named by the connection's private `credential_binding_id`.
//! SQLite holds only that binding ID, the revision and the configured flag. The secret is
//! decrypted only by the executor for an attempt's pinned connection after `may_dispatch`.

use std::fmt;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use apollo_core::runs::RunError;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::store::exec::ConnectionRecord;
use crate::store::StateStore;

const CREDENTIALS_DIR: &str = "credentials";
const BLOB_MAGIC: &[u8] = b"APOLLO-CREDENTIAL-DPAPI-1\n";
const MAX_SECRET_BYTES: usize = 4096;
const MAX_BLOB_BYTES: u64 = 64 * 1024;

/// A connection's private credential binding as stored in SQLite.
#[derive(Clone, PartialEq, Eq)]
pub struct CredentialBinding {
    pub(crate) connection_id: String,
    pub(crate) binding_id: String,
    pub(crate) revision: i64,
    pub(crate) configured: bool,
}

impl fmt::Debug for CredentialBinding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CredentialBinding")
            .field("connection_id", &self.connection_id)
            .field("binding_id", &"[REDACTED]")
            .field("revision", &self.revision)
            .field("configured", &self.configured)
            .finish()
    }
}

/// A decrypted credential for one attempt. The buffer is zeroed on drop.
pub struct Credential(Zeroizing<String>);

impl Credential {
    pub(crate) fn expose_secret(&self) -> &str {
        self.0.as_str()
    }
}

impl fmt::Debug for Credential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Credential([REDACTED])")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialError {
    /// The connection has no configured credential.
    NotConfigured,
    /// The configured blob does not exist.
    Missing,
    /// The blob exists but cannot be read or decrypted by this Windows user.
    Unreadable,
}

/// Stores `secret` for `connection_id` and rotates the connection onto it: a fresh binding,
/// `credential_revision + 1` and `credential_configured`. The previous blob is deleted.
pub fn install_connection_credential(
    store: &StateStore,
    data_root: &Path,
    connection_id: &str,
    secret: &str,
) -> Result<ConnectionRecord, RunError> {
    validate_secret(secret)?;
    if store.exec_get_connection(connection_id)?.is_none() {
        return Err(RunError::NotFound("connection not found".into()));
    }
    let binding_id = Uuid::new_v4().to_string();
    let path = blob_path(data_root, &binding_id)
        .ok_or_else(|| RunError::Internal("credential binding invalid".into()))?;
    write_blob(&path, connection_id, &binding_id, secret)
        .map_err(|_| RunError::Internal("credential store write failed".into()))?;
    match store.exec_bind_credential(connection_id, &binding_id) {
        Ok((record, previous)) => {
            if let Some(old) = blob_path(data_root, &previous) {
                let _ = std::fs::remove_file(old);
            }
            Ok(record)
        }
        Err(err) => {
            let _ = std::fs::remove_file(&path);
            Err(err)
        }
    }
}

/// Clears `credential_configured` and deletes the connection's blob.
pub fn remove_connection_credential(
    store: &StateStore,
    data_root: &Path,
    connection_id: &str,
) -> Result<(), RunError> {
    let binding = store
        .exec_credential_binding(connection_id)?
        .ok_or_else(|| RunError::NotFound("connection not found".into()))?;
    store.exec_set_credential_configured(connection_id, false)?;
    if let Some(path) = blob_path(data_root, &binding.binding_id) {
        let _ = std::fs::remove_file(path);
    }
    Ok(())
}

/// Local presence check for readiness probes. Never decrypts.
pub(crate) fn credential_present(data_root: &Path, binding: &CredentialBinding) -> bool {
    if !binding.configured {
        return false;
    }
    let Some(path) = blob_path(data_root, &binding.binding_id) else {
        return false;
    };
    read_blob(&path).is_ok_and(|bytes| bytes.starts_with(BLOB_MAGIC))
}

/// Decrypts the credential for one authorized attempt.
pub(crate) fn resolve_credential(
    data_root: &Path,
    binding: &CredentialBinding,
) -> Result<Credential, CredentialError> {
    if !binding.configured {
        return Err(CredentialError::NotConfigured);
    }
    let path = blob_path(data_root, &binding.binding_id).ok_or(CredentialError::Unreadable)?;
    let bytes = match read_blob(&path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(CredentialError::Missing)
        }
        Err(_) => return Err(CredentialError::Unreadable),
    };
    let cipher = bytes
        .strip_prefix(BLOB_MAGIC)
        .ok_or(CredentialError::Unreadable)?;
    let plain = dpapi::unprotect(
        cipher,
        &entropy(&binding.connection_id, &binding.binding_id),
    )
    .ok_or(CredentialError::Unreadable)?;
    let text = std::str::from_utf8(&plain).map_err(|_| CredentialError::Unreadable)?;
    if !is_valid_secret(text) {
        return Err(CredentialError::Unreadable);
    }
    Ok(Credential(Zeroizing::new(text.to_string())))
}

fn validate_secret(secret: &str) -> Result<(), RunError> {
    if is_valid_secret(secret) {
        Ok(())
    } else {
        Err(RunError::InvalidRequest(
            "credential must be 1..=4096 visible ASCII characters".into(),
        ))
    }
}

/// Visible ASCII only, so the value is always a valid single bearer header token.
fn is_valid_secret(secret: &str) -> bool {
    !secret.is_empty()
        && secret.len() <= MAX_SECRET_BYTES
        && secret.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

fn blob_path(data_root: &Path, binding_id: &str) -> Option<PathBuf> {
    let id = Uuid::parse_str(binding_id).ok()?;
    Some(
        data_root
            .join(CREDENTIALS_DIR)
            .join(format!("{}.dpapi", id.hyphenated())),
    )
}

fn entropy(connection_id: &str, binding_id: &str) -> Vec<u8> {
    format!("apollo.credential.v1\0{connection_id}\0{binding_id}").into_bytes()
}

fn write_blob(
    path: &Path,
    connection_id: &str,
    binding_id: &str,
    secret: &str,
) -> std::io::Result<()> {
    let cipher = dpapi::protect(secret.as_bytes(), &entropy(connection_id, binding_id))
        .ok_or_else(|| std::io::Error::other("credential protection failed"))?;
    let dir = path
        .parent()
        .ok_or_else(|| std::io::Error::other("credential directory"))?;
    std::fs::create_dir_all(dir)?;
    let tmp = path.with_extension("tmp");
    let written = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(BLOB_MAGIC)?;
        file.write_all(&cipher)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

fn read_blob(path: &Path) -> std::io::Result<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(MAX_BLOB_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BLOB_BYTES {
        return Err(std::io::Error::other("credential blob too large"));
    }
    Ok(bytes)
}

#[cfg(windows)]
mod dpapi {
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };
    use zeroize::{Zeroize, Zeroizing};

    fn input(bytes: &[u8]) -> Option<CRYPT_INTEGER_BLOB> {
        Some(CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(bytes.len()).ok()?,
            pbData: bytes.as_ptr() as *mut u8,
        })
    }

    pub fn protect(plain: &[u8], entropy: &[u8]) -> Option<Vec<u8>> {
        let data = input(plain)?;
        let entropy = input(entropy)?;
        let mut out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: null_mut(),
        };
        // SAFETY: inputs borrow live slices; the output is LocalAlloc'd and freed below.
        let ok = unsafe {
            CryptProtectData(
                &data,
                null(),
                &entropy,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 || out.pbData.is_null() {
            return None;
        }
        // SAFETY: DPAPI returned `cbData` bytes at `pbData`.
        let bytes = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize) }.to_vec();
        unsafe { LocalFree(out.pbData as _) };
        Some(bytes)
    }

    pub fn unprotect(cipher: &[u8], entropy: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
        let data = input(cipher)?;
        let entropy = input(entropy)?;
        let mut out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: null_mut(),
        };
        // SAFETY: as in `protect`.
        let ok = unsafe {
            CryptUnprotectData(
                &data,
                null_mut(),
                &entropy,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 || out.pbData.is_null() {
            return None;
        }
        // SAFETY: DPAPI returned `cbData` plaintext bytes at `pbData`; they are zeroed before
        // the buffer is released.
        let plain = unsafe { std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize) };
        let copy = Zeroizing::new(plain.to_vec());
        plain.zeroize();
        unsafe { LocalFree(out.pbData as _) };
        Some(copy)
    }
}

#[cfg(not(windows))]
mod dpapi {
    use zeroize::Zeroizing;

    pub fn protect(_plain: &[u8], _entropy: &[u8]) -> Option<Vec<u8>> {
        None
    }

    pub fn unprotect(_cipher: &[u8], _entropy: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
        None
    }
}
