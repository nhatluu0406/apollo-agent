//! D2.8a review host: one process, one window and the production renderer, with the workspace,
//! Files and both surface-group stand-ins installed together. It proves that the four test seams
//! coexist and that the whole v0.0.1 navigation is reachable from one session. Nothing here ships.
//!
//! Run it as a scene (`native_review_host`) for the proof. For a person, run the test executable
//! directly with `APOLLO_REVIEW_HOLD=1`: after the proof the window stays open until it is closed.
//! `APOLLO_REVIEW_REPORT` names the JSON file that receives the evidence.

use std::net::TcpListener;
use std::path::Path;
use std::time::Duration;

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

/// Environment names that could give a provider or CLI access. The proof removes them before the
/// window opens, so no child process inherits one.
fn scrub_environment() -> usize {
    let hostile = [
        "API_KEY",
        "TOKEN",
        "SECRET",
        "ANTHROPIC",
        "OPENAI",
        "GEMINI",
        "GOOGLE_",
        "CODEX",
        "CLAUDE",
        "GITHUB_",
        "GH_",
    ];
    let names: Vec<_> = std::env::vars_os()
        .map(|(name, _)| name)
        .filter(|name| {
            let upper = name.to_string_lossy().to_ascii_uppercase();
            hostile.iter().any(|word| upper.contains(word))
        })
        .collect();
    for name in &names {
        std::env::remove_var(name);
    }
    names.len()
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

/// The state of the view the router shows now.
fn view(ui: &Ui) -> Value {
    ui.eval(
        "(() => { const a = document.getElementById('app'); const v = a.querySelector('.view') ?? a;
           const h = v.querySelector('h1, h2, [role=heading]');
           return { hash: location.hash, state: a.dataset.state ?? null, heading: h ? h.textContent.trim() : null,
                    chars: v.innerText.length, controls: v.querySelectorAll('button, a[href], input, select, textarea').length }; })()",
    )
}

fn visit(ui: &Ui, hash: &str) -> Value {
    ui.eval(&format!("location.hash = '{hash}', true"));
    ui.wait(&format!("location.hash === '{hash}'"));
    ui.wait("document.getElementById('app').dataset.state !== 'loading'");
    std::thread::sleep(Duration::from_millis(150));
    view(ui)
}

fn end_marker(page: &Page, port: u16) {
    let end = format!("http://{END_HOST}:{port}/");
    page.eval(&format!(
        "(() => {{ const l = document.createElement('link'); l.rel = 'preconnect'; l.href = {end:?};
           document.head.append(l); }})()"
    ));
}

fn host(dir: &Path) {
    let scrubbed = scrub_environment();
    let hold = std::env::var_os("APOLLO_REVIEW_HOLD").is_some();
    let report_path = std::env::var_os("APOLLO_REVIEW_REPORT").map(std::path::PathBuf::from);
    let netlog = dir.join("review-netlog.json");
    let end = TcpListener::bind("127.0.0.1:0").unwrap();
    let end_port = end.local_addr().unwrap().port();

    let (runtime, root, fixture, generation) =
        attached_to_fixture_with(dir, |fixture| workspace::advertise_with(fixture, true));
    project_with_source(&fixture);
    surfaces(&fixture, vec![], vec![], vec![settled_run(Uuid::new_v4())]);
    let discovery = fixture.discovery.clone();
    let profile_root = root.clone();
    let (sender, receiver) = std::sync::mpsc::channel();
    with_window_netlog(&root, shell::context(), generation, &netlog, {
        let netlog = netlog.clone();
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

            let seams = ui.eval("({ workspace: !!window.__fx, files: !!window.__fz, surfaces: !!window.__sf, surfaces2: !!window.__sf.models.schedules, models: Object.keys(window.__sf.models) })");
            assert_eq!(seams["workspace"], true);
            assert_eq!(seams["files"], true);
            assert_eq!(seams["surfaces"], true);
            assert_eq!(seams["surfaces2"], true);

            // Every sidebar destination through its own link, as a pointer would.
            let nav = ui.eval("[...document.querySelectorAll('.side [data-k^=\"nav-\"]')].map((e) => e.dataset.k.slice(4))");
            let mut clicked = Vec::new();
            for id in nav.as_array().unwrap().iter().filter_map(Value::as_str) {
                if id == "new" {
                    continue;
                }
                ui.click(&format!("nav-{id}"));
                ui.wait(&format!("location.hash.startsWith('#/{id}')"));
                ui.wait("document.getElementById('app').dataset.state !== 'loading'");
                clicked.push(json!({ "nav": id, "view": view(&ui) }));
            }
            let sidebar = nav.clone();

            // Representative states below the top level, reached by direct link in the same session.
            let deep: Vec<Value> = [
                "#/home",
                "#/chat",
                "#/inbox",
                "#/activity",
                "#/files",
                "#/files/graph",
                "#/files/doc/d0000000-0000-4000-8000-000000000001",
                "#/knowledge",
                "#/knowledge/notes/t/t0",
                "#/knowledge/notes/audit",
                "#/knowledge/notes/graph",
                "#/agents",
                "#/agents/manager/memory",
                "#/usage",
                "#/notifications",
                "#/schedules",
                "#/schedules/s1",
                "#/skills",
                "#/skills/review",
                "#/mcp",
                "#/mcp/web",
                "#/labs",
                "#/labs/site",
                "#/labs/site/changes",
                "#/settings/general",
                "#/settings/documents",
            ]
            .iter()
            .map(|hash| json!({ "route": hash, "view": visit(&ui, hash) }))
            .collect();

            // One action per seam in the same session, and intents routed to the owning seam.
            visit(&ui, "#/schedules/s1");
            ui.wait("document.querySelector('[data-k=\"sch-pause\"]')");
            ui.click("sch-pause");
            ui.wait("window.__sf.calls.some((c) => c.name === 'schedules.pause')");
            ui.eval("window.__sf.models.schedules.items[0].status = 'active', window.__sf.redraw(), true");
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

            let calls = ui.eval("({ workspace: window.__fx.calls.map((c) => c.command), files: [...new Set(window.__fz.calls.map((c) => c.command))], surfaces: window.__sf.calls.length })");
            let mut missing = Vec::new();
            for entry in &deep {
                let view = &entry["view"];
                if view["chars"].as_u64().unwrap_or(0) == 0 || view["state"].is_null() {
                    missing.push(entry["route"].clone());
                }
            }

            // Egress: the window's own resolver rules and its network log.
            let size = ui.eval("({ w: innerWidth, h: innerHeight, lang: document.documentElement.lang, theme: document.documentElement.dataset.theme })");
            end_marker(&page, end_port);
            let log = NetLog::try_read(&netlog, end_port);
            let egress = match &log {
                Ok(log) => json!({
                    "captured": true,
                    "events": log.events,
                    "resolver_hosts": log.requested_hosts(),
                    "resolution_work": log.resolution_work(),
                    "connect_attempts": log.connect_attempts(),
                    "host_resolver_rules": log.command_line.contains("--host-resolver-rules=\"MAP * ~NOTFOUND\""),
                }),
                Err(error) => json!({ "captured": false, "error": error }),
            };
            page.assert_no_secret(&discovery);
            let report = json!({
                "scene": "review_host",
                "seams": seams,
                "sidebar": sidebar,
                "navigation_clicks": clicked,
                "routes": deep,
                "empty_or_stateless_routes": missing,
                "calls": calls,
                "composition": composition["ok"],
                "window": size,
                "profile_is_disposable": true,
                "environment_names_removed": scrubbed,
                "egress": egress,
            });
            sender.send(report.clone()).unwrap();
            if let Some(path) = &report_path {
                std::fs::write(path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
            }
            if hold {
                // A person reviews the session. The proof is done, so nothing evaluates in the page
                // from here on. Closing the window ends the host.
                println!("review host open; close the window to end");
                while page.window.is_visible().is_ok() {
                    std::thread::sleep(Duration::from_millis(500));
                }
            }
        }
    });
    let report = receiver.recv().unwrap();
    assert!(
        profile_root.starts_with(dir),
        "profile outside the disposable directory"
    );
    assert_eq!(
        report["egress"]["captured"], true,
        "no network capture: {}",
        report["egress"]
    );
    assert_eq!(report["egress"]["host_resolver_rules"], true);
    assert_eq!(
        report["egress"]["connect_attempts"],
        json!([]),
        "the window attempted a connection"
    );
    assert_eq!(
        report["egress"]["resolution_work"],
        json!([]),
        "the window resolved a host"
    );
    let outside: Vec<_> = report["egress"]["resolver_hosts"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .filter(|h| !h.contains("~notfound") && !h.contains(END_HOST))
        .collect();
    assert!(outside.is_empty(), "resolver asked for {outside:?}");
    drop(end);
    drop(runtime);
}
