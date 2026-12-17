//! Native message for failures before the window exists (contract 2.3).

use apollo_desktop::LaunchError;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::Controls::{
    TaskDialogIndirect, TASKDIALOGCONFIG, TASKDIALOG_BUTTON, TDCBF_CLOSE_BUTTON,
    TDF_ALLOW_DIALOG_CANCELLATION, TD_ERROR_ICON,
};
use windows::Win32::UI::WindowsAndMessaging::IDCLOSE;

const COPY_DIAGNOSTICS: i32 = 100;

/// Show the typed failure until the owner closes it.
pub fn show(error: &LaunchError) {
    let message = HSTRING::from(error.message());
    let content = HSTRING::from(format!(
        "{}\n\nCode: {}",
        next_step(error.code()),
        error.code()
    ));
    let buttons = [TASKDIALOG_BUTTON {
        nButtonID: COPY_DIAGNOSTICS,
        pszButtonText: w!("Copy diagnostics"),
    }];
    let mut config = TASKDIALOGCONFIG {
        cbSize: std::mem::size_of::<TASKDIALOGCONFIG>() as u32,
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION,
        pszWindowTitle: w!("Apollo"),
        pszMainInstruction: PCWSTR(message.as_ptr()),
        pszContent: PCWSTR(content.as_ptr()),
        dwCommonButtons: TDCBF_CLOSE_BUTTON,
        nDefaultButton: IDCLOSE.0,
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        ..Default::default()
    };
    config.Anonymous1.pszMainIcon = TD_ERROR_ICON;
    loop {
        let mut pressed = 0;
        let shown = unsafe { TaskDialogIndirect(&config, Some(&mut pressed), None, None) };
        if shown.is_err() || pressed != COPY_DIAGNOSTICS {
            return;
        }
        copy_text(&diagnostics(error));
    }
}

fn next_step(code: &str) -> &'static str {
    match code {
        "desktop_already_open" => "Switch to the Apollo window that is already open.",
        "webview2_missing" => "Install the Microsoft Edge WebView2 Runtime, then open Apollo again.",
        "webview2_user_data_conflict" | "webview2_override_refused" => {
            "Remove the WebView2 setting named above, then open Apollo again."
        }
        "runner_missing" => "Extract the full Apollo folder again, keeping your data folder.",
        "invalid_request" => "Check the data folder path, then open Apollo again.",
        "protocol_major_incompatible"
        | "protocol_minor_unsupported"
        | "schema_version_unsupported" => {
            "Stop the running Apollo runner with its own version of apollo.exe, then open Apollo again."
        }
        code if code.starts_with("profile_") => {
            "Check that the data folder belongs to your Windows account and is not a link."
        }
        _ => "Open Apollo again.",
    }
}

fn diagnostics(error: &LaunchError) -> String {
    format!(
        "Apollo Desktop {}\r\nCode: {}\r\nMessage: {}\r\nDetails: {}",
        env!("CARGO_PKG_VERSION"),
        error.code(),
        error.message(),
        error.details()
    )
}

/// Best effort. The dialog still shows the code when the clipboard is busy.
fn copy_text(text: &str) {
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    unsafe {
        if OpenClipboard(HWND::default()).is_err() {
            return;
        }
        if let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, std::mem::size_of_val(wide.as_slice())) {
            let target = GlobalLock(memory).cast::<u16>();
            let mut owned = false;
            if !target.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), target, wide.len());
                let _ = GlobalUnlock(memory);
                owned = EmptyClipboard().is_ok()
                    && SetClipboardData(u32::from(CF_UNICODETEXT.0), HANDLE(memory.0)).is_ok();
            }
            // The clipboard owns the memory only after a successful set.
            if !owned {
                let _ = GlobalFree(memory);
            }
        }
        let _ = CloseClipboard();
    }
}
