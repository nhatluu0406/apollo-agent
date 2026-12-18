//! Real keys on the focused native window. No scenario sends a recovery key or click: after each
//! key sequence the bridge must answer within [`ANSWER`].

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use apollo_desktop::shell;
use serde_json::{json, Value};

use crate::common::native::{own_dialogs, FileDialog};
use crate::input::{
    self, VK_CONTROL, VK_ESCAPE, VK_F10, VK_MENU, VK_RETURN, VK_SHIFT, VK_SPACE, VK_TAB,
};
use crate::page::{attached_to_fixture, with_window, Page, Scenario};

pub const ALL: &[Scenario] = &[
    ("alt_and_f10_leave_the_bridge_answering", alt_and_f10),
    ("alt_space_still_opens_the_system_menu", alt_space),
    ("tab_and_shortcuts_reach_the_page", tab_and_shortcuts),
    ("folder_dialog_by_keyboard", folder_dialog),
    ("file_dialog_by_keyboard", file_dialog),
];

/// Bound for one bridge answer after a key sequence. A healthy answer takes a few milliseconds.
const ANSWER: Duration = Duration::from_secs(2);

/// The window of a fixture-attached Desktop, in the foreground, with the page recording its keys.
fn focused(dir: &Path, scenario: impl FnOnce(&Page, isize) + Send + 'static) {
    let (_runtime, root, _fixture, generation) = attached_to_fixture(dir);
    with_window(&root, shell::context(), generation, move |page| {
        let hwnd = input::hwnd(&page.window);
        assert!(
            input::bring_to_front(hwnd),
            "the window did not take the foreground"
        );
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
    let id = page.start_invoke("attach_get", json!({}));
    let answer = page.answer_within(id, ANSWER);
    let took = started.elapsed();
    assert!(answer["ok"]["state"].is_string(), "{after}: {answer}");
    assert!(took < ANSWER, "{after}: answered after {took:?}");
    let flags = input::menu_flags(hwnd as _);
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
            assert_eq!(input::foreground(), window, "{name}");
            assert_eq!(input::focus_root(window), window, "{name}");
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
        assert_eq!(input::foreground(), window);
    });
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
        assert_eq!(input::foreground(), window);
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
            "{after}: focus did not return to the window"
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
