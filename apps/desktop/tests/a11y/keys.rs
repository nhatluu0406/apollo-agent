//! Real keys through the production UI: the keyboard-only journey, focus return, Ctrl+K, decision
//! activation during a background refresh, and Vietnamese input through the running input method.

use std::path::Path;
use std::time::Duration;

use serde_json::json;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_DELETE, VK_DOWN, VK_LEFT};

use crate::decisions::{go, wait_card, wait_state};
use crate::input::{self, VK_CONTROL, VK_ESCAPE, VK_MENU, VK_RETURN, VK_SHIFT, VK_SPACE, VK_TAB};
use crate::scenarios::{attempt_shown, on_home, ready, stage};
use crate::ui::Ui;

struct Keys<'a> {
    ui: Ui<'a>,
    hwnd: isize,
}

impl Keys<'_> {
    fn of(ui: Ui<'_>) -> Keys<'_> {
        let hwnd = input::hwnd(&ui.0.window);
        assert!(
            input::bring_to_front(hwnd),
            "FOREGROUND UNAVAILABLE: {} has it",
            input::describe(input::foreground())
        );
        // The window takes the foreground before the WebView takes the keyboard focus.
        ui.0.window.set_focus().unwrap();
        ui.wait("document.hasFocus()");
        Keys {
            hwnd: hwnd as isize,
            ui,
        }
    }

    fn press(&self, keys: &[u16]) {
        input::chord(self.hwnd as _, keys);
    }

    fn focused(&self) -> String {
        self.ui.text(
            "(() => { const e = document.activeElement; return e?.dataset?.k ?? e?.id ?? e?.tagName; })()",
        )
    }

    /// The focused element shows where the focus is.
    fn visible_focus(&self) {
        let shown = self.ui.eval(
            "(() => { const e = document.activeElement; const s = getComputedStyle(e);
               const r = e.getBoundingClientRect();
               return e.tabIndex < 0 || (s.outlineStyle !== 'none' && parseFloat(s.outlineWidth) >= 1.5
                 && r.bottom > 0 && r.top < innerHeight); })()",
        );
        assert_eq!(
            shown,
            true,
            "no visible focus on {}: {}",
            self.focused(),
            self.ui.eval("(() => { const e = document.activeElement; const s = getComputedStyle(e); return [s.outlineStyle, s.outlineWidth, e.getBoundingClientRect().top, innerHeight]; })()")
        );
    }

    /// Tab forward until the control `key` has the focus.
    fn tab_to(&self, key: &str) -> Vec<String> {
        let mut seen = Vec::new();
        for _ in 0..60 {
            self.press(&[VK_TAB]);
            self.visible_focus();
            seen.push(self.focused());
            if seen.last().unwrap() == key {
                return seen;
            }
        }
        panic!("Tab never reached {key}: {seen:?}");
    }

    fn wait_focus(&self, key: &str) {
        self.ui.wait(&format!(
            "document.activeElement?.dataset?.k === '{key}' || document.activeElement?.id === '{key}'"
        ));
    }

    /// Keys as a keyboard sends them, one at a time, so that an input method sees each one.
    fn strike(&self, text: &str) {
        for c in text.chars() {
            let vk = match c {
                'a'..='z' | '0'..='9' => c.to_ascii_uppercase() as u16,
                ' ' => VK_SPACE,
                'A'..='Z' => {
                    self.press(&[VK_SHIFT, c as u16]);
                    continue;
                }
                _ => panic!("no key for {c:?}"),
            };
            self.press(&[vk]);
        }
    }
}

/// J1 and the one-decision path with the keyboard alone, with each focus return on the way.
pub fn journey(dir: &Path) {
    on_home(stage(dir), |page, _client, sent, _| {
        let k = Keys::of(Ui(page));

        // The first stop is the skip link, and it moves focus to the main region.
        page.reload();
        ready(&k.ui);
        k.ui.wait("document.querySelector('[data-runner=\"attached\"]')");
        k.press(&[VK_TAB]);
        assert_eq!(k.focused(), "skip");
        k.press(&[VK_RETURN]);
        k.wait_focus("main");

        let order = k.tab_to("goal");
        println!("Home Tab order to the goal: {order:?}");
        input::type_text(k.hwnd as _, "Compare retention");
        // A reviewed report is the default; Compare notes is chosen with the keyboard.
        k.tab_to("workflow-comparison");
        k.press(&[VK_SPACE]);
        k.ui.wait("document.querySelector('[data-k=\"workflow-comparison\"]').getAttribute('aria-pressed') === 'true'");
        k.tab_to("source-new");
        k.press(&[VK_SPACE]);
        k.ui.wait("document.querySelector('[data-hint=\"one\"]')");
        k.wait_focus("source-new");
        k.tab_to("send");
        k.press(&[VK_RETURN]);
        let run = attempt_shown(&k.ui).0;
        k.wait_focus("page-title");
        wait_card(&k.ui);
        assert_eq!(sent.posts(), 1);

        // Ctrl+K opens the palette, and Escape returns to the opener.
        k.tab_to("option-new");
        k.press(&[VK_CONTROL, 0x4B]);
        k.wait_focus("palette-field");
        k.press(&[VK_DOWN]);
        k.press(&[VK_TAB]);
        k.wait_focus("palette-field");
        k.press(&[VK_ESCAPE]);
        k.wait_focus("option-new");
        assert!(k.ui.eval("!document.querySelector('.overlay')") == true);

        k.press(&[VK_SPACE]);
        k.ui.wait("document.querySelector('[data-k=\"decision-answer\"]:not([disabled])')");
        k.tab_to("decision-answer");
        // A read that arrives between the press and the release must not lose the activation.
        let hwnd = k.hwnd as _;
        input::hold(hwnd, VK_SPACE);
        k.ui.eval("(window.dispatchEvent(new Event('focus')), location.hash = location.hash, 1)");
        std::thread::sleep(Duration::from_millis(700));
        input::release(hwnd, VK_SPACE);
        wait_state(&k.ui, "succeeded");
        k.wait_focus("outcome-title");

        // Report and back: the focus returns to the link.
        k.tab_to("open-report");
        k.press(&[VK_RETURN]);
        k.ui.wait(
            "location.hash.includes('/report/') && document.querySelector('[data-content-body]')",
        );
        k.wait_focus("page-title");
        k.press(&[VK_MENU, VK_LEFT]);
        k.ui.wait(&format!("location.hash === '#/chat/{run}'"));
        k.wait_focus("open-report");

        // A citation and back: the focus returns to the citation.
        k.press(&[VK_RETURN]);
        k.ui.wait("document.querySelector('[data-content-body] a[data-k]')");
        let cite =
            k.ui.text("document.querySelector('[data-content-body] a[data-k]').dataset.k");
        k.tab_to(&cite);
        k.press(&[VK_RETURN]);
        k.ui.wait(
            "location.hash.includes('/evidence/') && document.querySelector('[data-content-body]')",
        );
        k.press(&[VK_MENU, VK_LEFT]);
        k.wait_focus(&cite);

        // Activity row and back.
        k.press(&[VK_CONTROL, 0x4B]);
        k.wait_focus("palette-field");
        input::type_text(k.hwnd as _, "Activity");
        k.press(&[VK_RETURN]);
        k.ui.wait("location.hash === '#/activity'");
        k.wait_focus("page-title");
        let row = format!("activity-{run}");
        k.ui.wait(&format!("document.querySelector('[data-k=\"{row}\"]')"));
        k.tab_to(&row);
        k.press(&[VK_RETURN]);
        k.ui.wait(&format!("location.hash === '#/runs/{run}'"));
        k.wait_focus("page-title");
        k.press(&[VK_MENU, VK_LEFT]);
        k.wait_focus(&row);

        // Ctrl+B changes the sidebar and leaves the focus where it was, also after a later render.
        let expanded =
            "document.querySelector('[data-k=\"sidebar-toggle\"]').getAttribute('aria-expanded')";
        let before = k.ui.text(expanded);
        k.press(&[VK_CONTROL, 0x42]);
        assert_ne!(k.ui.text(expanded), before);
        k.wait_focus(&row);
        k.press(&[VK_CONTROL, 0x4B]);
        k.wait_focus("palette-field");
        k.press(&[VK_ESCAPE]);
        k.ui.eval("(window.dispatchEvent(new Event('focus')), location.hash = location.hash, 1)");
        std::thread::sleep(Duration::from_millis(700));
        k.wait_focus(&row);
    });
}

/// Real Alt+digit keys reach the visible sidebar destinations in the order the sidebar lists them.
pub fn alt_digits(dir: &Path) {
    on_home(stage(dir), |page, _client, _sent, _| {
        let k = Keys::of(Ui(page));
        page.reload();
        ready(&k.ui);
        k.ui.wait("document.querySelector('[data-runner=\"attached\"]')");
        let order = k.ui.eval(
            "[...document.querySelectorAll('.side-scroll nav.nav:not(.recent) > a')].map(a => [a.dataset.k, a.getAttribute('href')])",
        );
        let order = order.as_array().expect("sidebar order").clone();
        assert!(
            order.len() >= 2,
            "the sidebar lists destinations: {order:?}"
        );
        println!("Alt+digit order: {order:?}");
        for (i, entry) in order.iter().enumerate().take(9) {
            let href = entry[1].as_str().unwrap().to_string();
            let target = if entry[0] == "nav-chat" {
                "#/chat".to_string()
            } else {
                href
            };
            k.ui.eval("location.hash = '#/settings/general', 1");
            k.ui.wait("location.hash === '#/settings/general'");
            k.press(&[VK_MENU, 0x31 + i as u16]);
            k.ui.wait(&format!("location.hash.startsWith('{target}')"));
        }
        // Alt+0 reaches nothing.
        k.ui.eval("location.hash = '#/settings/general', 1");
        k.ui.wait("location.hash === '#/settings/general'");
        k.press(&[VK_MENU, 0x30]);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(k.ui.text("location.hash"), "#/settings/general");
        // So does the key after the last visible destination.
        let past = 0x31 + order.len() as u16;
        assert!(
            order.len() < 9,
            "the production sidebar lists fewer than nine entries"
        );
        k.press(&[VK_MENU, past]);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(k.ui.text("location.hash"), "#/settings/general");
    });
}

/// The real pointer, moved with `SetCursorPos` and clicked through `SendInput`, hovers and opens the sidebar
/// destinations: hit testing of the shipped window at this display scale, which page-driven clicks
/// cannot show.
pub fn real_pointer(dir: &Path) {
    on_home(stage(dir), |page, _client, _sent, _| {
        let k = Keys::of(Ui(page));
        page.reload();
        ready(&k.ui);
        k.ui.wait("document.querySelector('[data-runner=\"attached\"]')");
        let sel = ".side-scroll nav.nav:not(.recent) > a";
        let count =
            k.ui.eval(&format!("document.querySelectorAll('{sel}').length"))
                .as_u64()
                .expect("sidebar count") as usize;
        assert!(count >= 2, "the sidebar lists destinations: {count}");
        let (ox, oy) = input::client_origin(k.hwnd as _);
        for i in 0..count.min(5) {
            k.ui.eval("location.hash = '#/settings/general', 1");
            k.ui.wait("location.hash === '#/settings/general'");
            let target = k.ui.eval(&format!(
                "(() => {{ const a = document.querySelectorAll('{sel}')[{i}]; a.scrollIntoView({{block: 'nearest'}}); const r = a.getBoundingClientRect(); return [r.left + r.width / 2, r.top + r.height / 2, devicePixelRatio, a.getAttribute('href'), a.dataset.k]; }})()"
            ));
            let dpr = target[2].as_f64().unwrap();
            let x = ox + (target[0].as_f64().unwrap() * dpr).round() as i32;
            let y = oy + (target[1].as_f64().unwrap() * dpr).round() as i32;
            let href = target[3].as_str().unwrap().to_string();
            let key = target[4].as_str().unwrap().to_string();
            let want = if key == "nav-chat" {
                "#/chat".to_string()
            } else {
                href
            };
            input::move_pointer(k.hwnd as _, x, y);
            // The pointer over the entry makes it the hovered element.
            k.ui.wait(&format!(
                "document.querySelectorAll('{sel}')[{i}].matches(':hover')"
            ));
            input::click(k.hwnd as _);
            k.ui.wait(&format!("location.hash.startsWith('{want}')"));
            println!("real pointer opened {key} at ({x}, {y}), scale {dpr}");
        }
    });
}

/// The input method's mode, switched with its Ctrl+Shift key and switched back when this drops,
/// also while a failed assertion unwinds.
struct ModeSwitch(isize);

impl ModeSwitch {
    fn of(k: &Keys<'_>) -> Self {
        k.press(&[VK_CONTROL, VK_SHIFT]);
        ModeSwitch(k.hwnd)
    }
}

impl Drop for ModeSwitch {
    fn drop(&mut self) {
        if !input::chord_if_possible(self.0 as _, &[VK_CONTROL, VK_SHIFT]) {
            eprintln!("INPUT MODE NOT RESTORED: press Ctrl+Shift once");
        }
    }
}

/// The Vietnamese method that answers real keys in the empty field `key`, or `None` while the
/// input method types English. Leaves the field empty.
fn input_method(k: &Keys<'_>, key: &str) -> Option<&'static str> {
    let value = || {
        k.ui.text(&format!(
            "document.querySelector('[data-k=\"{key}\"]').value"
        ))
    };
    let clear = || {
        k.press(&[VK_CONTROL, 0x41]);
        k.press(&[VK_DELETE]);
        assert_eq!(value(), "");
    };
    k.strike("as");
    let telex = value();
    clear();
    k.strike("a1");
    let vni = value();
    clear();
    match (telex.as_str(), vni.as_str()) {
        ("á", _) => Some("Telex"),
        (_, "á") => Some("VNI"),
        _ => None,
    }
}

/// A failure after the mode was switched still leaves the mode as it was found.
pub fn input_mode_restored(dir: &Path) {
    on_home(stage(dir), |page, _client, _sent, _| {
        let k = Keys::of(Ui(page));
        k.tab_to("goal");
        let found = input_method(&k, "goal");
        let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _switch = ModeSwitch::of(&k);
            let switched = input_method(&k, "goal");
            assert_ne!(
                switched, found,
                "INPUT METHOD UNAVAILABLE: Ctrl+Shift changes nothing"
            );
            panic!("injected failure with the mode switched");
        }));
        let message = failed.unwrap_err();
        assert_eq!(
            message.downcast_ref::<&str>(),
            Some(&"injected failure with the mode switched")
        );
        assert_eq!(input_method(&k, "goal"), found);
        println!("input mode found and restored: {found:?}");
    });
}

/// Telex or VNI, whichever the running input method has on, in the goal, History search and the
/// palette. An input method that inserts its own characters sends no composition events, so the
/// keys themselves must not act early.
pub fn vietnamese(dir: &Path) {
    on_home(stage(dir), |page, client, sent, _| {
        let k = Keys::of(Ui(page));
        let value = |key: &str| {
            k.ui.text(&format!(
                "document.querySelector('[data-k=\"{key}\"]').value"
            ))
        };
        // The send at the end is a comparison, which is an explicit choice.
        k.ui.click("workflow-comparison");
        k.tab_to("goal");
        // Held to the end of the scenario, so the mode returns however it ends.
        let mut switch = None;
        let method = input_method(&k, "goal").or_else(|| {
            // The input method is in English mode. Ctrl+Shift is its switch key.
            switch = Some(ModeSwitch::of(&k));
            input_method(&k, "goal")
        });
        let Some(method) = method else {
            panic!("INPUT METHOD UNAVAILABLE: no Vietnamese input method answers to real keys");
        };
        if let Some(out) = std::env::var_os("APOLLO_A11Y_OUT") {
            let out = std::path::PathBuf::from(out);
            std::fs::create_dir_all(&out).unwrap();
            std::fs::write(out.join("input-method.txt"), method).unwrap();
        }
        let syllables = match method {
            "Telex" => "tieesng vieejt ddowif",
            _ => "tie61ng vie65t d9o72i",
        };
        const TYPED: &str = "tiếng việt đời";

        k.strike(syllables);
        assert_eq!(value("goal"), TYPED);
        k.wait_focus("goal");
        k.press(&[VK_SHIFT, VK_RETURN]);
        assert_eq!(value("goal"), format!("{TYPED}\n"));
        k.strike(syllables);
        assert_eq!(sent.posts(), 0);
        // Enter right after the last tone key sends the whole text, once.
        k.press(&[VK_RETURN]);
        let run = attempt_shown(&k.ui).0;
        wait_state(&k.ui, "succeeded");
        assert_eq!(sent.posts(), 1);
        let goal = format!("{TYPED}\n{TYPED}");
        assert_eq!(sent.runs(client)[0]["goal"], json!(goal));

        go(&k.ui, "#/activity");
        k.ui.wait(&format!(
            "document.querySelector('[data-activity-row=\"{run}\"]')"
        ));
        k.tab_to("activity-search");
        k.strike(syllables);
        assert_eq!(value("activity-search"), TYPED);
        k.wait_focus("activity-search");
        assert!(k.ui.eval("document.querySelectorAll('[data-activity-row]').length") == 1);

        k.press(&[VK_CONTROL, 0x4B]);
        k.wait_focus("palette-field");
        k.strike(syllables);
        assert_eq!(value("palette-field"), TYPED);
        assert_eq!(k.ui.text("location.hash.split('?')[0]"), "#/activity");
        k.press(&[VK_ESCAPE]);
        k.wait_focus("activity-search");
        assert_eq!(sent.posts(), 1);
        drop(switch);
    });
}
