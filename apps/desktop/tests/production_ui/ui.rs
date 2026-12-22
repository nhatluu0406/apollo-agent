//! The production Desktop page driven through its own controls, shared by the native UI suites.
#![allow(dead_code)]

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tauri::LogicalSize;

use crate::page::Page;

/// The production page, driven through its own controls.
pub struct Ui<'a>(pub &'a Page);

impl Ui<'_> {
    pub fn eval(&self, script: &str) -> Value {
        self.0.eval(script)
    }

    pub fn text(&self, script: &str) -> String {
        self.eval(script).as_str().unwrap_or_default().to_string()
    }

    pub fn wait(&self, condition: &str) {
        self.wait_within(condition, Duration::from_secs(20));
    }

    pub fn wait_within(&self, condition: &str, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        while self.eval(&format!("!!({condition})")) != true {
            if Instant::now() >= deadline {
                // What the page showed, so a timeout names the state it was in.
                let page = self.eval("({ hash: location.hash, state: document.getElementById('app')?.dataset.state, shell: document.getElementById('app')?.className, width: innerWidth, text: (document.getElementById('app')?.innerText ?? '').slice(0, 600), fx: (window.__fx?.calls ?? []).map((c) => c.command).slice(-12) })");
                panic!("timed out: {condition}\npage: {page}");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Focus and click, as a pointer or Enter would.
    pub fn click(&self, key: &str) {
        let clicked = self.eval(&format!(
            "(() => {{ const e = document.querySelector('[data-k=\"{key}\"]');
               if (!e || e.disabled) return false; e.focus(); e.click(); return true; }})()"
        ));
        assert_eq!(clicked, true, "no enabled control {key}");
    }

    pub fn wait_focus(&self, key: &str) {
        self.wait(&format!("document.activeElement?.dataset?.k === '{key}'"));
    }

    pub fn state(&self) -> String {
        self.text("document.getElementById('app').dataset.state")
    }

    pub fn step_state(&self, step: &str) -> String {
        self.text(&format!(
            "document.querySelector('[data-step=\"{step}\"]').dataset.stepState"
        ))
    }

    pub fn values(&self, selector: &str, field: &str) -> Vec<String> {
        let script =
            format!("[...document.querySelectorAll('{selector}')].map((e) => e.dataset.{field})");
        serde_json::from_value(self.eval(&script)).unwrap()
    }

    /// No document-level or view-level horizontal overflow at this width in CSS px.
    pub fn fits(&self, width: f64) {
        let window = &self.0.window;
        window.set_size(LogicalSize::new(width, 640.0)).unwrap();
        self.wait(&format!("window.innerWidth === {width}"));
        // Let the resize listener render the collapsed or expanded sidebar. An owner's own toggle
        // keeps its choice, so this waits only a little for the width's default.
        let deadline = Instant::now() + Duration::from_millis(1500);
        let settled = format!(
            "(() => {{ const a = document.getElementById('app'); return a.classList.contains('bare') || a.classList.contains('mini') === ({width} < 1180); }})()"
        );
        while self.eval(&settled) != true && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        std::thread::sleep(Duration::from_millis(150));
        let overflow = self.eval(
            "[document.documentElement, ...document.querySelectorAll('.view, .topbar, .bare-head, .chat-main, .wpanel, .panel-body')]
               .filter((e) => e.scrollWidth > e.clientWidth + 1).map((e) => e.className || e.tagName)",
        );
        let culprits = if overflow == json!([]) {
            Value::Null
        } else {
            self.eval(
                "(() => { const v = document.querySelector('.view'); const r = v.getBoundingClientRect().right;
                   return [...v.querySelectorAll('*')].filter((e) => e.getBoundingClientRect().right > r + 1)
                     .slice(0, 6).map((e) => e.tagName + '.' + e.className + ' ' + Math.round(e.getBoundingClientRect().right - r) + ' w=' + Math.round(e.getBoundingClientRect().width) + ' view=' + v.clientWidth + '/' + v.scrollWidth + ' lang=' + document.documentElement.lang + ' theme=' + document.documentElement.dataset.theme + ' main=' + Math.round(document.querySelector('.chat-main')?.getBoundingClientRect().width ?? -1)); })()",
            )
        };
        assert_eq!(
            overflow,
            json!([]),
            "overflow at {width} CSS px, past the edge: {culprits}"
        );
    }
}

impl Ui<'_> {
    /// What one capture cell measures, for the D2.8b baseline: the viewport, the shell landmarks
    /// that v0.0.1 shares by class name (`null` where a screen has none), the node count and the
    /// controls that carry neither a visible label nor an accessible name. Reading it changes
    /// nothing on the page.
    pub fn cell_metrics(&self) -> Value {
        self.eval(
            "(() => {
               const box = (sel) => { const e = document.querySelector(sel); if (!e) return null;
                 const r = e.getBoundingClientRect(); return { x: Math.round(r.x), y: Math.round(r.y), w: Math.round(r.width), h: Math.round(r.height) }; };
               const named = (e) => (e.getAttribute('aria-label') || e.getAttribute('aria-labelledby') || e.title || e.textContent || e.value || e.placeholder || '').trim() !== '';
               const controls = [...document.querySelectorAll('#app button, #app a[href], #app input, #app select, #app textarea, #app [role=button], #app [role=tab]')];
               return { viewport: { w: innerWidth, h: innerHeight },
                        lang: document.documentElement.lang, theme: document.documentElement.dataset.theme,
                        route: document.body.dataset.route ?? null,
                        landmarks: { side: box('.side'), topbar: box('.topbar'), main: box('.main'), view: box('.view'),
                                     panel: box('.wpanel'), composer: box('.view textarea') },
                        nodes: document.querySelectorAll('#app *').length,
                        controls: controls.length,
                        unnamed_controls: controls.filter((e) => !named(e)).length,
                        unnamed: controls.filter((e) => !named(e)).slice(0, 5).map((e) => e.tagName.toLowerCase() + '.' + (e.className || '') + ' ' + (e.dataset.k || e.getAttribute('role') || e.type || '')),
                        overflow: [document.documentElement, ...document.querySelectorAll('.view, .topbar, .bare-head, .chat-main, .wpanel, .panel-body')]
                          .filter((e) => e.scrollWidth > e.clientWidth + 1).map((e) => e.className || e.tagName) };
             })()",
        )
    }
}

/// The default follows the Windows display language. The assertions below read English copy.
pub fn english(ui: &Ui) {
    if ui.text("document.documentElement.lang") == "vi" {
        ui.click("pref-lang");
        ui.wait("document.documentElement.lang === 'en'");
    }
}
