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
    use std::alloc::{alloc_zeroed, dealloc, handle_alloc_error, Layout};
    use std::ffi::c_void;
    use std::mem::{align_of, offset_of, size_of};
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::{self, NonNull};
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FileRenameInfoEx, SetFileInformationByHandle, DELETE,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_RENAME_INFO, FILE_RENAME_INFO_0, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };

    const FILE_RENAME_FLAG_REPLACE_IF_EXISTS: u32 = 0x1;
    const FILE_RENAME_FLAG_POSIX_SEMANTICS: u32 = 0x2;

    struct AlignedZeroedBuffer {
        ptr: NonNull<u8>,
        layout: Layout,
    }

    impl AlignedZeroedBuffer {
        fn new(layout: Layout) -> Self {
            debug_assert!(layout.size() > 0);
            // SAFETY: `layout.size() > 0` is enforced before allocation.
            let raw = unsafe { alloc_zeroed(layout) };
            let ptr = NonNull::new(raw).unwrap_or_else(|| handle_alloc_error(layout));
            Self { ptr, layout }
        }

        fn as_mut_ptr(&mut self) -> *mut u8 {
            self.ptr.as_ptr()
        }

        fn as_ptr(&self) -> *const u8 {
            self.ptr.as_ptr()
        }
    }

    impl Drop for AlignedZeroedBuffer {
        fn drop(&mut self) {
            // SAFETY: `self.ptr` was allocated by `alloc_zeroed` with `self.layout`.
            unsafe {
                dealloc(self.ptr.as_ptr(), self.layout);
            }
        }
    }

    const {
        assert!(offset_of!(FILE_RENAME_INFO, FileName) % align_of::<u16>() == 0);
    }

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
    let handle_guard = apollo_client::profile::win::HandleGuard(handle);

    let dest_utf16: Vec<u16> = dest.as_os_str().encode_wide().collect();
    anyhow::ensure!(
        !dest_utf16.is_empty() && !dest_utf16.contains(&0),
        "invalid discovery destination path"
    );
    let name_len_bytes = dest_utf16
        .len()
        .checked_mul(size_of::<u16>())
        .context("discovery destination name byte length overflow")?;
    let name_len_u32 =
        u32::try_from(name_len_bytes).context("discovery destination name too long")?;

    let name_offset = offset_of!(FILE_RENAME_INFO, FileName);
    let required_size = name_offset
        .checked_add(name_len_bytes)
        .and_then(|n| n.checked_add(size_of::<u16>()))
        .context("discovery rename buffer size overflow")?;
    let total_size = required_size.max(size_of::<FILE_RENAME_INFO>());
    let total_size_u32 = u32::try_from(total_size).context("discovery rename buffer size")?;
    let align = align_of::<FILE_RENAME_INFO>().max(align_of::<u16>());
    let layout =
        Layout::from_size_align(total_size, align).context("discovery rename buffer layout")?;

    let mut buffer = AlignedZeroedBuffer::new(layout);

    // SAFETY:
    // - `buffer` is zero-initialized with `total_size >= size_of::<FILE_RENAME_INFO>()` and
    //   alignment `align >= align_of::<FILE_RENAME_INFO>()`, so casting to `*mut FILE_RENAME_INFO`
    //   is valid and properly aligned for writing the header fields.
    // - `name_offset` is a compile-time-verified multiple of `align_of::<u16>()` and
    //   `align >= align_of::<u16>()`, so `buffer.as_mut_ptr().add(name_offset).cast::<u16>()` is
    //   properly aligned for `u16`.
    // - `name_offset + name_len_bytes + size_of::<u16>() <= total_size`, so copying
    //   `dest_utf16.len()` `u16` units stays in bounds, leaves a trailing zero `u16` terminator,
    //   and does not overlap `dest_utf16`.
    // - `handle_guard.0` is a valid open file handle owned for the duration of the call and
    //   closed automatically when `handle_guard` is dropped.
    unsafe {
        let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
        (*info).Anonymous = FILE_RENAME_INFO_0 {
            Flags: FILE_RENAME_FLAG_REPLACE_IF_EXISTS | FILE_RENAME_FLAG_POSIX_SEMANTICS,
        };
        (*info).RootDirectory = HANDLE::default();
        (*info).FileNameLength = name_len_u32;

        let dst = buffer.as_mut_ptr().add(name_offset).cast::<u16>();
        ptr::copy_nonoverlapping(dest_utf16.as_ptr(), dst, dest_utf16.len());

        SetFileInformationByHandle(
            handle_guard.0,
            FileRenameInfoEx,
            buffer.as_ptr().cast::<c_void>(),
            total_size_u32,
        )
    }
    .context("atomic discovery replace")
}

#[cfg(windows)]
fn replace_file_movefileex(tmp: &Path, dest: &Path) -> Result<()> {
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
        let result = unsafe { MoveFileExW(PCWSTR(tmp_w.as_ptr()), PCWSTR(dest_w.as_ptr()), flags) };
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
        return Err(err).context("atomic file replace");
    }
    unreachable!("replace attempts exhausted");
}

#[cfg(not(windows))]
fn replace_file_movefileex(tmp: &Path, dest: &Path) -> Result<()> {
    fs::rename(tmp, dest)?;
    Ok(())
}
