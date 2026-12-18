//! Log append under the validated On preference gate (Windows). No I/O at worker startup.

#![cfg(windows)]

use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use windows::core::PCWSTR;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    GetFileSizeEx, SetEndOfFile, SetFilePointerEx, WriteFile, FILE_BEGIN,
};
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::Win32::System::IO::CancelSynchronousIo;

use crate::error::ClientError;
use crate::profile::win::{
    create_new_protected_file, create_protected_directory, final_path_by_handle, long_path,
    reject_reparse_point, verify_link_count_one, verify_owner_and_dacl, verify_regular_file,
    HandleGuard,
};

use super::writer::FileWriterConfig;

pub const MAX_SLOT_BYTES: i64 = 1024 * 1024;

/// Win32 `ERROR_OPERATION_ABORTED` as HRESULT (`HRESULT_FROM_WIN32(995)`).
const HRESULT_OPERATION_ABORTED: u32 = 0x8007_03E3;

fn is_operation_aborted_win32(e: &windows::core::Error) -> bool {
    matches!(e.code().0 as u32, HRESULT_OPERATION_ABORTED | 0x0000_03E3)
}

pub(crate) fn is_io_cancelled(err: &ClientError) -> bool {
    err.code() == "diag_io_cancelled"
}

#[derive(Debug)]
pub enum GateWriteError {
    Stopping,
    OperationAborted,
    SlotUnsafe,
    #[allow(dead_code)]
    Io(ClientError),
}

pub struct GatedFileWriter {
    data_root: PathBuf,
    config: FileWriterConfig,
    runner_may_create_logs: bool,
    logs_pin: Option<HandleGuard>,
    logs_final: Option<PathBuf>,
    slot: Option<u32>,
    slot_handle: Option<HandleGuard>,
    slot_offset: i64,
    slots_validated: bool,
}

impl GatedFileWriter {
    pub fn new(data_root: PathBuf, config: FileWriterConfig, runner_may_create_logs: bool) -> Self {
        Self {
            data_root,
            config,
            runner_may_create_logs,
            logs_pin: None,
            logs_final: None,
            slot: None,
            slot_handle: None,
            slot_offset: 0,
            slots_validated: false,
        }
    }

    pub fn close_active_slot(&mut self) {
        self.slot_handle = None;
        self.slot_offset = 0;
    }

    pub fn append_line(
        &mut self,
        line: &[u8],
        stopping: &Arc<AtomicBool>,
    ) -> Result<(), GateWriteError> {
        if stopping.load(Ordering::SeqCst) {
            return Err(GateWriteError::Stopping);
        }
        #[cfg(feature = "diag-io-test-hooks")]
        if super::test_hooks::BLOCKING_PIPE.load(Ordering::SeqCst) {
            write_blocking_pipe(line, stopping)?;
            return Ok(());
        }
        self.ensure_logs_pin(stopping)?;
        if stopping.load(Ordering::SeqCst) {
            return Err(GateWriteError::Stopping);
        }
        self.ensure_slot(stopping)?;
        if stopping.load(Ordering::SeqCst) {
            return Err(GateWriteError::Stopping);
        }
        if self.slot_offset.saturating_add(line.len() as i64) > MAX_SLOT_BYTES {
            self.rotate_slot(stopping)?;
        }
        if stopping.load(Ordering::SeqCst) {
            return Err(GateWriteError::Stopping);
        }
        let active = self.slot_handle.as_ref().expect("slot").0;
        write_all_handle(active, self.slot_offset, line).map_err(map_write_err)?;
        self.slot_offset = self.slot_offset.saturating_add(line.len() as i64);
        Ok(())
    }

    fn ensure_logs_pin(&mut self, stopping: &Arc<AtomicBool>) -> Result<(), GateWriteError> {
        if stopping.load(Ordering::SeqCst) {
            return Err(GateWriteError::Stopping);
        }
        if self.logs_pin.is_some() {
            return Ok(());
        }
        let logs_path = self.data_root.join("logs");
        let pin = match open_logs_directory_pin(&logs_path) {
            Ok(handle) => HandleGuard(handle),
            Err(_) if self.runner_may_create_logs => {
                create_protected_directory(&logs_path).map_err(GateWriteError::Io)?;
                HandleGuard(open_logs_directory_pin(&logs_path).map_err(GateWriteError::Io)?)
            }
            Err(_) => return Err(GateWriteError::SlotUnsafe),
        };
        reject_reparse_point(pin.0).map_err(GateWriteError::Io)?;
        verify_owner_and_dacl(pin.0).map_err(GateWriteError::Io)?;
        let final_path = final_path_by_handle(pin.0).map_err(GateWriteError::Io)?;
        let expected = long_path(&logs_path).map_err(GateWriteError::Io)?;
        if !paths_same(&expected, &final_path) {
            return Err(GateWriteError::SlotUnsafe);
        }
        self.logs_final = Some(final_path);
        self.logs_pin = Some(pin);
        Ok(())
    }

    fn ensure_slot(&mut self, stopping: &Arc<AtomicBool>) -> Result<(), GateWriteError> {
        if stopping.load(Ordering::SeqCst) {
            return Err(GateWriteError::Stopping);
        }
        if self.slot_handle.is_some() {
            return Ok(());
        }
        self.validate_all_slots_under_cap(stopping)?;
        let slot = self.pick_resume_slot()?;
        self.open_slot(slot)?;
        Ok(())
    }

    fn validate_all_slots_under_cap(
        &mut self,
        stopping: &Arc<AtomicBool>,
    ) -> Result<(), GateWriteError> {
        if stopping.load(Ordering::SeqCst) {
            return Err(GateWriteError::Stopping);
        }
        if self.slots_validated {
            return Ok(());
        }
        let logs_final = self.logs_final.as_ref().expect("logs").clone();
        for index in 0..self.config.slots {
            let name = slot_name(self.config.prefix, index);
            match open_existing_slot(&logs_final, &name) {
                Ok((handle, size)) => {
                    if size > MAX_SLOT_BYTES {
                        truncate_handle(handle).map_err(GateWriteError::Io)?;
                    }
                    unsafe {
                        let _ = windows::Win32::Foundation::CloseHandle(handle);
                    }
                }
                Err(e) if is_io_cancelled(&e) => return Err(GateWriteError::OperationAborted),
                Err(e) if e.code() == "log_slot_unsafe" => return Err(GateWriteError::SlotUnsafe),
                Err(e) if e.code() == "diag_slot_missing" => {}
                Err(_) => return Err(GateWriteError::SlotUnsafe),
            }
        }
        self.slots_validated = true;
        Ok(())
    }

    fn pick_resume_slot(&self) -> Result<u32, GateWriteError> {
        let logs_final = self.logs_final.as_ref().expect("logs");
        let mut best = 0u32;
        let mut best_mtime = None;
        for index in 0..self.config.slots {
            let name = slot_name(self.config.prefix, index);
            if let Ok((handle, _)) = open_existing_slot(logs_final, &name) {
                let _guard = HandleGuard(handle);
                let path = logs_final.join(&name);
                let mtime = std::fs::metadata(path).ok().and_then(|m| m.modified().ok());
                if best_mtime.map(|b| mtime > Some(b)).unwrap_or(true) {
                    best_mtime = mtime;
                    best = index;
                }
            }
        }
        Ok(best)
    }

    fn open_slot(&mut self, index: u32) -> Result<(), GateWriteError> {
        let logs_final = self.logs_final.as_ref().expect("logs").clone();
        let name = slot_name(self.config.prefix, index);
        let path = logs_final.join(&name);
        let handle = open_or_create_slot(&path, &name, &logs_final).map_err(map_open_slot_err)?;
        let mut size = 0i64;
        unsafe {
            GetFileSizeEx(handle, &mut size).map_err(|e| {
                GateWriteError::Io(ClientError::api("diag_io", format!("size: {e}")))
            })?;
        }
        if size > MAX_SLOT_BYTES {
            truncate_handle(handle).map_err(GateWriteError::Io)?;
            size = 0;
        }
        self.slot = Some(index);
        self.slot_offset = size.max(0);
        self.slot_handle = Some(HandleGuard(handle));
        Ok(())
    }

    fn rotate_slot(&mut self, stopping: &Arc<AtomicBool>) -> Result<(), GateWriteError> {
        if stopping.load(Ordering::SeqCst) {
            return Err(GateWriteError::Stopping);
        }
        self.slot_handle = None;
        let next = self.slot.unwrap_or(0).wrapping_add(1) % self.config.slots;
        self.open_slot(next)?;
        let handle = self.slot_handle.as_ref().expect("slot").0;
        truncate_handle(handle).map_err(GateWriteError::Io)?;
        self.slot_offset = 0;
        Ok(())
    }
}

fn slot_name(prefix: &str, index: u32) -> String {
    format!("{prefix}.{index}.jsonl")
}

fn open_or_create_slot(path: &Path, name: &str, logs_final: &Path) -> Result<HANDLE, ClientError> {
    #[cfg(feature = "diag-io-test-hooks")]
    if let Some(sentinel) = super::test_hooks::take_slot_race_sentinel() {
        let _ = std::fs::hard_link(&sentinel, path);
    }
    if let Ok(file) = create_new_protected_file(path) {
        let handle = HANDLE(file.as_raw_handle() as _);
        std::mem::forget(file);
        if let Err(e) = validate_slot_handle(handle, name, logs_final) {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(handle);
            }
            return Err(e);
        }
        return Ok(handle);
    }
    open_existing_slot(logs_final, name).map(|(h, _)| h)
}

fn open_existing_slot(logs_final: &Path, name: &str) -> Result<(HANDLE, i64), ClientError> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
        FILE_SHARE_MODE, OPEN_EXISTING,
    };

    let path = logs_final.join(name);
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let handle = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0,
            FILE_SHARE_MODE(0),
            None,
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )
    }
    .map_err(|e| {
        if is_operation_aborted_win32(&e) {
            ClientError::api("diag_io_cancelled", "open slot")
        } else if e.code().0 as u32 == 0x80070002 {
            ClientError::api("diag_slot_missing", "slot absent")
        } else {
            ClientError::api("log_slot_unsafe", e.to_string())
        }
    })?;
    if let Err(e) = validate_slot_handle(handle, name, logs_final) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(handle);
        }
        return Err(e);
    }
    let mut size = 0i64;
    unsafe {
        GetFileSizeEx(handle, &mut size).map_err(|e| map_io_cancel(e, "size"))?;
    }
    Ok((handle, size))
}

fn validate_slot_handle(
    handle: HANDLE,
    expected_name: &str,
    logs_final: &Path,
) -> Result<(), ClientError> {
    verify_regular_file(handle)?;
    verify_owner_and_dacl(handle)?;
    verify_link_count_one(handle)?;
    let final_path = final_path_by_handle(handle)?;
    if final_path.parent() != Some(logs_final) {
        return Err(ClientError::api("log_slot_unsafe", "slot outside logs"));
    }
    if final_path.file_name().and_then(|n| n.to_str()) != Some(expected_name) {
        return Err(ClientError::api("log_slot_unsafe", "slot name mismatch"));
    }
    Ok(())
}

fn truncate_handle(handle: HANDLE) -> Result<(), ClientError> {
    unsafe {
        SetFilePointerEx(handle, 0, None, FILE_BEGIN)
            .map_err(|e| ClientError::api("diag_io", format!("seek: {e}")))?;
        SetEndOfFile(handle).map_err(|e| ClientError::api("diag_io", format!("eof: {e}")))?;
    }
    Ok(())
}

fn write_all_handle(handle: HANDLE, offset: i64, bytes: &[u8]) -> Result<(), ClientError> {
    unsafe {
        SetFilePointerEx(handle, offset, None, FILE_BEGIN).map_err(|e| map_io_cancel(e, "seek"))?;
        let mut written = 0u32;
        WriteFile(handle, Some(bytes), Some(&mut written), None)
            .map_err(|e| map_io_cancel(e, "write"))?;
        if written as usize != bytes.len() {
            return Err(ClientError::api("diag_io", "short write"));
        }
    }
    Ok(())
}

fn map_io_cancel(e: windows::core::Error, op: &str) -> ClientError {
    if is_operation_aborted_win32(&e) {
        ClientError::api("diag_io_cancelled", op)
    } else {
        ClientError::api("diag_io", format!("{op}: {e}"))
    }
}

fn map_open_slot_err(e: ClientError) -> GateWriteError {
    if is_io_cancelled(&e) {
        GateWriteError::OperationAborted
    } else if e.code() == "log_slot_unsafe" {
        GateWriteError::SlotUnsafe
    } else {
        GateWriteError::Io(e)
    }
}

fn paths_same(expected: &Path, canonical: &Path) -> bool {
    fn norm(path: &Path) -> String {
        let mut text = path.to_string_lossy().replace('/', "\\");
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            text = rest.to_string();
        }
        while text.ends_with('\\') && text.len() > 3 {
            text.pop();
        }
        text
    }
    norm(expected).eq_ignore_ascii_case(&norm(canonical))
}

fn open_logs_directory_pin(path: &Path) -> Result<HANDLE, ClientError> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ,
        FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            FILE_GENERIC_READ.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )
    }
    .map_err(|e| ClientError::api("log_dir_unsafe", e.to_string()))
}

fn map_write_err(err: ClientError) -> GateWriteError {
    if is_io_cancelled(&err) {
        GateWriteError::OperationAborted
    } else {
        GateWriteError::Io(err)
    }
}

#[cfg(feature = "diag-io-test-hooks")]
fn write_blocking_pipe(line: &[u8], stopping: &Arc<AtomicBool>) -> Result<(), GateWriteError> {
    use super::test_hooks::{DIAG_TEST_PIPE_NAME, PIPE_IO_PENDING};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_GENERIC_WRITE, FILE_SHARE_READ, OPEN_EXISTING,
    };

    if stopping.load(Ordering::SeqCst) {
        return Err(GateWriteError::Stopping);
    }
    let wide: Vec<u16> = DIAG_TEST_PIPE_NAME.encode_utf16().chain([0]).collect();
    let handle = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            FILE_GENERIC_WRITE.0,
            FILE_SHARE_READ,
            None,
            OPEN_EXISTING,
            windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    }
    .map_err(|e| GateWriteError::Io(ClientError::api("diag_io", format!("pipe open: {e}"))))?;
    let _guard = HandleGuard(handle);
    PIPE_IO_PENDING.store(true, Ordering::SeqCst);
    let mut buf = line.to_vec();
    if buf.len() < 512 * 1024 {
        buf.resize(512 * 1024, b'x');
    }
    write_pipe_no_seek(handle, &buf).map_err(map_write_err)?;
    Ok(())
}

#[cfg(feature = "diag-io-test-hooks")]
fn write_pipe_no_seek(handle: HANDLE, bytes: &[u8]) -> Result<(), ClientError> {
    unsafe {
        let mut written = 0u32;
        WriteFile(handle, Some(bytes), Some(&mut written), None)
            .map_err(|e| map_io_cancel(e, "pipe write"))?;
        if written as usize != bytes.len() {
            return Err(ClientError::api("diag_io", "short pipe write"));
        }
    }
    Ok(())
}

pub fn cancel_wait_join(join: std::thread::JoinHandle<()>) {
    use std::os::windows::io::AsRawHandle;

    while !join.is_finished() {
        let raw = join.as_raw_handle();
        unsafe {
            let _ = CancelSynchronousIo(HANDLE(raw as _));
            let _ = WaitForSingleObject(HANDLE(raw as _), 20);
        }
    }
    let _ = join.join();
}
