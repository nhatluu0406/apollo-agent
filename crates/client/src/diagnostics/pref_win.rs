#[cfg(windows)]
pub use self::imp::*;

#[cfg(windows)]
mod imp {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use apollo_core::diagnostics::{PrefDecodeError, PrefRecord, PREF_RECORD_LEN};
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{ERROR_SHARING_VIOLATION, HANDLE};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FlushFileBuffers, GetFileSizeEx, ReadFile, SetFilePointerEx, WriteFile,
        FILE_BEGIN, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
        FILE_SHARE_READ, OPEN_EXISTING,
    };

    use crate::error::ClientError;
    use crate::profile::win::{
        create_new_protected_file, verify_link_count_one, verify_owner_and_dacl,
        verify_regular_file, HandleGuard,
    };

    pub fn create_new_pref(path: &Path, bytes: &[u8; PREF_RECORD_LEN]) -> Result<(), ClientError> {
        let mut file = create_new_protected_file(path)?;
        std::io::Write::write_all(&mut file, bytes)
            .map_err(|e| ClientError::api("diagnostics_pref_io", e.to_string()))?;
        file.sync_all()
            .map_err(|e| ClientError::api("diagnostics_pref_io", e.to_string()))?;
        Ok(())
    }

    pub fn open_pref_read_gate(path: &Path) -> Result<HANDLE, ClientError> {
        if !path.exists() {
            return Err(ClientError::api("diagnostics_pref_missing", "missing"));
        }
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                FILE_GENERIC_READ.0,
                FILE_SHARE_READ,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OPEN_REPARSE_POINT,
                None,
            )
        }
        .map_err(|e| map_sharing(e, "diagnostics_pref_sharing", "diagnostics_pref_unreadable"))
    }

    pub fn read_pref_handle(handle: HANDLE) -> Result<PrefRecord, PrefDecodeError> {
        verify_regular_file(handle).map_err(|_| PrefDecodeError::Layout)?;
        verify_owner_and_dacl(handle).map_err(|_| PrefDecodeError::Layout)?;
        verify_link_count_one(handle).map_err(|_| PrefDecodeError::Layout)?;
        let mut buf = [0u8; PREF_RECORD_LEN];
        unsafe {
            let mut size = 0i64;
            GetFileSizeEx(handle, &mut size).map_err(|_| PrefDecodeError::Length)?;
            if size != PREF_RECORD_LEN as i64 {
                return Err(PrefDecodeError::Length);
            }
            SetFilePointerEx(handle, 0, None, FILE_BEGIN).map_err(|_| PrefDecodeError::Length)?;
            let mut read = 0u32;
            ReadFile(handle, Some(&mut buf), Some(&mut read), None)
                .map_err(|_| PrefDecodeError::Length)?;
            if read as usize != PREF_RECORD_LEN {
                return Err(PrefDecodeError::Length);
            }
        }
        PrefRecord::decode(&buf)
    }

    pub fn try_exclusive_update(
        path: &Path,
        state: apollo_core::diagnostics::PrefState,
        writer: apollo_core::diagnostics::PrefWriter,
        updated_utc_secs: u32,
    ) -> Result<PrefRecord, ClientError> {
        use apollo_core::diagnostics::PrefRecord as Rec;

        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0,
                windows::Win32::Storage::FileSystem::FILE_SHARE_MODE(0),
                None,
                OPEN_EXISTING,
                FILE_FLAG_OPEN_REPARSE_POINT,
                None,
            )
        }
        .map_err(|e| map_sharing(e, "diagnostics_pref_sharing", "diagnostics_pref_unreadable"))?;
        let _guard = HandleGuard(handle);
        verify_regular_file(_guard.0)?;
        verify_owner_and_dacl(_guard.0)?;
        verify_link_count_one(_guard.0)?;
        let current = read_pref_handle(_guard.0)
            .map_err(|_| ClientError::api("diagnostics_pref_io", "read before update failed"))?;
        let generation = current
            .generation
            .checked_add(1)
            .ok_or_else(|| ClientError::api("diagnostics_pref_io", "generation overflow"))?;
        let bytes = Rec::encode(state, writer, updated_utc_secs, generation);
        unsafe {
            SetFilePointerEx(_guard.0, 0, None, FILE_BEGIN)
                .map_err(|e| ClientError::api("diagnostics_pref_io", format!("seek: {e}")))?;
            let mut written = 0u32;
            WriteFile(_guard.0, Some(bytes.as_slice()), Some(&mut written), None)
                .map_err(|e| ClientError::api("diagnostics_pref_io", format!("write: {e}")))?;
            if written as usize != bytes.len() {
                return Err(ClientError::api("diagnostics_pref_io", "short write"));
            }
            FlushFileBuffers(_guard.0)
                .map_err(|e| ClientError::api("diagnostics_pref_io", format!("flush: {e}")))?;
            #[cfg(feature = "diag-io-test-hooks")]
            if super::super::test_hooks::PREF_READBACK_MISMATCH
                .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                let injected = current.to_bytes();
                if injected.len() != PREF_RECORD_LEN {
                    return Err(ClientError::api(
                        "diagnostics_pref_io",
                        "injected record length",
                    ));
                }
                SetFilePointerEx(_guard.0, 0, None, FILE_BEGIN)
                    .map_err(|e| ClientError::api("diagnostics_pref_io", format!("seek: {e}")))?;
                let mut injected_written = 0u32;
                WriteFile(
                    _guard.0,
                    Some(injected.as_slice()),
                    Some(&mut injected_written),
                    None,
                )
                .map_err(|e| ClientError::api("diagnostics_pref_io", format!("inject: {e}")))?;
                if injected_written as usize != PREF_RECORD_LEN {
                    return Err(ClientError::api(
                        "diagnostics_pref_io",
                        "injected short write",
                    ));
                }
                FlushFileBuffers(_guard.0)
                    .map_err(|e| ClientError::api("diagnostics_pref_io", format!("flush: {e}")))?;
            }
        }
        let confirmed = read_pref_handle(_guard.0)
            .map_err(|_| ClientError::api("diagnostics_pref_io", "read-back validation failed"))?;
        let expected = Rec {
            state,
            updated_utc_secs,
            writer,
            generation,
        };
        if confirmed != expected {
            return Err(ClientError::api(
                "diagnostics_pref_io",
                "read-back mismatch",
            ));
        }
        Ok(confirmed)
    }

    fn map_sharing(
        err: windows::core::Error,
        sharing: &'static str,
        other: &'static str,
    ) -> ClientError {
        if err.code() == ERROR_SHARING_VIOLATION.to_hresult() {
            ClientError::api(sharing, "sharing violation")
        } else {
            ClientError::api(other, err.to_string())
        }
    }
}
