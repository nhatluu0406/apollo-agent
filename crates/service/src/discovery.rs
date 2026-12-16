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
        commit_discovery_endpoint(&tmp, &dest)
    })();
    if published.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    published?;
    Ok(dest)
}

/// Profile and other metadata writes (no sustained concurrent readers).
pub(crate) fn commit_atomic_file(tmp: &Path, dest: &Path) -> Result<()> {
    replace_file_movefileex(tmp, dest)
}

pub fn remove(data_root: &Path) -> Result<()> {
    let dest = data_root.join("runtime").join("endpoint.json");
    if dest.exists() {
        fs::remove_file(dest)?;
    }
    Ok(())
}

/// Discovery endpoint publication under production delete-sharing readers.
#[cfg(windows)]
fn commit_discovery_endpoint(staged: &Path, dest: &Path) -> Result<()> {
    posix_replace_staged_file(staged, dest)
}

#[cfg(not(windows))]
fn commit_discovery_endpoint(staged: &Path, dest: &Path) -> Result<()> {
    fs::rename(staged, dest)?;
    Ok(())
}

#[cfg(windows)]
fn posix_replace_staged_file(staged: &Path, dest: &Path) -> Result<()> {
    use std::ffi::c_void;
    use std::mem::offset_of;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FileRenameInfoEx, SetFileInformationByHandle, DELETE,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_RENAME_INFO, FILE_RENAME_INFO_0, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    const FILE_RENAME_FLAG_REPLACE_IF_EXISTS: u32 = 0x1;
    const FILE_RENAME_FLAG_POSIX_SEMANTICS: u32 = 0x2;

    let staged_w: Vec<u16> = staged.as_os_str().encode_wide().chain([0]).collect();
    let handle = unsafe {
        CreateFileW(
            PCWSTR(staged_w.as_ptr()),
            DELETE.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )
    }
    .context("open staged discovery file for posix replace")?;

    let rename_result = (|| {
        let name_only: Vec<u16> = dest.as_os_str().encode_wide().collect();
        let name_len_bytes = u32::try_from(name_only.len().saturating_mul(2))
            .context("discovery destination name too long")?;

        let name_offset = offset_of!(FILE_RENAME_INFO, FileName);
        let struct_size = name_offset
            .checked_add(name_only.len().saturating_mul(2))
            .and_then(|n| n.checked_add(2))
            .context("discovery rename struct size")?;
        let mut buffer = vec![0u8; struct_size];
        let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();

        unsafe {
            (*info).Anonymous = FILE_RENAME_INFO_0 {
                Flags: FILE_RENAME_FLAG_REPLACE_IF_EXISTS | FILE_RENAME_FLAG_POSIX_SEMANTICS,
            };
            (*info).RootDirectory = HANDLE::default();
            (*info).FileNameLength = name_len_bytes;
            let dst = buffer.as_mut_ptr().add(name_offset).cast::<u16>();
            std::ptr::copy_nonoverlapping(name_only.as_ptr(), dst, name_only.len());
            SetFileInformationByHandle(
                handle,
                FileRenameInfoEx,
                buffer.as_ptr().cast::<c_void>(),
                u32::try_from(struct_size).context("discovery rename buffer size")?,
            )
        }
        .context("atomic discovery replace")
    })();

    unsafe {
        let _ = CloseHandle(handle);
    }
    rename_result
}

#[cfg(windows)]
fn replace_file_movefileex(tmp: &Path, dest: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use std::thread;
    use std::time::Duration;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::ERROR_SHARING_VIOLATION;
    use windows::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    const SHARING_RETRY_BUDGET: Duration = Duration::from_millis(512);
    let deadline = std::time::Instant::now() + SHARING_RETRY_BUDGET;
    let tmp_w: Vec<u16> = tmp.as_os_str().encode_wide().chain([0]).collect();
    let dest_w: Vec<u16> = dest.as_os_str().encode_wide().chain([0]).collect();
    let flags = if dest.exists() {
        MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH
    } else {
        MOVEFILE_WRITE_THROUGH
    };
    let mut backoff = Duration::from_millis(2);
    loop {
        let result = unsafe { MoveFileExW(PCWSTR(tmp_w.as_ptr()), PCWSTR(dest_w.as_ptr()), flags) };
        if result.is_ok() {
            return Ok(());
        }
        let err = result.unwrap_err();
        if err.code() == ERROR_SHARING_VIOLATION.to_hresult()
            && std::time::Instant::now() < deadline
        {
            thread::sleep(backoff);
            backoff = (backoff * 2).min(Duration::from_millis(32));
            continue;
        }
        return Err(err).context("atomic file replace");
    }
}

#[cfg(not(windows))]
fn replace_file_movefileex(tmp: &Path, dest: &Path) -> Result<()> {
    fs::rename(tmp, dest)?;
    Ok(())
}
