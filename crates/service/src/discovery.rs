use std::fs;
#[cfg(not(windows))]
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use apollo_core::protocol::PROTOCOL_VERSION;
use apollo_core::wire::Discovery;
use chrono::Utc;
use uuid::Uuid;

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
    #[cfg(windows)]
    let mut file = apollo_client::profile::win::create_new_protected_file(&tmp)
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    #[cfg(not(windows))]
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .with_context(|| format!("create {}", tmp.display()))?;
    let published = (|| {
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        replace_file(&tmp, &dest)
    })();
    if published.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    published?;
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
        use std::time::{Duration, Instant};
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::ERROR_SHARING_VIOLATION;
        use windows::Win32::Storage::FileSystem::{
            MoveFileExW, ReplaceFileW, MOVEFILE_WRITE_THROUGH, REPLACEFILE_WRITE_THROUGH,
        };

        let tmp_w: Vec<u16> = tmp.as_os_str().encode_wide().chain([0]).collect();
        let dest_w: Vec<u16> = dest.as_os_str().encode_wide().chain([0]).collect();

        if dest.exists() {
            // Clients read discovery through open handles that share DELETE.
            // MoveFileExW(..., MOVEFILE_REPLACE_EXISTING) still fails with
            // ERROR_ACCESS_DENIED while any handle is open, including delete-sharing
            // readers. ReplaceFileW matches the client contract and succeeds while
            // delete-sharing readers are open (learn.microsoft.com/win32/api/winbase/nf-winbase-replacefilew).
            const REPLACE_RETRY_BUDGET: Duration = Duration::from_secs(5);
            let deadline = Instant::now() + REPLACE_RETRY_BUDGET;
            let mut backoff = Duration::from_millis(1);
            loop {
                let result = unsafe {
                    ReplaceFileW(
                        PCWSTR(dest_w.as_ptr()),
                        PCWSTR(tmp_w.as_ptr()),
                        PCWSTR::null(),
                        REPLACEFILE_WRITE_THROUGH,
                        None,
                        None,
                    )
                };
                if result.is_ok() {
                    return Ok(());
                }
                let err = result.unwrap_err();
                // A restrictive foreign handle (no FILE_SHARE_DELETE) must fail closed.
                if err.code() == ERROR_SHARING_VIOLATION.to_hresult() && Instant::now() < deadline {
                    thread::sleep(backoff);
                    backoff = (backoff * 2).min(Duration::from_millis(32));
                    continue;
                }
                return Err(err).context("atomic discovery replace");
            }
        }

        let result = unsafe {
            MoveFileExW(
                PCWSTR(tmp_w.as_ptr()),
                PCWSTR(dest_w.as_ptr()),
                MOVEFILE_WRITE_THROUGH,
            )
        };
        result.context("atomic discovery install")?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        fs::rename(tmp, dest)?;
        Ok(())
    }
}
