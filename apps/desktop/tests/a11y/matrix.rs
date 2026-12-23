//! Every route at the four planned widths, in Light and Dark and both languages: overflow, contrast,
//! accessible names, visible status text and reduced motion.
//!
//! The accessibility tree is the one WebView2 gives a screen reader. It does not replace a reading
//! pass with NVDA.

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use apollo_desktop::{shell, Bridge};
use apollo_service::bootstrap::{start_service_with_metrics, ListenerMetrics};
use serde_json::{json, Value};
use tauri::LogicalSize;
use tokio::runtime::Runtime;
use uuid::Uuid;

use crate::cdp::{call, screenshot};
use crate::common::api_fixture::ApiFixture;
use crate::common::write_protected_discovery;
use crate::decisions::{go, submit_one, wait_state};
use crate::page::{attach, attached_to_fixture, with_bridge, Page};
use crate::scenarios::{attempt_shown, on_home, ready, stage, type_goal};
use crate::settings::status;
use crate::ui::{english as to_english, Ui};

const WIDTHS: [f64; 4] = [720.0, 1024.0, 1180.0, 1280.0];
const HEIGHT: f64 = 800.0;

/// Visible text below WCAG AA, horizontal overflow and a runner state that is colour alone.
const AUDIT: &str = r#"(() => {
  const rgb = (c) => { const m = c.match(/[\d.]+/g).map(Number); return { r: m[0], g: m[1], b: m[2], a: m[3] ?? 1 }; };
  const over = (top, under) => ({ r: top.r * top.a + under.r * (1 - top.a), g: top.g * top.a + under.g * (1 - top.a), b: top.b * top.a + under.b * (1 - top.a), a: 1 });
  const lum = (c) => { const f = (v) => { v /= 255; return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }; return 0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b); };
  const ratio = (a, b) => { const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p); return (x + 0.05) / (y + 0.05); };
  const backdrop = (e) => {
    const layers = [];
    for (let n = e; n; n = n.parentElement) {
      const c = rgb(getComputedStyle(n).backgroundColor);
      if (c.a > 0) layers.push(c);
      if (c.a === 1) break;
    }
    return layers.reverse().reduce((under, top) => over(top, under), { r: 255, g: 255, b: 255, a: 1 });
  };
  const shown = (e) => { const r = e.getBoundingClientRect(); return r.width > 2 && r.height > 2 && e.checkVisibility({ visibilityProperty: true }); };
  const low = [];
  const check = (e, color, text) => {
    const s = getComputedStyle(e);
    const bg = backdrop(e);
    const fg = over(rgb(color), bg);
    const size = parseFloat(s.fontSize);
    const need = size >= 24 || (size >= 18.66 && Number(s.fontWeight) >= 700) ? 3 : 4.5;
    const got = ratio(fg, bg);
    if (got < need) low.push(`${got.toFixed(2)} ${e.tagName.toLowerCase()}.${e.className} on rgb(${Math.round(bg.r)},${Math.round(bg.g)},${Math.round(bg.b)})`);
  };
  for (const e of document.querySelectorAll('body *')) {
    // Inactive controls have no contrast requirement.
    if (!shown(e) || e.closest('[disabled], [aria-disabled="true"], svg')) continue;
    if (e.matches('input[placeholder], textarea[placeholder]') && !e.value) check(e, getComputedStyle(e, '::placeholder').color, e.placeholder);
    const text = [...e.childNodes].filter((n) => n.nodeType === 3).map((n) => n.data).join('').trim();
    if (text) check(e, getComputedStyle(e).color, text);
  }
  const overflow = [document.documentElement, ...document.querySelectorAll('.view, .topbar, .bare-head, .listpane, .detail')]
    .filter((e) => e.scrollWidth > e.clientWidth + 1).map((e) => e.className || e.tagName);
  // The cues that identify a field and show the focus need 3:1 against what is around them
  // (WCAG 1.4.11). Native check boxes and radios keep the engine's own colours.
  const cues = [];
  for (const e of document.querySelectorAll('textarea, select, input:not([type=checkbox]):not([type=radio])')) {
    if (!shown(e) || e.disabled) continue;
    const s = getComputedStyle(e);
    const got = parseFloat(s.borderTopWidth) > 0 ? ratio(over(rgb(s.borderTopColor), backdrop(e.parentElement)), backdrop(e.parentElement)) : 0;
    if (got < 3) cues.push(`border ${got.toFixed(2)} ${e.tagName.toLowerCase()}.${e.className}`);
  }
  const root = getComputedStyle(document.documentElement);
  const probe = document.body.appendChild(document.createElement('span'));
  for (const surface of ['--bg', '--panel', '--panel-2', '--panel-3']) {
    probe.style.color = root.getPropertyValue('--focus');
    probe.style.backgroundColor = root.getPropertyValue(surface);
    const s = getComputedStyle(probe);
    const got = ratio(rgb(s.color), rgb(s.backgroundColor));
    if (got < 3) cues.push(`focus ${got.toFixed(2)} on ${surface}`);
  }
  probe.remove();
  const pill = document.querySelector('[data-runner] .pill-text');
  return { low, overflow, cues, pill: pill ? shown(pill) : null };
})()"#;

const CONTROLS: [&str; 10] = [
    "button",
    "link",
    "textbox",
    "searchbox",
    "checkbox",
    "radio",
    "combobox",
    "listbox",
    "option",
    "DisclosureTriangle",
];

/// The accessibility tree in reading order as `role "name"` lines, and the controls with no name.
fn reading_order(page: &Page) -> (String, Vec<String>) {
    let tree = call(&page.window, "Accessibility.getFullAXTree", json!({}));
    let nodes = tree["nodes"].as_array().unwrap();
    let by_id: HashMap<&str, &Value> = nodes
        .iter()
        .map(|node| (node["nodeId"].as_str().unwrap(), node))
        .collect();
    let mut lines = String::new();
    let mut unnamed = Vec::new();
    let mut stack = vec![(&nodes[0], 0usize)];
    while let Some((node, mut depth)) = stack.pop() {
        let role = node["role"]["value"].as_str().unwrap_or_default();
        let name = node["name"]["value"].as_str().unwrap_or_default().trim();
        let exposed = node["ignored"] != true;
        let listed = exposed && !["generic", "none", "InlineTextBox"].contains(&role);
        if listed {
            writeln!(lines, "{}{role} {name:?}", "  ".repeat(depth.min(12))).unwrap();
            depth += 1;
        }
        if listed && CONTROLS.contains(&role) && name.is_empty() {
            unnamed.push(role.to_string());
        }
        for child in node["childIds"].as_array().into_iter().flatten().rev() {
            if let Some(child) = by_id.get(child.as_str().unwrap()) {
                stack.push((child, depth));
            }
        }
    }
    (lines, unnamed)
}

fn resize(ui: &Ui, width: f64) {
    let window = &ui.0.window;
    window.set_size(LogicalSize::new(width, HEIGHT)).unwrap();
    ui.wait(&format!("window.innerWidth === {width}"));
    std::thread::sleep(Duration::from_millis(150));
}

fn set_theme(ui: &Ui, theme: &str) {
    let stored = "JSON.parse(localStorage.getItem('apollo.prefs') ?? '{}').theme";
    for _ in 0..3 {
        if ui.eval(stored) == theme {
            return;
        }
        ui.click("pref-theme");
    }
    panic!("theme {theme} not reached");
}

fn set_lang(ui: &Ui, lang: &str) {
    if ui.text("document.documentElement.lang") != lang {
        ui.click("pref-lang");
        ui.wait(&format!("document.documentElement.lang === '{lang}'"));
    }
}

/// Wait until the route is rendered and nothing is still loading.
fn settled(ui: &Ui, hash: &str) {
    const LOADING: &str =
        "!document.querySelector('[data-pending]:not([data-diagnostics]), [data-diagnostics=\"loading\"], .skel, [data-state=\"loading\"]')";
    go(ui, hash);
    ui.wait(&format!("document.body.dataset.route === '{hash}'"));
    ui.wait(LOADING);
    std::thread::sleep(Duration::from_millis(200));
    ui.wait(LOADING);
}

fn contrast(ui: &Ui, theme: &str, findings: &mut BTreeSet<String>) -> Value {
    let audit = ui.eval(AUDIT);
    for low in audit["low"].as_array().unwrap() {
        findings.insert(format!("contrast {theme}: {}", low.as_str().unwrap()));
    }
    for cue in audit["cues"].as_array().unwrap() {
        findings.insert(format!("cue {theme}: {}", cue.as_str().unwrap()));
    }
    audit
}

/// Home on a runner with no project: the goal composer that asks for the first grant.
pub fn welcome(dir: &Path) {
    let runtime = Runtime::new().unwrap();
    let root = dir.join("data");
    let service = runtime
        .block_on(start_service_with_metrics(
            &root,
            ListenerMetrics::default(),
        ))
        .unwrap();
    crate::common::choose_default_workspace(&service);
    let generation = runtime.block_on(attach(&root));
    let out = std::env::var_os("APOLLO_A11Y_OUT").map(PathBuf::from);
    if let Some(out) = &out {
        std::fs::create_dir_all(out).unwrap();
    }
    with_bridge(
        &root,
        shell::context(),
        Bridge::new(generation),
        move |page| {
            let ui = Ui(&page);
            ui.wait(
                "location.hash === '#/home' && document.querySelector('[data-composer=\"grant\"]')",
            );
            let mut findings = BTreeSet::new();
            for lang in ["en", "vi"] {
                for theme in ["light", "dark"] {
                    set_lang(&ui, lang);
                    set_theme(&ui, theme);
                    for width in WIDTHS {
                        resize(&ui, width);
                        let audit = contrast(&ui, theme, &mut findings);
                        if audit["overflow"] != json!([]) {
                            findings
                                .insert(format!("overflow {width} {lang}: {}", audit["overflow"]));
                        }
                        for role in reading_order(&page).1 {
                            findings.insert(format!("unnamed {role} {lang}"));
                        }
                        if let Some(out) = &out {
                            let file = format!("{lang}-{theme}-{width}-welcome.png");
                            std::fs::write(out.join(file), screenshot(&page.window)).unwrap();
                        }
                    }
                }
            }
            assert!(findings.is_empty(), "{findings:#?}");
        },
    );
    runtime.block_on(service.shutdown()).unwrap();
}

/// The panels that block the app, `incompatible` and `profile_error`, which no route reaches.
pub fn blocking(dir: &Path) {
    let (runtime, root, fixture, generation) = attached_to_fixture(dir);
    let profile_id = fixture.discovery.profile_id;
    let (newer, other) = runtime.block_on(async {
        let newer = ApiFixture::start(profile_id).await;
        (newer, ApiFixture::start(Uuid::new_v4()).await)
    });
    let out = std::env::var_os("APOLLO_A11Y_OUT").map(PathBuf::from);
    if let Some(out) = &out {
        std::fs::create_dir_all(out).unwrap();
    }
    let endpoint_root = root.clone();
    with_bridge(
        &root,
        shell::context(),
        Bridge::new(generation),
        move |page| {
            let ui = Ui(&page);
            ui.wait("document.getElementById('app').dataset.state === 'empty'");
            to_english(&ui);
            let mut findings = BTreeSet::new();
            let mut order = String::new();
            for state in ["incompatible", "profile_error"] {
                if state == "incompatible" {
                    newer.reply("/v1/status", status(&newer, 2));
                    write_protected_discovery(&endpoint_root, &newer.discovery);
                } else {
                    write_protected_discovery(&endpoint_root, &other.discovery);
                }
                page.ok("attach_retry", json!({}));
                ui.wait(&format!(
                    "document.getElementById('app').dataset.state === '{state}'"
                ));
                for lang in ["en", "vi"] {
                    for theme in ["light", "dark"] {
                        set_lang(&ui, lang);
                        set_theme(&ui, theme);
                        for width in WIDTHS {
                            resize(&ui, width);
                            let audit = contrast(&ui, theme, &mut findings);
                            if audit["overflow"] != json!([]) {
                                findings.insert(format!(
                                    "overflow {state} {width} {lang}: {}",
                                    audit["overflow"]
                                ));
                            }
                            let (lines, unnamed) = reading_order(&page);
                            for role in unnamed {
                                findings.insert(format!("unnamed {role}: {state} {lang}"));
                            }
                            if width == 1280.0 && theme == "light" {
                                writeln!(order, "== {state} {lang}\n{lines}").unwrap();
                            }
                            if let Some(out) = &out {
                                let file = format!("{lang}-{theme}-{width}-{state}.png");
                                std::fs::write(out.join(file), screenshot(&page.window)).unwrap();
                            }
                        }
                    }
                }
                set_lang(&ui, "en");
            }
            if let Some(out) = &out {
                std::fs::write(out.join("reading-order-blocking.txt"), order).unwrap();
            }
            assert!(findings.is_empty(), "{findings:#?}");
        },
    );
}

pub fn english(dir: &Path) {
    all_routes(dir, "en");
}

pub fn vietnamese(dir: &Path) {
    all_routes(dir, "vi");
}

fn all_routes(dir: &Path, lang: &'static str) {
    let out = std::env::var_os("APOLLO_A11Y_OUT").map(PathBuf::from);
    if let Some(out) = &out {
        std::fs::create_dir_all(out).unwrap();
    }
    on_home(stage(dir), move |page, _client, _sent, _| {
        let ui = Ui(page);
        // One verified attempt and one that waits for a decision.
        ui.eval(
            "['new', 'old'].forEach((id) => { const e = document.querySelector(`[data-k=\"source-${id}\"]`);
               if (!e.checked) e.click(); })",
        );
        type_goal(&ui, "So sánh thời hạn lưu trữ");
        ui.click("send");
        let done = attempt_shown(&ui).0;
        wait_state(&ui, "succeeded");
        let report = ui.text("document.querySelector('[data-report-ref]').dataset.reportRef");
        ui.click("open-details");
        ui.wait("document.querySelector('[data-ref-kind=\"source_snapshot\"] a')");
        let evidence = ui.text(
            "document.querySelector('[data-ref-kind=\"source_snapshot\"] a').getAttribute('href')",
        );
        go(&ui, "#/home");
        ready(&ui);
        let waiting = submit_one(&ui, "Cần thêm một ghi chú");
        let decision = ui.text("document.querySelector('[data-decision]').dataset.decision");

        let routes = [
            ("home", "#/home".to_string()),
            ("chat-new", "#/chat".to_string()),
            ("chat-verified", format!("#/chat/{done}")),
            ("chat-decision", format!("#/chat/{waiting}")),
            ("inbox", "#/inbox".to_string()),
            ("inbox-decision", format!("#/inbox/{waiting}/{decision}")),
            ("activity", "#/activity".to_string()),
            ("details", format!("#/runs/{done}")),
            ("report", format!("#/runs/{done}/report/{report}")),
            ("evidence", evidence),
            ("settings-general", "#/settings/general".to_string()),
            ("settings-runner", "#/settings/runner".to_string()),
            ("settings-projects", "#/settings/projects".to_string()),
            ("settings-about", "#/settings/about".to_string()),
        ];
        let mut findings = BTreeSet::new();
        let mut order = String::new();
        for theme in ["light", "dark"] {
            settled(&ui, "#/home");
            set_lang(&ui, lang);
            set_theme(&ui, theme);
            for width in WIDTHS {
                resize(&ui, width);
                for (name, hash) in &routes {
                    settled(&ui, hash);
                    let at = format!("{name} {width} {theme}");
                    let audit = contrast(&ui, theme, &mut findings);
                    if audit["overflow"] != json!([]) {
                        findings.insert(format!("overflow {at}: {}", audit["overflow"]));
                    }
                    if audit["pill"] == false {
                        findings.insert(format!("runner status text hidden at {width}"));
                    }
                    let (lines, unnamed) = reading_order(page);
                    for role in unnamed {
                        findings.insert(format!("unnamed {role}: {name}"));
                    }
                    if width == 1280.0 && theme == "light" {
                        writeln!(order, "== {name}\n{lines}").unwrap();
                    }
                    if let Some(out) = &out {
                        let file = format!("{lang}-{theme}-{width}-{name}.png");
                        std::fs::write(out.join(file), screenshot(&page.window)).unwrap();
                    }
                }
            }
            // The palette over the page, at the narrowest width.
            resize(&ui, 720.0);
            settled(&ui, "#/home");
            ui.click("palette-open");
            contrast(&ui, theme, &mut findings);
            let (lines, unnamed) = reading_order(page);
            assert!(unnamed.is_empty(), "palette: {unnamed:?}");
            writeln!(order, "== palette ({theme})\n{lines}").unwrap();
            if let Some(out) = &out {
                let file = format!("{lang}-{theme}-720-palette.png");
                std::fs::write(out.join(file), screenshot(&page.window)).unwrap();
            }
            ui.eval("document.querySelector('.overlay').dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))");
        }

        // Reduced motion stops the spinner.
        let motion = "(() => { const e = document.body.appendChild(Object.assign(document.createElement('span'), { className: 'spin' }));
            const s = getComputedStyle(e); const got = [s.animationDuration, s.animationIterationCount]; e.remove(); return got; })()";
        assert_eq!(ui.eval(motion), json!(["0.8s", "infinite"]));
        let reduce =
            json!({ "features": [{ "name": "prefers-reduced-motion", "value": "reduce" }] });
        call(&page.window, "Emulation.setEmulatedMedia", reduce);
        assert_eq!(ui.eval(motion), json!(["0.001s", "1"]));

        if let Some(out) = &out {
            std::fs::write(out.join(format!("reading-order-{lang}.txt")), order).unwrap();
        }
        assert!(findings.is_empty(), "{findings:#?}");
    });
}
