use std::fs;
#[cfg(not(windows))]
use std::fs::File;
#[cfg(not(windows))]
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use apollo_core::protocol::PROTOCOL_VERSION;
use apollo_core::wire::Discovery;
use chrono::Utc;
use uuid::Uuid;

struct TempFileCleanup<'a> {
    path: &'a Path,
    armed: bool,
}

impl<'a> TempFileCleanup<'a> {
    fn new(path: &'a Path) -> Self {
        Self { path, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TempFileCleanup<'_> {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(self.path);
        }
    }
}

pub fn publish(
    data_root: &Path,
    profile_id: Uuid,
    instance_id: Uuid,
    port: u16,
    tls_ca_cert_pem: &str,
    bearer_token: &str,
) -> Result<PathBuf> {
    let runtime = data_root.join("runtime");
    let dest = runtime.join("endpoint.json");
    let tmp = runtime.join(format!("endpoint.{instance_id}.tmp"));
    let doc = Discovery {
        discovery_version: 1,
        scheme: "https".into(),
        host: "127.0.0.1".into(),
        port,
        profile_id,
        instance_id,
        tls_ca_cert_pem: tls_ca_cert_pem.to_string(),
        bearer_token: bearer_token.to_string(),
        protocol_version: PROTOCOL_VERSION,
        started_at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        pid: std::process::id(),
    };
    let bytes = serde_json::to_vec_pretty(&doc)?;
    let mut cleanup = TempFileCleanup::new(&tmp);
    #[cfg(windows)]
    {
        apollo_client::profile::win::write_protected_file(&tmp, &bytes)
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    }
    #[cfg(not(windows))]
    {
        let mut file = File::create(&tmp).with_context(|| format!("write {}", tmp.display()))?;
        file.write_all(&bytes)?;
        file.sync_all()?;
    }
    replace_file(&tmp, &dest)?;
    cleanup.disarm();
    Ok(dest)
}

pub(crate) fn commit_atomic_file(tmp: &Path, dest: &Path) -> Result<()> {
    replace_file(tmp, dest)
}

pub fn remove(data_root: &Path) -> Result<()> {
    let dest = data_root.join("runtime").join("endpoint.json");
    if dest.exists() {
        fs::remove_file(dest)?;
    }
    Ok(())
}

fn replace_file(tmp: &Path, dest: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use std::thread;
        use std::time::Duration;
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION};
        use windows::Win32::Storage::FileSystem::{
            MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        };

        const MAX_REPLACE_ATTEMPTS: u32 = 256;
        let tmp_w: Vec<u16> = tmp.as_os_str().encode_wide().chain([0]).collect();
        let dest_w: Vec<u16> = dest.as_os_str().encode_wide().chain([0]).collect();
        let flags = if dest.exists() {
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH
        } else {
            MOVEFILE_WRITE_THROUGH
        };
        for attempt in 0..MAX_REPLACE_ATTEMPTS {
            let result =
                unsafe { MoveFileExW(PCWSTR(tmp_w.as_ptr()), PCWSTR(dest_w.as_ptr()), flags) };
            if result.is_ok() {
                return Ok(());
            }
            let err = result.unwrap_err();
            let retryable = err.code() == ERROR_SHARING_VIOLATION.to_hresult()
                || err.code() == ERROR_ACCESS_DENIED.to_hresult();
            if retryable && attempt + 1 < MAX_REPLACE_ATTEMPTS {
                thread::sleep(Duration::from_millis(2));
                continue;
            }
            return Err(err).context("atomic discovery replace");
        }
        unreachable!("replace attempts exhausted");
    }
    #[cfg(not(windows))]
    {
        fs::rename(tmp, dest)?;
        Ok(())
    }
}
