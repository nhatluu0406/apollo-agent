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

        // History row and back.
        k.press(&[VK_CONTROL, 0x4B]);
        k.wait_focus("palette-field");
        input::type_text(k.hwnd as _, "History");
        k.press(&[VK_RETURN]);
        k.ui.wait("location.hash === '#/history'");
        k.wait_focus("page-title");
        let row = format!("history-{run}");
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
        k.tab_to("goal");
        let clear = |key: &str| {
            k.press(&[VK_CONTROL, 0x41]);
            k.press(&[VK_DELETE]);
            assert_eq!(value(key), "");
        };
        let probe = |key: &str| {
            k.strike("as");
            let telex = value(key);
            clear(key);
            k.strike("a1");
            let vni = value(key);
            clear(key);
            match (telex.as_str(), vni.as_str()) {
                ("á", _) => Some("Telex"),
                (_, "á") => Some("VNI"),
                _ => None,
            }
        };
        let mut toggled = false;
        let method = probe("goal").or_else(|| {
            // The input method is in English mode. Ctrl+Shift is its switch key.
            k.press(&[VK_CONTROL, VK_SHIFT]);
            toggled = true;
            probe("goal")
        });
        let restore = |k: &Keys| {
            if toggled {
                k.press(&[VK_CONTROL, VK_SHIFT]);
            }
        };
        let Some(method) = method else {
            restore(&k);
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

        go(&k.ui, "#/history");
        k.ui.wait(&format!(
            "document.querySelector('[data-history-row=\"{run}\"]')"
        ));
        k.tab_to("history-search");
        k.strike(syllables);
        assert_eq!(value("history-search"), TYPED);
        k.wait_focus("history-search");
        assert!(k.ui.eval("document.querySelectorAll('[data-history-row]').length") == 1);

        k.press(&[VK_CONTROL, 0x4B]);
        k.wait_focus("palette-field");
        k.strike(syllables);
        assert_eq!(value("palette-field"), TYPED);
        assert_eq!(k.ui.text("location.hash.split('?')[0]"), "#/history");
        k.press(&[VK_ESCAPE]);
        k.wait_focus("history-search");
        assert_eq!(sent.posts(), 1);
        restore(&k);
    });
}
