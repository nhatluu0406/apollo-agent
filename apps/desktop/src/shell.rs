//! L7 — the single native window (contract 2.3 and 4.1).

use std::path::{Path, PathBuf};
use std::sync::mpsc;

use tauri::webview::{NewWindowResponse, PermissionResponse};
use tauri::{
    App, Context, Manager, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent, Wry,
};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{SC_KEYMENU, WM_NCDESTROY, WM_SYSCOMMAND};

use crate::bridge::{self, Bridge};
use crate::webview2::{effective_user_data_folder, same_folder};
use crate::{DesktopProfile, LaunchError};

/// Window label named by the `desktop-core` capability.
pub(crate) const MAIN_WINDOW: &str = "main";

/// The window never needs the network: Tauri answers the pages, the IPC and the isolation frame inside
/// the process. Without the host rule, WebView2 connects to the target of an external navigation, and
/// sends its request, before `on_navigation` can cancel it. The feature list repeats the Wry default,
/// which any explicit value replaces.
const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
     --host-resolver-rules=\"MAP * ~NOTFOUND\"";

/// The bundled pages, security configuration and command permissions.
pub fn context() -> Context<Wry> {
    tauri::generate_context!()
}

/// Create the window on the validated folder, then show it once the folder is confirmed.
///
/// Returns the folder reported by the live WebView2 environment.
pub fn open(
    context: Context<Wry>,
    profile: &DesktopProfile,
    bridge: Bridge,
) -> Result<(App, PathBuf), LaunchError> {
    open_inner(context, profile, bridge, None)
}

/// Test-only V11 capture hook: opens the exact production window with `--log-net-log` appended to
/// its explicit WebView2 options. Not reachable from `apollo-desktop.exe` (`main.rs` calls only
/// [`open`], with no flag, environment variable or configuration path to enable capture).
#[doc(hidden)]
pub fn open_with_netlog_for_test(
    context: Context<Wry>,
    profile: &DesktopProfile,
    bridge: Bridge,
    netlog: &Path,
) -> Result<(App, PathBuf), LaunchError> {
    open_inner(context, profile, bridge, Some(netlog))
}

fn browser_args(netlog: Option<&Path>) -> Result<String, LaunchError> {
    let Some(path) = netlog else {
        return Ok(BROWSER_ARGS.to_string());
    };
    if !path.is_absolute() {
        return Err(start_failed("netlog capture path must be absolute"));
    }
    let text = path.to_string_lossy();
    if text.is_empty() || text.chars().any(|c| matches!(c, '"' | '\r' | '\n' | '\0')) {
        return Err(start_failed(
            "netlog capture path contains invalid characters",
        ));
    }
    Ok(format!("{BROWSER_ARGS} --log-net-log=\"{text}\""))
}

fn open_inner(
    context: Context<Wry>,
    profile: &DesktopProfile,
    bridge: Bridge,
    netlog: Option<&Path>,
) -> Result<(App, PathBuf), LaunchError> {
    let args = browser_args(netlog)?;
    let bridge = bridge.with_diagnostics(profile.diagnostics());
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(bridge)
        .invoke_handler(bridge::handler())
        .build(context)
        .map_err(start_failed)?;
    let window = WebviewWindowBuilder::new(&app, MAIN_WINDOW, WebviewUrl::App("index.html".into()))
        .title("Apollo")
        .inner_size(1180.0, 760.0)
        .min_inner_size(720.0, 480.0)
        .visible(false)
        .data_directory(profile.user_data_folder().to_path_buf())
        .additional_browser_args(&args)
        .disable_drag_drop_handler()
        .devtools(false)
        .general_autofill_enabled(false)
        .on_navigation(is_bundled_origin)
        .on_new_window(|_, _| NewWindowResponse::Deny)
        .on_download(|_, _| false)
        .on_permission_request(|_, _| PermissionResponse::Deny)
        .build()
        .map_err(start_failed)?;

    let effective = harden_and_inspect(&window)?;
    if !same_folder(&effective, profile.user_data_folder()) {
        return Err(LaunchError::typed(
            "webview2_user_data_conflict",
            "WebView2 did not use the Apollo data folder",
        ));
    }
    let handle = app.handle().clone();
    window.on_window_event(move |event| {
        let bridge = handle.state::<Bridge>();
        match event {
            WindowEvent::Focused(focused) => bridge.window_focused(*focused),
            // Windows reports a minimized window with an empty client area.
            WindowEvent::Resized(size) => {
                bridge.window_minimized(size.width == 0 && size.height == 0)
            }
            _ => {}
        }
    });
    let hwnd = HWND(window.hwnd().map_err(start_failed)?.0);
    keep_keyboard_menu_closed(hwnd)?;
    window.show().map_err(start_failed)?;
    window.set_focus().map_err(start_failed)?;
    bridge::start_live(app.handle());
    Ok((app, effective))
}

/// Subclass id of [`ignore_bare_key_menu`].
const KEY_MENU_SUBCLASS: usize = 1;

/// A bare Alt or F10 must not put the window into its menu loop.
///
/// In that loop WebView2 holds back its work for the host until the loop ends, so the page and the
/// IPC wait for another key or a click although nothing is shown. Alt+Space still opens the
/// system menu, and the page still receives every key.
fn keep_keyboard_menu_closed(hwnd: HWND) -> Result<(), LaunchError> {
    // Runs on the window thread, which `open` is called on.
    let set = unsafe { SetWindowSubclass(hwnd, Some(ignore_bare_key_menu), KEY_MENU_SUBCLASS, 0) };
    if set.as_bool() {
        Ok(())
    } else {
        Err(start_failed("the window keyboard handler could not be set"))
    }
}

unsafe extern "system" fn ignore_bare_key_menu(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    if is_bare_key_menu(msg, wparam.0, lparam.0) {
        return LRESULT(0);
    }
    if msg == WM_NCDESTROY {
        let _ = RemoveWindowSubclass(hwnd, Some(ignore_bare_key_menu), KEY_MENU_SUBCLASS);
    }
    DefSubclassProc(hwnd, msg, wparam, lparam)
}

/// `SC_KEYMENU` carries the typed character, or zero for Alt or F10 alone.
fn is_bare_key_menu(msg: u32, wparam: usize, lparam: isize) -> bool {
    msg == WM_SYSCOMMAND && wparam & 0xFFF0 == SC_KEYMENU as usize && lparam == 0
}

fn harden_and_inspect(window: &WebviewWindow) -> Result<PathBuf, LaunchError> {
    let (sender, receiver) = mpsc::channel();
    window
        .with_webview(move |webview| {
            let result = unsafe {
                webview
                    .controller()
                    .CoreWebView2()
                    .and_then(|core| core.Settings())
                    .and_then(|settings| settings.SetAreDefaultContextMenusEnabled(false))
            }
            .map_err(start_failed)
            .and_then(|()| effective_user_data_folder(&webview.environment()));
            let _ = sender.send(result);
        })
        .map_err(start_failed)?;
    receiver.recv().map_err(start_failed)?
}

/// Wry serves the bundled pages from this origin on Windows.
pub(crate) fn is_bundled_origin(url: &Url) -> bool {
    url.scheme() == "http" && url.host_str() == Some("tauri.localhost") && url.port().is_none()
}

fn start_failed(err: impl std::fmt::Display) -> LaunchError {
    LaunchError::typed(
        "webview2_start_failed",
        format!("the Apollo window could not open: {err}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_bundled_origin_is_navigable() {
        let allowed = |url: &str| is_bundled_origin(&Url::parse(url).unwrap());
        assert!(allowed("http://tauri.localhost/index.html#/home"));
        assert!(!allowed("https://example.com/"));
        assert!(!allowed("http://tauri.localhost.example.com/"));
        assert!(!allowed("http://tauri.localhost:8080/"));
        assert!(!allowed("file:///C:/Windows/win.ini"));
    }

    #[test]
    fn only_a_bare_key_menu_is_ignored() {
        let key_menu = SC_KEYMENU as usize;
        assert!(is_bare_key_menu(WM_SYSCOMMAND, key_menu, 0));
        // The low four bits are used by the system.
        assert!(is_bare_key_menu(WM_SYSCOMMAND, key_menu | 0x3, 0));
        // Alt+Space opens the system menu. Alt with a character keeps its default handling.
        assert!(!is_bare_key_menu(WM_SYSCOMMAND, key_menu, 0x20));
        assert!(!is_bare_key_menu(WM_SYSCOMMAND, key_menu, 'f' as isize));
        assert!(!is_bare_key_menu(WM_SYSCOMMAND, 0xF060, 0), "SC_CLOSE");
        assert!(!is_bare_key_menu(WM_NCDESTROY, key_menu, 0));
    }

    #[test]
    fn browser_args_never_adds_netlog_for_shipped_open_and_validates_test_path() {
        let shipped = browser_args(None).expect("shipped args");
        assert_eq!(shipped, BROWSER_ARGS);
        assert!(!shipped.contains("--log-net-log"));

        let valid = Path::new(r"C:\Temp\netlog-app.json");
        let captured = browser_args(Some(valid)).expect("test capture args");
        assert!(captured.starts_with(BROWSER_ARGS));
        assert!(captured.ends_with(r#" --log-net-log="C:\Temp\netlog-app.json""#));

        assert!(browser_args(Some(Path::new("relative.json"))).is_err());
        assert!(browser_args(Some(Path::new(
            r#"C:\Temp\bad" --remote-debugging-port=9222"#
        )))
        .is_err());
        assert!(browser_args(Some(Path::new("C:\\Temp\\bad\n.json"))).is_err());
    }
}
