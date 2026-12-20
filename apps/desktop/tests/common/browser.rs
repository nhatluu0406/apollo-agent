//! The command line of a running WebView2 browser process and the elevation of this process.
//!
//! Callers print only typed status and allowlisted switch names, never the line itself.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;

fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

/// Split a command line with the Windows rules Chromium itself uses (`CommandLineToArgvW`).
pub fn windows_arguments(line: &str) -> Result<Vec<String>, String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::UI::Shell::CommandLineToArgvW;

    /// Frees the argument array on every path.
    struct Argv(*mut windows_sys::core::PWSTR);
    impl Drop for Argv {
        fn drop(&mut self) {
            unsafe { LocalFree(self.0.cast()) };
        }
    }

    // An empty line would make Windows return this test's own executable instead.
    if line.is_empty() {
        return Ok(Vec::new());
    }
    let input = wide(line);
    let mut count = 0i32;
    // SAFETY: `input` is NUL-terminated and outlives the call.
    let argv = unsafe { CommandLineToArgvW(input.as_ptr(), &mut count) };
    if argv.is_null() {
        return Err("parse browser command line: CommandLineToArgvW failed".into());
    }
    let argv = Argv(argv);
    let count = usize::try_from(count).map_err(|_| "parse browser command line: negative count")?;
    let mut arguments = Vec::with_capacity(count);
    for index in 0..count {
        // SAFETY: Windows returned `count` entries, each NUL-terminated. No argument can be
        // longer than the input, which bounds the scan.
        let units = unsafe {
            let argument = *argv.0.add(index);
            if argument.is_null() {
                return Err("parse browser command line: missing argument".into());
            }
            let length = (0..input.len())
                .find(|&at| *argument.add(at) == 0)
                .ok_or("parse browser command line: unterminated argument")?;
            std::slice::from_raw_parts(argument, length)
        };
        arguments.push(String::from_utf16_lossy(units));
    }
    Ok(arguments)
}

/// The 32,767-character Windows command line limit plus its terminator, after the header.
pub const COMMAND_LINE_CAP: usize = std::mem::size_of::<
    windows_sys::Win32::Foundation::UNICODE_STRING,
>() + 32_768 * std::mem::size_of::<u16>();

/// The full command line of a running process, as Windows recorded it at creation.
pub fn command_line(pid: u32) -> Result<String, String> {
    use windows_sys::Wdk::System::Threading::{
        NtQueryInformationProcess, ProcessCommandLineInformation,
    };
    use windows_sys::Win32::Foundation::{
        CloseHandle, HANDLE, STATUS_BUFFER_OVERFLOW, STATUS_BUFFER_TOO_SMALL,
        STATUS_INFO_LENGTH_MISMATCH, UNICODE_STRING,
    };
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    /// Closes the process handle on every path.
    struct Process(HANDLE);
    impl Drop for Process {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }

    // SAFETY: plain Win32 call; the handle is checked before use.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return Err(format!(
            "open browser process: {}",
            std::io::Error::last_os_error()
        ));
    }
    let process = Process(process);
    let mut needed = 0u32;
    // SAFETY: a zero-length query writes only `needed`.
    let status = unsafe {
        NtQueryInformationProcess(
            process.0,
            ProcessCommandLineInformation,
            std::ptr::null_mut(),
            0,
            &mut needed,
        )
    };
    if ![
        STATUS_INFO_LENGTH_MISMATCH,
        STATUS_BUFFER_TOO_SMALL,
        STATUS_BUFFER_OVERFLOW,
    ]
    .contains(&status)
    {
        return Err(format!("command line size query: NTSTATUS {status:#x}"));
    }
    let needed = needed as usize;
    let header = std::mem::size_of::<UNICODE_STRING>();
    if !(header..=COMMAND_LINE_CAP).contains(&needed) {
        return Err(format!(
            "command line size query: {needed} bytes, outside {header}..={COMMAND_LINE_CAP}"
        ));
    }
    // u64 storage keeps the UNICODE_STRING header aligned.
    let mut buffer = vec![0u64; needed.div_ceil(8)];
    let mut returned = 0u32;
    // SAFETY: Windows writes at most the stated capacity of the owned buffer.
    let status = unsafe {
        NtQueryInformationProcess(
            process.0,
            ProcessCommandLineInformation,
            buffer.as_mut_ptr().cast(),
            (buffer.len() * 8) as u32,
            &mut returned,
        )
    };
    drop(process);
    if status < 0 {
        return Err(format!("command line query: NTSTATUS {status:#x}"));
    }
    command_line_text(&buffer, returned as usize)
}

/// Read the `UNICODE_STRING` that a command line query wrote into `buffer`.
///
/// This is the only place that follows the returned pointer. It accepts the result only when
/// the header and the whole string lie inside the `returned` bytes of `buffer`, and the string
/// is UTF-16 aligned with an even length. Errors report sizes, never content.
pub fn command_line_text(buffer: &[u64], returned: usize) -> Result<String, String> {
    use windows_sys::Win32::Foundation::UNICODE_STRING;

    let capacity = std::mem::size_of_val(buffer);
    let header_size = std::mem::size_of::<UNICODE_STRING>();
    if !(header_size..=capacity).contains(&returned) {
        return Err(format!(
            "command line query returned {returned} bytes for a {capacity}-byte buffer"
        ));
    }
    // SAFETY: at least `header_size` initialised bytes, and u64 storage aligns the header.
    let header = unsafe { buffer.as_ptr().cast::<UNICODE_STRING>().read() };
    let length = usize::from(header.Length);
    if length == 0 {
        return Ok(String::new());
    }
    let base = buffer.as_ptr() as usize;
    let start = header.Buffer as usize;
    let malformed = |reason: &str| Err(format!("malformed command line result: {reason}"));
    if header.Buffer.is_null() {
        return malformed("null string");
    }
    if !length.is_multiple_of(2) || header.MaximumLength < header.Length {
        return malformed("inconsistent lengths");
    }
    if !start.is_multiple_of(std::mem::align_of::<u16>()) {
        return malformed("unaligned string");
    }
    let Some(end) = start.checked_add(length) else {
        return malformed("string overflows");
    };
    if start < base + header_size || end > base + returned {
        return malformed("string outside the returned bytes");
    }
    // SAFETY: the range was checked against the initialised bytes of `buffer`. The pointer is
    // derived from `buffer` itself, not from the returned address.
    let units = unsafe {
        let first = buffer.as_ptr().cast::<u8>().add(start - base).cast::<u16>();
        std::slice::from_raw_parts(first, length / 2)
    };
    Ok(String::from_utf16_lossy(units))
}

/// How this process runs, as WebView2 sees it. WebView2 documents that elevated apps ignore
/// browser flags set through the environment, which decides whether an environment-delivered
/// switch can reach the browser at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Elevation {
    pub elevated: bool,
    /// `TokenElevationType`: 1 default (no split token), 2 full, 3 limited.
    pub kind: i32,
}

impl std::fmt::Display for Elevation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let kind = match self.kind {
            1 => "default",
            2 => "full",
            3 => "limited",
            _ => "unknown",
        };
        write!(f, "elevated {}, token {kind}", self.elevated)
    }
}

/// The elevation of this process token.
pub fn elevation() -> Result<Elevation, String> {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{
        GetTokenInformation, TokenElevation, TokenElevationType, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    struct Token(HANDLE);
    impl Drop for Token {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }

    let mut token = std::ptr::null_mut();
    // SAFETY: the pseudo handle needs no closing; the token handle is closed by `Token`.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(format!(
            "open process token: {}",
            std::io::Error::last_os_error()
        ));
    }
    let token = Token(token);
    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut kind = 0i32;
    let mut returned = 0u32;
    // SAFETY: each buffer is owned and its exact size is passed.
    let ok = unsafe {
        GetTokenInformation(
            token.0,
            TokenElevation,
            std::ptr::addr_of_mut!(elevation).cast(),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        ) != 0
            && GetTokenInformation(
                token.0,
                TokenElevationType,
                std::ptr::addr_of_mut!(kind).cast(),
                std::mem::size_of::<i32>() as u32,
                &mut returned,
            ) != 0
    };
    if !ok {
        return Err(format!(
            "token elevation: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(Elevation {
        elevated: elevation.TokenIsElevated != 0,
        kind,
    })
}
