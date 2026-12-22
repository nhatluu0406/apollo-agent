//! D2.8a review host: one process, one window and the production renderer, with the workspace,
//! Files and both surface-group stand-ins installed together. It proves that the four test seams
//! coexist, that the expected navigation destinations and routes open the expected views, and that
//! one action per seam reaches its own seam. Nothing here ships.
//!
//! `scripts/review_host.py` builds the harness (`native_review_host`, feature `review-host`),
//! gives it a clean environment and runs it. Environment: `APOLLO_REVIEW_REPORT` names the JSON
//! evidence file, `APOLLO_REVIEW_NONCE` ties the report to one invocation, `APOLLO_REVIEW_SANDBOX`
//! names the disposable root that every profile location must be under, and `APOLLO_REVIEW_HOLD`
//! keeps the window open after the proof: a number of seconds, or any other value until the window
//! is closed. `APOLLO_REVIEW_CAPTURES` names a folder: after the proof every ledger route is captured
//! in each language, theme and width with the page's own measurements (D2.8b). The proof evaluates
//! nothing in the page while it holds.

use std::net::TcpListener;
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::*;
use crate::netlog::NetLog;
use crate::page::{with_window_netlog, Page};

const WORKSPACE: &str = include_str!("workspace_bridge.js");
const FILES: &str = include_str!("files_bridge.js");
const SPACE: &str = include_str!("space_bridge.js");
const SPACE2: &str = include_str!("space2_bridge.js");
const SOURCES: &str = r#"["knowledge","filesGraph","agents","usage","notifications","schedules","skills","mcp","labs","documentFormats"]"#;
const END_HOST: &str = "apollo-review-end.localhost";

pub const ALL: &[Scenario] = &[("review_host", host)];

/// Names the launcher passes to the harness. Anything else is a launcher defect. The launcher
/// builds this environment from nothing (`scripts/review_host.py`); the scene checks it instead of
/// removing names, so a leaked provider variable fails the proof rather than being hidden.
const ENV_ALLOW: &[&str] = &[
    "SYSTEMROOT",
    "WINDIR",
    "SYSTEMDRIVE",
    "COMSPEC",
    "PATH",
    "PATHEXT",
    "TEMP",
    "TMP",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "HOME",
    "PROGRAMDATA",
    "PROGRAMFILES",
    "PROGRAMFILES(X86)",
    "PROGRAMW6432",
    "COMMONPROGRAMFILES",
    "COMMONPROGRAMFILES(X86)",
    "COMMONPROGRAMW6432",
    "ALLUSERSPROFILE",
    "PUBLIC",
    "NUMBER_OF_PROCESSORS",
    "PROCESSOR_ARCHITECTURE",
    "OS",
];
/// Benign text the launcher plants under provider-like names in its own environment. It is not a
/// credential. Finding it in the harness means a variable crossed the boundary.
const SYNTHETIC_MARKER: &str = "synthetic-marker-not-a-credential";

/// What the launcher gave this process, checked against the allow-list. Only names are recorded.
/// Enforced when the launcher names a sandbox (`APOLLO_REVIEW_SANDBOX`); a bare run only records.
fn boundary() -> Value {
    let vars: Vec<(String, String)> = std::env::vars_os()
        .map(|(n, v)| {
            (
                n.to_string_lossy().into_owned(),
                v.to_string_lossy().into_owned(),
            )
        })
        .collect();
    let launcher = |name: &str| name.to_ascii_uppercase().starts_with("APOLLO_REVIEW_");
    let unexpected: Vec<&str> = vars
        .iter()
        .map(|(n, _)| n.as_str())
        .filter(|n| !launcher(n) && !ENV_ALLOW.contains(&n.to_ascii_uppercase().as_str()))
        .collect();
    let marked: Vec<&str> = vars
        .iter()
        .filter(|(_, v)| v.contains(SYNTHETIC_MARKER))
        .map(|(n, _)| n.as_str())
        .collect();
    let sandbox = std::env::var("APOLLO_REVIEW_SANDBOX").ok();
    let roots = [
        "TEMP",
        "TMP",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "HOME",
    ];
    let outside: Vec<&str> = match &sandbox {
        Some(sandbox) => {
            let sandbox = sandbox.to_ascii_lowercase().replace('/', "\\");
            roots
                .iter()
                .copied()
                .filter(|name| {
                    std::env::var(name)
                        .map(|v| {
                            !v.to_ascii_lowercase()
                                .replace('/', "\\")
                                .starts_with(&sandbox)
                        })
                        .unwrap_or(true)
                })
                .collect()
        }
        None => roots.to_vec(),
    };
    let path_entries: Vec<String> = std::env::var("PATH")
        .unwrap_or_default()
        .split(';')
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect();
    let enforced = sandbox.is_some();
    if enforced {
        assert!(
            unexpected.is_empty(),
            "environment names outside the allow-list: {unexpected:?}"
        );
        assert!(
            marked.is_empty(),
            "a synthetic provider marker reached the harness: {marked:?}"
        );
        assert!(
            outside.is_empty(),
            "profile roots outside the sandbox: {outside:?}"
        );
    }
    json!({
        "enforced": enforced,
        "environment_names": vars.len(),
        "unexpected_names": unexpected,
        "synthetic_marker_names": marked,
        "roots_outside_sandbox": outside,
        "path_entries": path_entries,
    })
}

fn install(ui: &Ui, source: &str, what: &str) {
    let lines: Vec<&str> = source
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect();
    let expression = lines.join("\n");
    assert_eq!(
        ui.0.settle(expression.trim().trim_end_matches(';')),
        json!({ "ok": "installed" }),
        "the {what} stand-in did not install"
    );
}

/// The state of the view the router shows now: the route the router drew (`body[data-route]`), the
/// page title it set, and what the content holds.
fn view(ui: &Ui) -> Value {
    ui.eval(
        "(() => { const a = document.getElementById('app'); const v = a.querySelector('.view') ?? a;
           const h = v.querySelector('h1, h2, [role=heading]');
           return { hash: location.hash, route: document.body.dataset.route ?? null, title: document.title,
                    state: a.dataset.state ?? null, heading: h ? h.textContent.trim() : null,
                    chars: v.innerText.length, controls: v.querySelectorAll('button, a[href], input, select, textarea').length }; })()",
    )
}

fn visit(ui: &Ui, hash: &str) -> Value {
    visit_timed(ui, hash).0
}

/// Open `hash` and measure in the page how long the router takes to draw it: from the hash change to
/// the route drawn, out of `loading`, and two animation frames later. Measured in the page, so the
/// bridge round trips of this harness are not part of it.
fn visit_timed(ui: &Ui, hash: &str) -> (Value, f64) {
    let drawn = ui.0.settle(&format!(
        "(async () => {{ const app = document.getElementById('app'); const t0 = performance.now();
           location.hash = '{hash}';
           while (performance.now() - t0 < 15000) {{
             if (document.body.dataset.route === '{hash}' && app.dataset.state && app.dataset.state !== 'loading') break;
             await new Promise((r) => setTimeout(r, 0));
           }}
           await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
           return performance.now() - t0; }})()"
    ));
    let ms = drawn["ok"].as_f64().unwrap_or(-1.0);
    (view(ui), (ms * 10.0).round() / 10.0)
}

/// Open `hash` and measure until `ready` holds, for a view that finishes after the router drew it.
fn visit_until(ui: &Ui, hash: &str, ready: &str) -> f64 {
    let drawn = ui.0.settle(&format!(
        "(async () => {{ const t0 = performance.now(); location.hash = '{hash}';
           while (performance.now() - t0 < 20000) {{ if ({ready}) break; await new Promise((r) => setTimeout(r, 0)); }}
           await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
           return performance.now() - t0; }})()"
    ));
    (drawn["ok"].as_f64().unwrap_or(-1.0) * 10.0).round() / 10.0
}

/// The file name of a route in a capture: `#/files/graph` is `files_graph`. An identifier (UUID) is
/// written `id`, because identifiers are generated per run and a capture is named by the route's shape.
fn route_slug(hash: &str) -> String {
    let is_uuid = |part: &str| {
        part.len() == 36
            && part.char_indices().all(|(i, c)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    c == '-'
                } else {
                    c.is_ascii_hexdigit()
                }
            })
    };
    hash.trim_start_matches("#/")
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .filter(|part| !part.is_empty())
        .map(|part| if is_uuid(part) { "id" } else { part })
        .collect::<Vec<_>>()
        .join("_")
}

/// D2.8b capture matrix: every route in every language, theme and width, each with the page's own
/// measurements beside its PNG. The matrix records overflow and unnamed controls and judges nothing:
/// the verdicts belong to the launcher and to the reviewers.
fn capture_matrix(ui: &Ui, folder: &Path, routes: &[(String, String)]) -> Value {
    std::fs::create_dir_all(folder).unwrap();
    let was = ui.text("document.documentElement.dataset.theme");
    let mut cells = Vec::new();
    for lang in ["en", "vi"] {
        for theme in ["light", "dark"] {
            show(ui, lang, theme);
            for width in WIDTHS {
                ui.0.window
                    .set_size(tauri::LogicalSize::new(width, 760.0))
                    .unwrap();
                ui.wait(&format!("window.innerWidth === {width}"));
                for (hash, _) in routes {
                    let (_, ms) = visit_timed(ui, hash);
                    ui.wait(&format!(
                        "(() => {{ const a = document.getElementById('app'); return a.classList.contains('bare') || a.classList.contains('mini') === ({width} < 1180); }})()"
                    ));
                    std::thread::sleep(Duration::from_millis(120));
                    let name = route_slug(hash);
                    write_cell(ui, folder, &name, width, theme, lang);
                    cells.push(json!({
                        "route": hash, "name": name, "lang": lang, "theme": theme,
                        "width": width, "draw_ms": ms,
                    }));
                }
            }
        }
    }
    show(ui, "en", &was);
    json!({ "folder": folder.file_name().map(|n| n.to_string_lossy().into_owned()), "cells": cells })
}

/// What a route is expected to show. `Unavailable` is a screen whose source is not registered;
/// `NotFound` is a route the router does not know. They are different views and never accepted
/// for one another.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Shown,
    Unavailable,
    NotFound,
}

/// The view must be the expected route, drawn by the router for that route, under its title, in
/// the expected kind of state. A stale view (the hash moved, the drawing did not) fails.
fn check(view: &Value, hash: &str, title: &str, kind: Kind) -> Result<(), String> {
    let mut bad = Vec::new();
    if view["hash"] != hash {
        bad.push(format!("hash is {} not {hash}", view["hash"]));
    }
    if view["route"] != hash {
        bad.push(format!("drawn route is {} not {hash}", view["route"]));
    }
    let want = format!("{title} · Apollo");
    if view["title"] != want.as_str() {
        bad.push(format!("title is {} not {want:?}", view["title"]));
    }
    let state = view["state"].as_str().unwrap_or("");
    let state_ok = match kind {
        Kind::Shown => !matches!(state, "" | "loading" | "unavailable" | "not_found"),
        Kind::Unavailable => state == "unavailable",
        Kind::NotFound => state == "not_found",
    };
    if !state_ok {
        bad.push(format!("state {state:?} is not a {kind:?} view"));
    }
    if view["chars"].as_u64().unwrap_or(0) == 0 {
        bad.push("nothing rendered".into());
    }
    if bad.is_empty() {
        Ok(())
    } else {
        Err(format!("{hash}: {}", bad.join("; ")))
    }
}

/// Destinations the proof expects in the sidebar, from the v0.0.1 navigation and the D2.7 screens.
/// It is written here, not read from the renderer, so a destination that disappears from the
/// renderer fails the proof. Order is compared separately: v0.0.1 puts Schedules before Activity.
const SIDEBAR: [&str; 14] = [
    "new",
    "home",
    "chat",
    "inbox",
    "activity",
    "files",
    "knowledge",
    "agents",
    "usage",
    "schedules",
    "skills",
    "mcp",
    "labs",
    "settings",
];
/// Sidebar destination, the hash its link opens and the page title there.
const DESTINATIONS: [(&str, &str, &str); 13] = [
    ("home", "#/home", "Home"),
    ("chat", "#/chat", "New goal"),
    ("inbox", "#/inbox", "Inbox"),
    ("activity", "#/activity", "Activity"),
    ("files", "#/files", "Files"),
    ("knowledge", "#/knowledge", "Knowledge"),
    ("agents", "#/agents", "Agents"),
    ("usage", "#/usage", "Usage"),
    ("schedules", "#/schedules", "Schedules"),
    ("skills", "#/skills", "Skills"),
    ("mcp", "#/mcp", "MCP"),
    ("labs", "#/labs", "Labs"),
    ("settings", "#/settings/general", "General · Settings"),
];
/// The route and state ledger (D2.8b). The same file feeds `scripts/review_ledger.py`, which checks
/// every name in it, so a route cannot be listed without being opened here.
const LEDGER: &str = include_str!("review_ledger.json");
const LEDGER_NAME: &str = "review_ledger.json";

/// Direct links in the same session and the title each one shows: the ledger's fixed routes, in
/// order, each once. Routes with an identifier (`dynamic`) are opened separately against seeded runs.
fn ledger_routes() -> Vec<(String, String)> {
    let ledger: Value = serde_json::from_str(LEDGER).expect("review ledger is not JSON");
    let mut out: Vec<(String, String)> = Vec::new();
    for screen in ledger["screens"].as_array().unwrap() {
        for route in screen["routes"].as_array().unwrap() {
            if route["dynamic"] == true {
                continue;
            }
            let pair = (
                route["hash"].as_str().unwrap().to_string(),
                route["title"].as_str().unwrap().to_string(),
            );
            if !out.contains(&pair) {
                out.push(pair);
            }
        }
    }
    out
}

/// The ledger's identifier routes with the placeholders filled from the seeded run.
fn ledger_dynamic(run: Uuid, report: Uuid, evidence: Uuid) -> Vec<(String, String)> {
    let ledger: Value = serde_json::from_str(LEDGER).expect("review ledger is not JSON");
    let mut out = Vec::new();
    for screen in ledger["screens"].as_array().unwrap() {
        for route in screen["routes"].as_array().unwrap() {
            if route["dynamic"] != true {
                continue;
            }
            let hash = route["hash"].as_str().unwrap();
            let target = if hash.contains("/evidence/") {
                evidence
            } else {
                report
            };
            let hash = hash
                .replace(":attempt", &run.to_string())
                .replace(":run", &run.to_string())
                .replace(":ref", &target.to_string());
            out.push((hash, route["title"].as_str().unwrap().to_string()));
        }
    }
    out
}

/// Expected destinations that the sidebar lacks, and sidebar entries nobody expected.
fn sidebar_diff(dom: &[String]) -> (Vec<String>, Vec<String>) {
    let missing = SIDEBAR
        .iter()
        .filter(|id| !dom.iter().any(|d| d == *id))
        .map(|s| s.to_string())
        .collect();
    let extra = dom
        .iter()
        .filter(|d| !SIDEBAR.contains(&d.as_str()))
        .cloned()
        .collect();
    (missing, extra)
}

fn sidebar_ids(ui: &Ui) -> Vec<String> {
    ui.eval("[...document.querySelectorAll('.side [data-k^=\"nav-\"]')].map((e) => e.dataset.k.slice(4))")
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect()
}

fn end_marker(page: &Page, port: u16) {
    let end = format!("http://{END_HOST}:{port}/");
    page.eval(&format!(
        "(() => {{ const l = document.createElement('link'); l.rel = 'preconnect'; l.href = {end:?};
           document.head.append(l); }})()"
    ));
}

fn egress_of(log: &NetLog) -> Value {
    json!({
        "captured": true,
        "events": log.events,
        "resolver_hosts": log.requested_hosts(),
        "resolution_work": log.resolution_work(),
        "connect_attempts": log.connect_attempts(),
        "host_resolver_rules": log.command_line.contains("--host-resolver-rules=\"MAP * ~NOTFOUND\""),
    })
}

/// The conditions the capture must meet. `end_host` is the proof's own marker host, which the
/// resolver rules answer with the same no-such-host result.
fn assert_no_egress(egress: &Value, label: &str) {
    assert_eq!(
        egress["captured"], true,
        "{label}: no network capture: {egress}"
    );
    assert_eq!(
        egress["host_resolver_rules"], true,
        "{label}: resolver rules missing"
    );
    assert_eq!(
        egress["connect_attempts"],
        json!([]),
        "{label}: the window attempted a connection"
    );
    assert_eq!(
        egress["resolution_work"],
        json!([]),
        "{label}: the window resolved a host"
    );
    let outside: Vec<_> = egress["resolver_hosts"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .filter(|h| !h.contains("~notfound") && !h.contains(END_HOST))
        .collect();
    assert!(
        outside.is_empty(),
        "{label}: resolver asked for {outside:?}"
    );
}

/// Seconds a bounded hold lasts: `APOLLO_REVIEW_HOLD=<seconds>`. Any other value holds until the
/// window is closed.
fn hold_limit(value: &str) -> Option<Duration> {
    value.parse::<u64>().ok().map(Duration::from_secs)
}

fn host(dir: &Path) {
    let hold = std::env::var("APOLLO_REVIEW_HOLD").ok();
    let report_path = std::env::var_os("APOLLO_REVIEW_REPORT").map(std::path::PathBuf::from);
    let capture_folder = std::env::var_os("APOLLO_REVIEW_CAPTURES").map(std::path::PathBuf::from);
    let nonce = std::env::var("APOLLO_REVIEW_NONCE").ok();
    let boundary = boundary();
    let netlog = dir.join("review-netlog.json");
    let end = TcpListener::bind("127.0.0.1:0").unwrap();
    let end_port = end.local_addr().unwrap().port();

    let (runtime, root, fixture, generation) =
        attached_to_fixture_with(dir, |fixture| workspace::advertise_with(fixture, true));
    project_with_source(&fixture);
    let run_id = Uuid::new_v4();
    let (report_id, evidence_id) = (Uuid::new_v4(), Uuid::new_v4());
    let (report, report_sha) = content(run_id, report_id, REPORT);
    let (evidence, evidence_sha) = content(run_id, evidence_id, EVIDENCE);
    let mut run = settled_run(run_id);
    run["goal"] = json!("Compare the two retention notes");
    run["report"] = json!({ "ref_id": report_id, "sha256": report_sha, "kind": "report" });
    run["evidence"] = json!([{ "ref_id": evidence_id, "sha256": evidence_sha, "kind": "quote" }]);
    run["checks"] = json!([
        { "code": "pinned_revisions_valid", "status": "passed", "evidence": [] },
        { "code": "citation_resolves", "status": "passed", "evidence": [{ "ref_id": evidence_id, "sha256": evidence_sha, "kind": "quote" }] },
        { "code": "report_structure_valid", "status": "passed", "evidence": [] },
    ]);
    surfaces(&fixture, vec![], vec![], vec![run.clone()]);
    fixture.reply(
        &format!("/v1/run-summaries/{run_id}"),
        Reply::Json(200, json!({ "data": run })),
    );
    fixture.reply(
        &format!("/v1/runs/{run_id}/artifacts/{report_id}"),
        Reply::Json(200, report),
    );
    fixture.reply(
        &format!("/v1/runs/{run_id}/evidence/{evidence_id}"),
        Reply::Json(200, evidence),
    );
    let discovery = fixture.discovery.clone();
    let profile_root = root.clone();
    let (sender, receiver) = std::sync::mpsc::channel();
    with_window_netlog(&root, shell::context(), generation, &netlog, {
        let netlog = netlog.clone();
        let hold = hold.clone();
        let profile_root = profile_root.clone();
        let report_path = report_path.clone();
        let capture_folder = capture_folder.clone();
        let dir = dir.to_path_buf();
        move |page| {
            let ui = Ui(&page);
            ui.wait("document.getElementById('app').dataset.state");
            english(&ui);
            let status = workspace::status("ready", "complete", 1, Value::Null, json!([]));
            // Order matters: each seam wraps what the earlier one left on the renderer's modules.
            install(&ui, WORKSPACE, "workspace");
            ui.eval(&format!(
                "Object.assign(window.__fx.cfg, {}), true",
                json!({ "status": status, "checks": {}, "picks": [], "send": {} })
            ));
            install(&ui, FILES, "files");
            install(&ui, SPACE, "surface group 1");
            install(&ui, SPACE2, "surface group 2");
            ui.eval(&format!(
                "window.__sf.enable({SOURCES}), window.dispatchEvent(new Event('focus')), true"
            ));
            ui.wait("document.querySelector('[data-k=\"nav-files\"]') && document.querySelector('[data-k=\"nav-labs\"]')");

            // The four seams, and which of them owns which models.
            let seams = ui.eval("({ workspace: !!window.__fx, files: !!window.__fz, surfaces: !!window.__sf, models: Object.keys(window.__sf.models).sort() })");
            assert_eq!(seams["workspace"], true);
            assert_eq!(seams["files"], true);
            assert_eq!(seams["surfaces"], true);
            let mut models = [
                "knowledge",
                "filesGraph",
                "agents",
                "usage",
                "notifications",
                "schedules",
                "skills",
                "mcp",
                "labs",
                "documentFormats",
            ];
            models.sort_unstable();
            assert_eq!(
                seams["models"],
                json!(models),
                "the surface models are not the two groups together"
            );

            // Sidebar: every expected destination is present, none is unexpected.
            let sidebar = sidebar_ids(&ui);
            let (missing, extra) = sidebar_diff(&sidebar);
            assert!(
                missing.is_empty() && extra.is_empty(),
                "sidebar: missing {missing:?}, unexpected {extra:?}"
            );
            let order_matches_v0_0_1 = sidebar.iter().position(|d| d == "schedules")
                < sidebar.iter().position(|d| d == "activity");

            // Every destination through its own link: the route opens, the router draws it, the
            // title and state are the expected ones.
            let mut clicked = Vec::new();
            let mut failures: Vec<String> = Vec::new();
            for (id, hash, title) in DESTINATIONS {
                ui.click(&format!("nav-{id}"));
                ui.wait(&format!("location.hash === '{hash}'"));
                ui.wait("document.getElementById('app').dataset.state !== 'loading'");
                let seen = view(&ui);
                if let Err(why) = check(&seen, hash, title, Kind::Shown) {
                    failures.push(format!("click {id}: {why}"));
                }
                clicked.push(json!({ "nav": id, "view": seen }));
            }

            // Direct links in the same session.
            let mut routes = Vec::new();
            let fixed = ledger_routes();
            let dynamic = ledger_dynamic(run_id, report_id, evidence_id);
            for (hash, title) in fixed.iter().chain(dynamic.iter()) {
                let (seen, draw_ms) = visit_timed(&ui, hash);
                if let Err(why) = check(&seen, hash, title, Kind::Shown) {
                    failures.push(format!("visit {why}"));
                }
                routes.push(json!({ "route": hash, "view": seen, "draw_ms": draw_ms }));
            }
            // The large Explorer: 1,444 files, searched in every folder. Measured until the list
            // holds every match.
            let explorer_ms = visit_until(
                &ui,
                "#/files/c/c0000000-0000-4000-8000-000000000004?q=file-&scope=all",
                "document.querySelector('.wlist')?.dataset.rows === '1444'",
            );
            assert!(
                failures.is_empty(),
                "navigation did not reach the expected views: {failures:#?}"
            );

            // Negative controls: each fault is injected and the proof's own checks must reject it.
            // Missing destination: take one link out of the live sidebar.
            ui.eval("document.querySelector('.side [data-k=\"nav-schedules\"]').remove(), true");
            let (lost, _) = sidebar_diff(&sidebar_ids(&ui));
            assert_eq!(
                lost,
                ["schedules"],
                "a removed destination was not reported"
            );
            ui.eval("window.__sf.redraw(), true");
            ui.wait("document.querySelector('.side [data-k=\"nav-schedules\"]')");
            // Wrong view: Usage is drawn and is not Schedules.
            let usage = visit(&ui, "#/usage");
            let wrong = check(&usage, "#/schedules", "Schedules", Kind::Shown)
                .expect_err("a wrong view was accepted");
            // Stale view: the hash moves without the router drawing it.
            ui.eval("history.replaceState(null, '', '#/mcp'), true");
            let stale_seen = view(&ui);
            let stale = check(&stale_seen, "#/mcp", "MCP", Kind::Shown)
                .expect_err("a stale view was accepted");
            // Unknown route: not found, and not accepted as a shown view or as an unavailable one.
            let unknown_seen = visit(&ui, "#/nope-route");
            check(&unknown_seen, "#/nope-route", "Not found", Kind::NotFound)
                .expect("an unknown route is not the not-found view");
            let unknown_as_shown = check(&unknown_seen, "#/nope-route", "Not found", Kind::Shown)
                .expect_err("an unknown route was accepted as shown");
            let unknown_as_unavailable = check(
                &unknown_seen,
                "#/nope-route",
                "Not found",
                Kind::Unavailable,
            )
            .expect_err("an unknown route was accepted as unavailable");
            // Expected unavailable: a screen without its source is the unavailable view, and is
            // not mistaken for an unknown route.
            ui.eval("window.__sf.disable(['labs']), true");
            let unavailable_seen = visit(&ui, "#/labs");
            check(&unavailable_seen, "#/labs", "Labs", Kind::Unavailable)
                .expect("a screen without its source is not the unavailable view");
            let unavailable_as_notfound =
                check(&unavailable_seen, "#/labs", "Labs", Kind::NotFound)
                    .expect_err("an unavailable view was accepted as not found");
            let unavailable_as_shown = check(&unavailable_seen, "#/labs", "Labs", Kind::Shown)
                .expect_err("an unavailable view was accepted as shown");
            ui.eval("window.__sf.enable(['labs']), true");
            let negative_controls = json!({
                "missing_destination": ["schedules"],
                "wrong_view": wrong,
                "stale_view": stale,
                "unknown_route_as_shown": unknown_as_shown,
                "unknown_route_as_unavailable": unknown_as_unavailable,
                "unavailable_as_not_found": unavailable_as_notfound,
                "unavailable_as_shown": unavailable_as_shown,
                "unknown_route_view": unknown_seen,
                "unavailable_view": unavailable_seen,
            });

            // One observed action per seam. Group 1 and group 2 run through their own controls, the
            // workspace and Files seams through the bridge. Each is asserted by name and receiver.
            visit(&ui, "#/notifications");
            ui.wait("document.querySelector('[data-k=\"nt-n2\"]')");
            ui.click("nt-n2");
            ui.wait("window.__sf.calls.some((c) => c.name === 'notifications.read')");
            visit(&ui, "#/schedules/s1");
            ui.wait("document.querySelector('[data-k=\"sch-pause\"]')");
            ui.click("sch-pause");
            ui.wait("window.__sf.calls.some((c) => c.name === 'schedules.pause')");
            let composition = ui.0.settle(
                "(async () => { const { bridge } = await import('./js/bridge.js');
                   const a = await bridge.intentCreate('document_write', { document_id: 'x', expected_parent: 1, text: 't' });
                   const b = await bridge.intentCreate('workspace_relocate', {});
                   await bridge.intentDiscard(a.intent_id); await bridge.intentDiscard(b.intent_id);
                   const kinds = (log) => log.filter((c) => c.command === 'intent_create').map((c) => c.args.kind);
                   return { workspace: kinds(window.__fx.calls), files: kinds(window.__fz.calls) }; })()",
            );
            assert_eq!(
                composition,
                json!({ "ok": { "workspace": ["workspace_relocate"], "files": ["document_write"] } }),
                "an intent reached the wrong seam"
            );
            let surface_calls =
                ui.eval("window.__sf.calls.map((c) => ({ name: c.name, payload: c.payload }))");
            assert_eq!(
                surface_calls,
                json!([
                    { "name": "notifications.read", "payload": { "id": "n2" } },
                    { "name": "schedules.pause", "payload": { "id": "s1" } },
                ]),
                "the surface seams did not record exactly one action each"
            );
            let receivers = ui.eval("({ notifications_n2_unread: window.__sf.models.notifications.items.find((i) => i.id === 'n2').unread, schedules_s1: window.__sf.models.schedules.items.find((i) => i.id === 's1').status })");
            assert_eq!(
                receivers["notifications_n2_unread"], false,
                "group 1 model was not the receiver"
            );
            assert_eq!(
                receivers["schedules_s1"], "paused",
                "group 2 model was not the receiver"
            );
            let files_calls = ui.eval("[...new Set(window.__fz.calls.map((c) => c.command))]");
            let workspace_calls = ui.eval("[...new Set(window.__fx.calls.map((c) => c.command))]");
            for kind in ["document_write", "workspace_relocate"] {
                let own = if kind == "document_write" {
                    &files_calls
                } else {
                    &workspace_calls
                };
                assert!(
                    own.as_array().unwrap().iter().any(|c| c == "intent_create"),
                    "{kind}: the owning seam logged no intent"
                );
            }

            // The capture matrix, when the launcher asks for one. It runs in the same window after
            // every check above, and its network use is part of the lifetime capture below.
            let capture = capture_folder.as_deref().map(|folder| {
                let all: Vec<(String, String)> =
                    fixed.iter().chain(dynamic.iter()).cloned().collect();
                capture_matrix(&ui, folder, &all)
            });
            // Egress of the proof: the window's own resolver rules and its network log up to a marker.
            let size = ui.eval("({ w: innerWidth, h: innerHeight, lang: document.documentElement.lang, theme: document.documentElement.dataset.theme })");
            end_marker(&page, end_port);
            let log = NetLog::try_read(&netlog, end_port);
            let proof_egress = match &log {
                Ok(log) => egress_of(log),
                Err(error) => json!({ "captured": false, "error": error }),
            };
            page.assert_no_secret(&discovery);
            let report = json!({
                "scene": "review_host",
                "nonce": nonce,
                "harness_exe": std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default(),
                "apollo_exe_env": env!("CARGO_BIN_EXE_apollo"),
                "boundary": boundary,
                "seams": seams,
                "sidebar": sidebar,
                "sidebar_order_matches_v0_0_1": order_matches_v0_0_1,
                "navigation_clicks": clicked,
                "routes": routes,
                "negative_controls": negative_controls,
                "actions": {
                    "workspace": composition["ok"]["workspace"],
                    "files": composition["ok"]["files"],
                    "surface_group_1": surface_calls[0],
                    "surface_group_2": surface_calls[1],
                    "receivers": receivers,
                },
                "calls": { "workspace": workspace_calls, "files": files_calls },
                "ledger": {
                    "fixed_routes": fixed.iter().map(|(h, _)| h).collect::<Vec<_>>(),
                    "dynamic_routes": dynamic.iter().map(|(h, _)| h).collect::<Vec<_>>(),
                    "file": LEDGER_NAME,
                },
                "observed_checks": ["files-write-intent", "notifications-read", "schedules-pause", "workspace-relocate-intent"],
                "performance": { "explorer_big_search_ms": explorer_ms },
                "capture": capture,
                "window": size,
                "profile_under_disposable_dir": profile_root.starts_with(dir),
                "proof_egress": proof_egress,
                "hold": hold,
            });
            sender.send(report.clone()).unwrap();
            if let Some(path) = &report_path {
                std::fs::write(path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
            }
            if let Some(value) = hold {
                // A person reviews the session. The proof is done, so nothing evaluates in the page
                // from here on. Closing the window, or the bounded time, ends the host.
                println!("review host open; close the window to end");
                let until = hold_limit(&value).map(|limit| Instant::now() + limit);
                while page.window.is_visible().is_ok() && until.is_none_or(|t| Instant::now() < t) {
                    std::thread::sleep(Duration::from_millis(500));
                }
            }
        }
    });
    let mut report = receiver.recv().unwrap();
    assert!(
        profile_root.starts_with(dir),
        "profile outside the disposable directory"
    );
    assert_eq!(report["profile_under_disposable_dir"], true);
    assert_no_egress(&report["proof_egress"], "proof");
    // The whole life of the window, read after it closed: the proof and any hold.
    let lifetime = std::fs::read_to_string(&netlog)
        .ok()
        .and_then(|text| NetLog::parse(&text))
        .map_or_else(
            || json!({ "captured": false, "error": "the network log was not readable after the window closed" }),
            |log| egress_of(&log),
        );
    assert_no_egress(&lifetime, "lifetime");
    report["lifetime_egress"] = lifetime;
    report["lifetime_egress_complete"] = json!(true);
    if let Some(path) = &report_path {
        std::fs::write(path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    }
    drop(end);
    drop(runtime);
}
