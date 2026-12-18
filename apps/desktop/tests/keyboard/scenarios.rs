//! Real keys on the focused native window. No scenario sends a recovery key or click: after each
//! key sequence the bridge must answer within [`ANSWER`].

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use apollo_desktop::{shell, Bridge, DesktopProfile};
use serde_json::{json, Value};
use tauri::{Manager, RunEvent, WindowEvent};

use crate::common::native::{own_dialogs, FileDialog};
use crate::input::{
    self, VK_APPS, VK_CONTROL, VK_ESCAPE, VK_F10, VK_F4, VK_MENU, VK_RETURN, VK_SHIFT, VK_SPACE,
    VK_TAB,
};
use crate::page::{attached_to_fixture, bridge_context, with_window, Page, Scenario};

pub const ALL: &[Scenario] = &[
    ("alt_and_f10_leave_the_bridge_answering", alt_and_f10),
    ("alt_space_still_opens_the_system_menu", alt_space),
    (
        "shift_f10_and_menu_key_reach_the_page_context_menu",
        shift_f10,
    ),
    ("alt_f4_closes_the_window", alt_f4),
    ("tab_and_shortcuts_reach_the_page", tab_and_shortcuts),
    ("folder_dialog_by_keyboard", folder_dialog),
    ("file_dialog_by_keyboard", file_dialog),
];

/// Bound for one bridge answer after a key sequence. A healthy answer took about 12 ms here; the
/// bound only separates an answer from a stall and is no response-time target.
const ANSWER: Duration = Duration::from_secs(2);

/// The window in the foreground, or a failure that names the window that has it instead.
fn take_foreground(hwnd: isize) {
    assert!(
        input::bring_to_front(hwnd as _),
        "FOREGROUND UNAVAILABLE: the window did not take the foreground, {} has it. The keyboard \
         scenarios need an unlocked desktop that no one else uses during the run",
        input::describe(input::foreground())
    );
}

/// The window still has the foreground and the keyboard focus after `after`.
fn kept_foreground(hwnd: isize, after: &str) {
    let window = hwnd as _;
    let now = input::foreground();
    assert!(
        now == window,
        "FOREGROUND LOST after {after}: {} has the foreground",
        input::describe(now)
    );
    assert_eq!(input::focus_root(window), window, "{after}: keyboard focus");
}

/// The window of a fixture-attached Desktop, in the foreground, with the page recording its keys.
fn focused(dir: &Path, scenario: impl FnOnce(&Page, isize) + Send + 'static) {
    let (_runtime, root, _fixture, generation) = attached_to_fixture(dir);
    with_window(&root, bridge_context(), generation, move |page| {
        let hwnd = input::hwnd(&page.window);
        take_foreground(hwnd as isize);
        page.eval(
            "void (window.__keys = [], ['keydown', 'keyup'].forEach((type) =>
               addEventListener(type, (e) => window.__keys.push(type + ':' + e.key), true)))",
        );
        scenario(&page, hwnd as isize);
    });
}

/// `attach_get` answers within [`ANSWER`] and the window is out of any menu loop.
fn answers(page: &Page, hwnd: isize, after: &str) {
    let started = Instant::now();
    let answer = catch_unwind(AssertUnwindSafe(|| {
        let id = page.start_invoke("attach_get", json!({}));
        page.answer_within(id, ANSWER)
    }));
    let took = started.elapsed();
    let flags = input::menu_flags(hwnd as _);
    let Ok(answer) = answer else {
        panic!(
            "IPC TIMEOUT after {after}: no attach_get answer within {ANSWER:?} (waited {took:?}); \
             menu loop flags {flags:#x}, foreground {}",
            input::describe(input::foreground())
        );
    };
    assert!(answer["ok"]["state"].is_string(), "{after}: {answer}");
    assert!(
        took < ANSWER,
        "IPC TIMEOUT after {after}: answered after {took:?}"
    );
    assert_eq!(flags, 0, "{after}: menu loop flags {flags:#x}");
    println!("{after}: bridge answered in {took:?}");
}

/// Keys the page received since the last call.
fn page_keys(page: &Page) -> Vec<String> {
    let keys = page.eval("window.__keys.splice(0)");
    serde_json::from_value(keys).unwrap()
}

fn alt_and_f10(dir: &Path) {
    focused(dir, move |page, hwnd| {
        let window = hwnd as _;
        answers(page, hwnd, "focused");
        for (name, key) in [("Alt", VK_MENU), ("F10", VK_F10), ("Alt again", VK_MENU)] {
            input::chord(window, &[key]);
            answers(page, hwnd, name);
            kept_foreground(hwnd, name);
        }
        let keys = page_keys(page);
        assert_eq!(
            keys,
            [
                "keydown:Alt",
                "keyup:Alt",
                "keydown:F10",
                "keyup:F10",
                "keydown:Alt",
                "keyup:Alt"
            ],
            "the page receives the keys"
        );
    });
}

fn alt_space(dir: &Path) {
    focused(dir, |page, hwnd| {
        let window = hwnd as _;
        input::chord(window, &[VK_MENU, VK_SPACE]);
        let deadline = Instant::now() + ANSWER;
        while !input::menu_popup_visible() {
            assert!(Instant::now() < deadline, "Alt+Space showed no system menu");
            std::thread::sleep(Duration::from_millis(20));
        }
        let flags = input::menu_flags(window);
        assert_ne!(flags & input::GUI_SYSTEMMENUMODE, 0, "{flags:#x}");
        // Escape closes the menu, a second Escape leaves the menu bar state, as in any window.
        for _ in 0..2 {
            if input::menu_flags(window) != 0 {
                input::chord(window, &[VK_ESCAPE]);
            }
        }
        assert!(!input::menu_popup_visible());
        answers(page, hwnd, "Alt+Space, Escape");
        kept_foreground(hwnd, "Alt+Space, Escape");
    });
}

/// Shift+F10 and the Menu key are the keyboard paths to the context menu. Neither is a bare F10, so
/// the focused element gets the same uncancelled `contextmenu` event a right-click gives. WebView2
/// shows no default menu here for either path, so no Escape is needed and the bridge keeps
/// answering.
fn shift_f10(dir: &Path) {
    focused(dir, |page, hwnd| {
        let window = hwnd as _;
        page.eval(
            "(() => {
               document.querySelector('main').insertAdjacentHTML('beforeend', '<button id=\"target\">Target</button>');
               window.__menus = [];
               addEventListener('contextmenu', (e) =>
                 setTimeout(() => window.__menus.push([e.target.id, e.defaultPrevented])));
               document.getElementById('target').focus();
             })()",
        );
        answers(page, hwnd, "focused");
        for (name, keys) in [
            ("Shift+F10", &[VK_SHIFT, VK_F10][..]),
            ("Menu key", &[VK_APPS]),
        ] {
            input::chord(window, keys);
            let deadline = Instant::now() + ANSWER;
            while page.eval("window.__menus.length") == 0 {
                assert!(
                    Instant::now() < deadline,
                    "{name} sent no contextmenu event"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
            assert_eq!(
                page.eval("window.__menus.splice(0)"),
                json!([["target", false]]),
                "{name}"
            );
            assert!(!input::menu_popup_visible(), "{name}: a native menu opened");
            answers(page, hwnd, name);
            kept_foreground(hwnd, name);
            assert_eq!(
                page.eval("document.activeElement?.id ?? null"),
                "target",
                "{name}"
            );
        }
    });
}

/// Alt+F4 closes the window through the normal close path, and the app then ends cleanly. The
/// window event loop runs here instead of in [`with_window`], which ends the app itself.
fn alt_f4(dir: &Path) {
    let (_runtime, root, _fixture, generation) = attached_to_fixture(dir);
    let profile = DesktopProfile::acquire(&root).unwrap();
    let (app, _) = shell::open(bridge_context(), &profile, Bridge::new(generation)).unwrap();
    let handle = app.handle().clone();
    let (sent, sent_at) = channel();
    std::thread::spawn(move || {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let page = Page::of(handle.get_webview_window("main").unwrap());
            page.loaded();
            let hwnd = input::hwnd(&page.window) as isize;
            take_foreground(hwnd);
            answers(&page, hwnd, "focused");
            // The app can end within the pause after the keys, so note the time first.
            let _ = sent.send((hwnd, Instant::now()));
            input::chord(hwnd as _, &[VK_MENU, VK_F4]);
            let deadline = Instant::now() + ANSWER;
            while input::exists(hwnd as _) {
                assert!(Instant::now() < deadline, "Alt+F4 left the window open");
                std::thread::sleep(Duration::from_millis(20));
            }
        }));
        // The app normally ends with the window, before this point.
        if outcome.is_err() {
            handle.exit(1);
        }
    });
    let seen = Arc::new(Mutex::new(Vec::new()));
    let events = Arc::clone(&seen);
    let code = app.run_return(move |_, event| match event {
        RunEvent::WindowEvent {
            event: WindowEvent::CloseRequested { .. },
            ..
        } => events.lock().unwrap().push("close requested"),
        RunEvent::WindowEvent {
            event: WindowEvent::Destroyed,
            ..
        } => events.lock().unwrap().push("destroyed"),
        RunEvent::ExitRequested { code: None, .. } => events.lock().unwrap().push("exit requested"),
        _ => {}
    });
    drop(profile);
    assert_eq!(code, 0, "scenario failed");
    let (hwnd, at) = sent_at.try_recv().expect("the window closed before Alt+F4");
    assert!(!input::exists(hwnd as _), "the window still exists");
    assert_eq!(
        *seen.lock().unwrap(),
        ["close requested", "destroyed", "exit requested"]
    );
    println!(
        "Alt+F4: window closed and app ended {:?} after the keys",
        at.elapsed()
    );
}

fn tab_and_shortcuts(dir: &Path) {
    focused(dir, |page, hwnd| {
        let window = hwnd as _;
        page.eval(
            "void document.querySelector('main').insertAdjacentHTML('beforeend',
               '<input id=\"first\" aria-label=\"first\"><button id=\"middle\">Middle</button><input id=\"last\" aria-label=\"last\">')",
        );
        let active = || page.eval("document.activeElement?.id ?? null");
        let value = |id: &str| page.eval(&format!("document.getElementById('{id}').value"));
        input::chord(window, &[VK_TAB]);
        assert_eq!(active(), "first");
        input::type_text(window, "Xin chào");
        assert_eq!(value("first"), "Xin chào");
        input::chord(window, &[VK_TAB]);
        input::chord(window, &[VK_TAB]);
        assert_eq!(active(), "last");
        input::chord(window, &[VK_SHIFT, VK_TAB]);
        assert_eq!(active(), "middle");
        input::chord(window, &[VK_SHIFT, VK_TAB]);
        assert_eq!(active(), "first");
        // Select all, then replace by typing.
        input::chord(window, &[VK_CONTROL, 0x41]);
        input::type_text(window, "z");
        assert_eq!(value("first"), "z");
        answers(page, hwnd, "Tab, Shift+Tab, Ctrl+A and typing");
        kept_foreground(hwnd, "Tab, Shift+Tab, Ctrl+A and typing");
    });
}

/// A button that opens `command` and keeps its answer, so the dialog opens by keyboard.
fn opener(page: &Page, command: &str, args: Value) {
    page.eval(&format!(
        "(() => {{
           document.querySelector('main').insertAdjacentHTML('beforeend', '<button id=\"pick\">Choose</button>');
           document.getElementById('pick').addEventListener('click', () => {{
             window.__picked = null;
             window.__TAURI_INTERNALS__.invoke({}, {args}).then(
               (v) => {{ window.__picked = {{ ok: v ?? null }} }},
               (e) => {{ window.__picked = {{ err: e }} }});
           }});
         }})()",
        json!(command)
    ));
}

/// Press the focused opener and wait until its dialog is ready for keys.
fn open_by_keyboard(page: &Page, window: isize) -> isize {
    assert_eq!(page.eval("document.activeElement?.id ?? null"), "pick");
    input::chord(window as _, &[VK_RETURN]);
    FileDialog::wait();
    let dialog = input::foreground_dialog();
    assert_eq!(own_dialogs().len(), 1);
    dialog as isize
}

/// Keys into the dialog until it closes. The dialog drops keys while it still loads.
fn until_closed(dialog: isize, mut keys: impl FnMut(isize)) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !own_dialogs().is_empty() {
        assert!(Instant::now() < deadline, "the dialog did not close");
        if input::foreground() == dialog as _ {
            keys(dialog);
        }
        std::thread::sleep(Duration::from_millis(400));
    }
}

fn picked(page: &Page) -> Value {
    let deadline = Instant::now() + ANSWER;
    loop {
        let picked = page.eval("window.__picked ?? null");
        if !picked.is_null() {
            return picked;
        }
        assert!(Instant::now() < deadline, "the pick did not answer");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// After a dialog: the window and the opener have the focus again, and the bridge answers.
fn returned(page: &Page, hwnd: isize, after: &str) {
    let deadline = Instant::now() + ANSWER;
    while input::foreground() != hwnd as _ {
        assert!(
            Instant::now() < deadline,
            "FOREGROUND LOST after {after}: focus did not return to the window, {} has it",
            input::describe(input::foreground())
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let focus = "document.hasFocus() && document.activeElement?.id";
    let deadline = Instant::now() + ANSWER;
    while page.eval(focus) != "pick" {
        assert!(
            Instant::now() < deadline,
            "{after}: focus did not return to the opener"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    answers(page, hwnd, after);
}

/// Replace the name field with `text` and confirm, by keyboard only.
fn type_and_confirm(text: &str) -> impl FnMut(isize) + '_ {
    move |dialog| {
        input::chord(dialog as _, &[VK_CONTROL, 0x41]);
        input::type_text(dialog as _, text);
        input::chord(dialog as _, &[VK_RETURN]);
    }
}

fn notes(dir: &Path) -> PathBuf {
    let scope = dir.join("Tài liệu");
    std::fs::create_dir(&scope).unwrap();
    for name in ["old.md", "new.md"] {
        std::fs::write(scope.join(name), "# Note\n").unwrap();
    }
    scope
}

fn folder_dialog(dir: &Path) {
    let scope = notes(dir);
    focused(dir, move |page, hwnd| {
        opener(page, "pick_folder", json!({}));
        input::chord(hwnd as _, &[VK_TAB]);
        let dialog = open_by_keyboard(page, hwnd);
        until_closed(dialog, |dialog| input::chord(dialog as _, &[VK_ESCAPE]));
        assert_eq!(picked(page), json!({ "ok": null }), "Escape cancels");
        returned(page, hwnd, "folder dialog, Escape");

        let dialog = open_by_keyboard(page, hwnd);
        // Enter on a typed folder path opens that folder. The Select Folder button follows the field.
        until_closed(dialog, |dialog| {
            input::chord(dialog as _, &[VK_CONTROL, 0x41]);
            input::type_text(dialog as _, scope.to_str().unwrap());
            input::chord(dialog as _, &[VK_TAB]);
            input::chord(dialog as _, &[VK_SPACE]);
        });
        let pick = picked(page)["ok"].take();
        assert_eq!(pick["display_name"], "Tài liệu", "{pick}");
        returned(page, hwnd, "folder dialog, typed path and Enter");
    });
}

fn file_dialog(dir: &Path) {
    let scope = notes(dir);
    focused(dir, move |page, hwnd| {
        opener(page, "pick_sources", json!({ "project_id": "policies" }));
        input::chord(hwnd as _, &[VK_TAB]);
        let dialog = open_by_keyboard(page, hwnd);
        until_closed(dialog, |dialog| input::chord(dialog as _, &[VK_ESCAPE]));
        assert_eq!(picked(page), json!({ "ok": [] }), "Escape cancels");
        returned(page, hwnd, "file dialog, Escape");

        let quoted = |name: &str| format!("\"{}\"", scope.join(name).display());
        let names = format!("{} {}", quoted("old.md"), quoted("new.md"));
        let dialog = open_by_keyboard(page, hwnd);
        until_closed(dialog, type_and_confirm(&names));
        let picks = picked(page)["ok"].take();
        let mut shown: Vec<&str> = picks
            .as_array()
            .unwrap_or_else(|| panic!("{picks}"))
            .iter()
            .map(|pick| pick["display_name"].as_str().unwrap())
            .collect();
        shown.sort_unstable();
        assert_eq!(shown, ["new.md", "old.md"]);
        returned(page, hwnd, "file dialog, typed names and Enter");
    });
}
