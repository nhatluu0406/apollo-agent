//! Real keyboard input for the focused native window, and what the window thread reports.
//!
//! Every key goes through `SendInput`, so it reaches the window exactly as a key on the keyboard
//! does. Keys are only sent while the expected window is in the foreground, so a test never types
//! into another program.

use std::time::{Duration, Instant};

use tauri::WebviewWindow;
use windows_sys::Win32::Foundation::{HWND, LPARAM};
use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEINPUT, VIRTUAL_KEY,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GetAncestor, GetClassNameW, GetCursorPos, GetForegroundWindow,
    GetGUIThreadInfo, GetWindowThreadProcessId, IsWindow, IsWindowVisible, SetCursorPos,
    SetForegroundWindow, WindowFromPoint, GA_ROOT, GUITHREADINFO,
};

pub use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    VK_APPS, VK_CONTROL, VK_ESCAPE, VK_F10, VK_F4, VK_MENU, VK_RETURN, VK_SHIFT, VK_SPACE, VK_TAB,
};

/// `GetGUIThreadInfo` flags while a thread runs a menu loop.
pub const GUI_INMENUMODE: u32 = 0x4;
pub const GUI_SYSTEMMENUMODE: u32 = 0x8;
pub const GUI_POPUPMENUMODE: u32 = 0x10;

const FOREGROUND_TIMEOUT: Duration = Duration::from_secs(10);

pub fn hwnd(window: &WebviewWindow) -> HWND {
    window.hwnd().expect("window handle").0 as HWND
}

pub fn foreground() -> HWND {
    unsafe { GetForegroundWindow() }
}

fn thread_of(window: HWND) -> u32 {
    unsafe { GetWindowThreadProcessId(window, std::ptr::null_mut()) }
}

fn thread_info(window: HWND) -> GUITHREADINFO {
    let mut info: GUITHREADINFO = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
    let ok = unsafe { GetGUIThreadInfo(thread_of(window), &mut info) };
    assert_ne!(ok, 0, "GetGUIThreadInfo");
    info
}

/// Menu-loop flags of the thread that owns `window`.
pub fn menu_flags(window: HWND) -> u32 {
    thread_info(window).flags & (GUI_INMENUMODE | GUI_SYSTEMMENUMODE | GUI_POPUPMENUMODE)
}

/// The window that has the keyboard focus on the thread of `window`, as its top-level window.
pub fn focus_root(window: HWND) -> HWND {
    let focus = thread_info(window).hwndFocus;
    if focus.is_null() {
        return focus;
    }
    unsafe { GetAncestor(focus, GA_ROOT) }
}

fn class_name(window: HWND) -> String {
    let mut class = [0u16; 256];
    let len = unsafe { GetClassNameW(window, class.as_mut_ptr(), class.len() as i32) };
    String::from_utf16_lossy(&class[..len.max(0) as usize])
}

fn process_of(window: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(window, &mut pid) };
    pid
}

fn own_process(window: HWND) -> bool {
    process_of(window) == std::process::id()
}

/// Class and process of `window` for failure messages. Titles are left out: they can name the
/// owner's files.
pub fn describe(window: HWND) -> String {
    if window.is_null() {
        return "no window (locked or switching desktop?)".into();
    }
    let owner = if own_process(window) {
        "this test".to_string()
    } else {
        format!("pid {}", process_of(window))
    };
    format!("{window:?} class {:?}, {owner}", class_name(window))
}

/// Whether `window` still exists.
pub fn exists(window: HWND) -> bool {
    unsafe { IsWindow(window) != 0 }
}

/// The foreground window, once it is a dialog of this process.
pub fn foreground_dialog() -> HWND {
    let deadline = Instant::now() + FOREGROUND_TIMEOUT;
    loop {
        let now = foreground();
        if !now.is_null() && own_process(now) && class_name(now) == "#32770" {
            return now;
        }
        assert!(Instant::now() < deadline, "no dialog in the foreground");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Whether this process shows a popup menu now.
pub fn menu_popup_visible() -> bool {
    let mut found = false;
    unsafe { EnumWindows(Some(find_menu), &mut found as *mut bool as LPARAM) };
    found
}

unsafe extern "system" fn find_menu(window: HWND, found: LPARAM) -> i32 {
    if IsWindowVisible(window) != 0 && own_process(window) && class_name(window) == "#32768" {
        *(found as *mut bool) = true;
        return 0;
    }
    1
}

/// Bring `window` to the foreground as a test setup step.
///
/// Windows lets only the foreground thread change the foreground. The calling thread shares the
/// input state of the current foreground thread for the call, which is the documented way for a
/// helper to hand the foreground to a window. No key or click is sent.
pub fn bring_to_front(window: HWND) -> bool {
    let deadline = Instant::now() + FOREGROUND_TIMEOUT;
    loop {
        if foreground() == window {
            return true;
        }
        unsafe {
            let own = GetCurrentThreadId();
            let current = thread_of(foreground());
            let attached =
                current != 0 && current != own && AttachThreadInput(own, current, 1) != 0;
            BringWindowToTop(window);
            SetForegroundWindow(window);
            if attached {
                AttachThreadInput(own, current, 0);
            }
        }
        if Instant::now() >= deadline {
            return foreground() == window;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn unicode(unit: u16, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: 0,
                wScan: unit,
                dwFlags: KEYEVENTF_UNICODE | if up { KEYEVENTF_KEYUP } else { 0 },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Send `inputs` only while `expected` is the foreground window.
fn send(expected: HWND, inputs: &[INPUT]) {
    let now = foreground();
    assert!(
        now == expected,
        "FOREGROUND LOST: {} has the foreground instead of {expected:?}; no key sent",
        describe(now)
    );
    let sent = unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        )
    };
    assert_eq!(sent as usize, inputs.len(), "SendInput");
    // Let the window thread take the keys before the next step looks at it.
    std::thread::sleep(Duration::from_millis(150));
}

/// Press the keys of `chord` in order, then release them in reverse order.
pub fn chord(expected: HWND, chord: &[VIRTUAL_KEY]) {
    let mut inputs: Vec<INPUT> = chord.iter().map(|vk| key(*vk, false)).collect();
    inputs.extend(chord.iter().rev().map(|vk| key(*vk, true)));
    send(expected, &inputs);
}

/// Bring `expected` back to the front and send `keys`, for cleanup that must not panic over a
/// lost foreground. Returns whether the keys were sent.
#[allow(dead_code)]
pub fn chord_if_possible(expected: HWND, keys: &[VIRTUAL_KEY]) -> bool {
    let front = bring_to_front(expected);
    if front {
        chord(expected, keys);
    }
    front
}

/// Type `text` as characters.
pub fn type_text(expected: HWND, text: &str) {
    let inputs: Vec<INPUT> = text
        .encode_utf16()
        .flat_map(|unit| [unicode(unit, false), unicode(unit, true)])
        .collect();
    send(expected, &inputs);
}

/// Press `vk` without releasing it, and its release, for work that happens in between.
#[allow(dead_code)]
pub fn hold(expected: HWND, vk: VIRTUAL_KEY) {
    send(expected, &[key(vk, false)]);
}

#[allow(dead_code)]
pub fn release(expected: HWND, vk: VIRTUAL_KEY) {
    send(expected, &[key(vk, true)]);
}

/// Screen position of the window's client origin, in physical pixels.
#[allow(dead_code)]
pub fn client_origin(window: HWND) -> (i32, i32) {
    let mut origin = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
    let ok = unsafe { windows_sys::Win32::Graphics::Gdi::ClientToScreen(window, &mut origin) };
    assert!(ok != 0, "ClientToScreen");
    (origin.x, origin.y)
}

fn mouse(flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Move the real pointer to a screen position, as a hand on the mouse would.
///
/// Like a key, the move happens only while `expected` has the foreground. The pointer is left
/// where it lands.
#[allow(dead_code)]
pub fn move_pointer(expected: HWND, x: i32, y: i32) {
    let now = foreground();
    assert!(
        now == expected,
        "FOREGROUND LOST: {} has the foreground instead of {expected:?}; pointer not moved",
        describe(now)
    );
    assert!(unsafe { SetCursorPos(x, y) } != 0, "SetCursorPos");
    std::thread::sleep(Duration::from_millis(200));
}

/// Press and release the left button at the pointer, through `SendInput`.
#[allow(dead_code)]
pub fn click(expected: HWND) {
    // The button goes to the window under the pointer, not to the foreground window.
    let mut at = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
    assert!(unsafe { GetCursorPos(&mut at) } != 0, "GetCursorPos");
    let under = unsafe { GetAncestor(WindowFromPoint(at), GA_ROOT) };
    assert!(
        under == expected,
        "POINTER TARGET: {} is under the pointer instead of {expected:?}; no click sent",
        describe(under)
    );
    send(
        expected,
        &[mouse(MOUSEEVENTF_LEFTDOWN), mouse(MOUSEEVENTF_LEFTUP)],
    );
}
