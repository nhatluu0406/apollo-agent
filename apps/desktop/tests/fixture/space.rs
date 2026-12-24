//! D2.7 scenes: Knowledge, the Files and Knowledge graphs, Agents and private Memory, Usage and
//! Notifications, then the later group. `space_bridge.js` registers view-model sources in the
//! renderer's `surfaces` registry from the test page. Production registers none, which the first
//! scene proves. Nothing here ships.

use std::path::Path;

use serde_json::Value;
use uuid::Uuid;

use super::*;

const SPACE: &str = include_str!("space_bridge.js");
const SPACE2: &str = include_str!("space2_bridge.js");

fn install_space(ui: &Ui, sources: &[&str]) {
    for script in [SPACE, SPACE2] {
        let source: Vec<&str> = script
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect();
        let expression = source.join("\n");
        assert_eq!(
            ui.0.settle(expression.trim().trim_end_matches(';')),
            serde_json::json!({ "ok": "installed" }),
            "the view-model stand-in did not install"
        );
    }
    let list = serde_json::to_string(sources).unwrap();
    ui.eval(&format!("window.__sf.enable({list}), true"));
}

/// An attached runner with one settled run, English, and the given sources registered.
fn space_scene(
    dir: &Path,
    sources: &'static [&'static str],
    body: impl FnOnce(&Ui) + Send + 'static,
) {
    scene(
        dir,
        |fixture| {
            project_with_source(fixture);
            surfaces(fixture, vec![], vec![], vec![settled_run(Uuid::new_v4())]);
        },
        move |ui| {
            ui.wait("location.hash === '#/home'");
            english(ui);
            if !sources.is_empty() {
                install_space(ui, sources);
            }
            body(ui);
        },
    );
}

/// As `space_scene`, with the Files entry too: the runner advertises documents and the folder is
/// ready, so the sidebar lists every destination the product can show.
fn full_scene(
    dir: &Path,
    sources: &'static [&'static str],
    body: impl FnOnce(&Ui) + Send + 'static,
) {
    super::workspace::files::files_scene(
        dir,
        super::workspace::files::ready_cfg(),
        "",
        move |ui| {
            install_space(ui, sources);
            ui.wait("document.querySelector('[data-k=\"nav-knowledge\"]')");
            body(ui);
        },
    );
}

fn go(ui: &Ui, hash: &str) {
    ui.eval(&format!("location.hash = '{hash}', true"));
    ui.wait(&format!("location.hash === '{hash}'"));
}

fn sf(ui: &Ui, script: &str) {
    ui.eval(&format!(
        "(() => {{ {script} }})(), window.__sf.redraw(), true"
    ));
}

fn count(ui: &Ui, selector: &str) -> u64 {
    ui.eval(&format!("document.querySelectorAll('{selector}').length"))
        .as_u64()
        .unwrap()
}

fn sf_calls(ui: &Ui, name: &str) -> u64 {
    ui.eval(&format!(
        "window.__sf.calls.filter((c) => c.name === '{name}').length"
    ))
    .as_u64()
    .unwrap()
}

fn page_text(ui: &Ui) -> String {
    ui.text("document.getElementById('app').innerText")
}

fn palette(ui: &Ui, query: &str) -> Vec<String> {
    ui.click("palette-open");
    ui.wait("document.querySelector('[data-k=\"palette-field\"]')");
    ui.eval(&format!("(() => {{ const f = document.querySelector('[data-k=\"palette-field\"]'); f.value = {}; f.dispatchEvent(new Event('input', {{ bubbles: true }})); }})(), true", serde_json::to_string(query).unwrap()));
    std::thread::sleep(std::time::Duration::from_millis(250));
    let rows = ui.eval("[...document.querySelectorAll('.pal-item')].map((e) => e.textContent)");
    ui.eval("document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true })), true");
    ui.wait("!document.querySelector('[data-k=\"palette-field\"]')");
    rows.as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect()
}

/// The screens have no entry point in production: no sidebar entry, no bell, no palette row, no
/// shortcut, and a direct link opens the unavailable view with nothing in it.
pub(super) fn production_absent(dir: &Path) {
    space_scene(dir, &[], |ui| {
        for id in [
            "knowledge",
            "agents",
            "usage",
            "schedules",
            "skills",
            "mcp",
            "labs",
        ] {
            assert_eq!(
                count(ui, &format!("[data-k=\"nav-{id}\"]")),
                0,
                "{id} in the sidebar"
            );
        }
        assert_eq!(count(ui, "[data-k=\"bell\"]"), 0);
        assert_eq!(ui.eval("[...document.querySelectorAll('.side-scroll [data-k^=\"nav-\"]')].map((e) => e.dataset.k).join()"), "nav-new,nav-home,nav-chat,nav-inbox,nav-activity", "only the delivered destinations");
        for hash in [
            "#/knowledge",
            "#/knowledge/notes/graph",
            "#/agents",
            "#/agents/manager/memory",
            "#/usage",
            "#/notifications",
            "#/files/graph",
            "#/schedules",
            "#/skills",
            "#/mcp",
            "#/labs",
            "#/settings/documents",
        ] {
            go(ui, hash);
            ui.wait("document.querySelector('[data-state=\"unavailable\"], [data-state=\"not_found\"]')");
            assert!(count(ui, "[data-k^=\"kn-\"], [data-k^=\"ag-\"], [data-k^=\"us-\"], [data-k^=\"nt-\"], .gmap") == 0, "{hash} shows content");
        }
        for query in [
            "Knowledge",
            "Agents",
            "Usage",
            "Schedules",
            "Retention",
            "Memory",
        ] {
            let rows = palette(ui, query);
            assert!(
                rows.iter().all(|r| !r.contains("Knowledge")
                    && !r.contains("Agents")
                    && !r.contains("Usage")
                    && !r.contains("Schedules")),
                "{query}: {rows:?}"
            );
        }
        // Alt+5 is past the last destination: the route stays.
        go(ui, "#/home");
        ui.eval("document.dispatchEvent(new KeyboardEvent('keydown', { key: '5', altKey: true, bubbles: true })), true");
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert_eq!(ui.text("location.hash"), "#/home");
        assert_eq!(ui.eval("typeof window.__sf"), "undefined");
    });
}

/// Knowledge: topics with readers and status, search, a staged topic with Publish, the audit list with
/// one action per item, and the Knowledge graph in its list and map forms.
pub(super) fn knowledge(dir: &Path) {
    space_scene(dir, &["knowledge", "agents"], |ui| {
        ui.wait("document.querySelector('[data-k=\"nav-knowledge\"]')");
        assert_eq!(
            ui.text("document.querySelector('[data-k=\"nav-knowledge\"]').getAttribute('href')"),
            "#/knowledge"
        );
        go(ui, "#/knowledge");
        ui.wait("document.querySelector('[data-topic]')");
        assert_eq!(
            count(ui, "[data-topic]"),
            4,
            "the topics of the first project only"
        );
        assert!(page_text(ui).contains("Shared Knowledge"));
        assert!(ui
            .text("document.querySelector('[data-topic=\"t2\"]').textContent")
            .contains("no agent can read it yet"));
        matrix(ui, "knowledge-topics");
        // Search narrows by title and body, and an unknown term shows the empty match state.
        ui.eval("(() => { const i = document.querySelector('[data-k=\"kn-search\"]'); i.value = 'nightly'; i.dispatchEvent(new Event('input', { bubbles: true })); })(), true");
        ui.wait("document.querySelectorAll('[data-topic]').length === 1");
        ui.eval("(() => { const i = document.querySelector('[data-k=\"kn-search\"]'); i.value = 'zzz'; i.dispatchEvent(new Event('input', { bubbles: true })); })(), true");
        ui.wait("document.querySelector('[data-state=\"no_match\"]')");
        ui.eval("(() => { const i = document.querySelector('[data-k=\"kn-search\"]'); i.value = ''; i.dispatchEvent(new Event('input', { bubbles: true })); })(), true");
        // A staged topic: Publish and Discard are both offered, and nothing is chosen for the owner.
        go(ui, "#/knowledge/notes/t/t1");
        ui.wait("document.querySelector('[data-k=\"kn-staged\"]')");
        assert_eq!(
            count(ui, "[data-k=\"kn-publish\"], [data-k=\"kn-discard\"]"),
            2
        );
        matrix(ui, "knowledge-staged");
        ui.click("kn-publish");
        ui.wait("!document.querySelector('[data-k=\"kn-staged\"]')");
        assert_eq!(sf_calls(ui, "knowledge.publish"), 1);
        go(ui, "#/knowledge/notes/t/t2");
        ui.wait("document.querySelector('[data-k=\"kn-disputed\"]')");
        // Audit: one action per item.
        go(ui, "#/knowledge/notes/audit");
        ui.wait("document.querySelector('[data-audit]')");
        assert_eq!(count(ui, "[data-audit]"), 3);
        matrix(ui, "knowledge-audit");
        ui.click("kn-audit-a1");
        ui.wait("document.querySelectorAll('[data-audit]').length === 2");
        // An unknown project or topic is not found.
        go(ui, "#/knowledge/nope");
        ui.wait("document.querySelector('[data-state=\"not_found\"]')");
        go(ui, "#/knowledge/notes/t/nope");
        ui.wait("document.querySelector('[data-state=\"not_found\"]')");
        // The palette finds shared topics.
        let rows = palette(ui, "glossary");
        assert!(
            rows.iter()
                .any(|r| r.contains("Glossary") && r.contains("Knowledge")),
            "{rows:?}"
        );
    });
}

/// Both graphs have the list as an equivalent form with the same nodes. The map's nodes are links Tab
/// reaches. Areas, the Evidence lens and focus by hops filter both forms alike.
pub(super) fn graphs(dir: &Path) {
    space_scene(dir, &["knowledge", "filesGraph"], |ui| {
        for (hash, key) in [
            ("#/knowledge/notes/graph", "kg-notes"),
            ("#/files/graph", "fg"),
        ] {
            go(ui, hash);
            ui.wait("document.querySelector('[data-graph=\"list\"]')");
            let nodes = count(ui, "[data-graph=\"list\"] [data-node]");
            assert!(nodes >= 12, "{hash}: {nodes}");
            assert_eq!(
                ui.eval(
                    "document.querySelector('[data-graph=\"list\"]').getAttribute('aria-label')"
                ),
                "Nodes and their links"
            );
            matrix(ui, &format!("graph-list-{key}"));
            // Map: the same nodes, each a link in the tab order.
            ui.click(&format!("{key}-mode-map"));
            ui.wait("document.querySelector('[data-graph=\"map\"]')");
            assert_eq!(count(ui, ".gmap a.gnode"), nodes);
            assert_eq!(ui.eval("[...document.querySelectorAll('.gmap a.gnode')].every((a) => a.getAttribute('href') && a.getAttribute('aria-label'))"), true);
            assert_eq!(ui.eval("(() => { const a = document.querySelector('.gmap a.gnode'); a.focus(); return document.activeElement === a || a.contains(document.activeElement); })()"), true);
            // Every node sits inside the canvas.
            assert_eq!(ui.eval("[...document.querySelectorAll('.gmap circle')].every((c) => { const x = +c.getAttribute('cx'), y = +c.getAttribute('cy'); return x > 10 && x < 550 && y > 10 && y < 550; })"), true);
            matrix(ui, &format!("graph-map-{key}"));
            ui.click(&format!("{key}-mode-list"));
            ui.wait("document.querySelector('[data-graph=\"list\"]')");
            // Evidence lens, area filter and focus change the list and keep a way back.
            ui.click(&format!("{key}-evidence"));
            ui.wait(&format!(
                "document.querySelectorAll('[data-graph=\"list\"] [data-node]').length < {nodes}"
            ));
            ui.click(&format!("{key}-evidence"));
            ui.click(&format!("{key}-area-policy"));
            ui.wait(&format!(
                "document.querySelectorAll('[data-graph=\"list\"] [data-node]').length < {nodes}"
            ));
            ui.click(&format!("{key}-area-policy"));
            let first =
                ui.text("document.querySelector('[data-graph=\"list\"] [data-node]').dataset.node");
            ui.click(&format!("{key}-focus-{first}"));
            ui.wait(&format!(
                "document.querySelector('[data-k=\"{key}-clear\"]')"
            ));
            assert!(count(ui, "[data-graph=\"list\"] [data-node]") < nodes);
            ui.click(&format!("{key}-clear"));
            ui.wait(&format!(
                "document.querySelectorAll('[data-graph=\"list\"] [data-node]').length === {nodes}"
            ));
            // A node opens its document or topic, and Back returns to the same node with focus on it.
            let href = ui.text(&format!(
                "document.querySelector('[data-k=\"{key}-n-{first}\"]').getAttribute('href')"
            ));
            ui.click(&format!("{key}-n-{first}"));
            ui.wait(&format!("location.hash === '{href}'"));
            ui.eval("history.back(), true");
            ui.wait(&format!("location.hash === '{hash}'"));
            ui.wait_focus(&format!("{key}-n-{first}"));
        }
        // An empty graph says why.
        go(ui, "#/knowledge/lame/graph");
        ui.wait("document.querySelector('[data-state=\"empty\"]')");
        matrix(ui, "graph-empty");
    });
}

/// Agents: readiness and tested version, the Overview and the private Memory tab. Memory text is read
/// on its agent's own tab only: not in Knowledge, not in the palette, and a direct link from another
/// scope is denied or not found.
pub(super) fn agents(dir: &Path) {
    space_scene(dir, &["agents", "knowledge"], |ui| {
        go(ui, "#/agents");
        ui.wait("document.querySelector('[data-agent]')");
        assert_eq!(count(ui, "[data-agent]"), 3);
        assert_eq!(
            ui.text("document.querySelector('[data-agent=\"coder\"] [data-ready]').dataset.ready"),
            "signin"
        );
        assert!(ui
            .text("document.querySelector('[data-agent=\"researcher\"]').textContent")
            .contains("Version not observed"));
        matrix(ui, "agents");
        go(ui, "#/agents/manager");
        ui.wait("document.querySelector('[data-agent-page=\"manager\"]')");
        // An unreported figure is Unknown, never zero.
        assert_eq!(
            ui.eval("!!document.querySelector('[data-usage=\"unknown\"]')"),
            true
        );
        go(ui, "#/agents/coder");
        ui.wait("document.querySelector('[data-k=\"ag-signin\"]')");
        matrix(ui, "agent-overview");
        // Memory: private to the agent, with the last load receipt and its own search.
        go(ui, "#/agents/manager/memory");
        ui.wait("document.querySelector('[data-memory=\"manager\"]')");
        assert_eq!(count(ui, "[data-memory-item]"), 3);
        assert!(page_text(ui).contains("Private to this agent"));
        assert!(ui
            .text("document.querySelector('[data-k=\"mem-receipt\"]').textContent")
            .contains("3 items"));
        matrix(ui, "agent-memory");
        ui.eval("(() => { const i = document.querySelector('[data-k=\"mem-search\"]'); i.value = 'retention'; i.dispatchEvent(new Event('input', { bubbles: true })); })(), true");
        ui.wait("document.querySelectorAll('[data-memory-item]').length === 1");
        ui.eval("(() => { const i = document.querySelector('[data-k=\"mem-search\"]'); i.value = ''; i.dispatchEvent(new Event('input', { bubbles: true })); })(), true");
        // Promote needs a topic and a citation: the confirm control stays disabled until both exist.
        ui.click("mem-promote-m3");
        ui.wait("document.querySelector('[data-k=\"mem-form\"]')");
        assert_eq!(
            ui.eval("document.querySelector('[data-k=\"mem-confirm\"]').disabled"),
            true
        );
        ui.eval("(() => { const s = document.querySelector('[data-k=\"mem-topic\"]'); s.value = 't0'; s.dispatchEvent(new Event('change', { bubbles: true })); })(), true");
        ui.wait("document.querySelector('[data-k=\"mem-form\"]')");
        assert_eq!(
            ui.eval("document.querySelector('[data-k=\"mem-confirm\"]').disabled"),
            true,
            "a topic alone is not enough"
        );
        ui.eval("(() => { const i = document.querySelector('[data-k=\"mem-citation\"]'); i.value = 'Retention.md r4'; i.dispatchEvent(new Event('input', { bubbles: true })); })(), true");
        ui.wait("!document.querySelector('[data-k=\"mem-confirm\"]').disabled");
        matrix(ui, "agent-promote");
        ui.click("mem-confirm");
        ui.wait("document.querySelector('[data-k=\"mem-result\"]')");
        assert_eq!(
            ui.eval("window.__sf.calls.filter((c) => c.name === 'agents.promote').at(-1).payload"),
            serde_json::json!({ "agent": "manager", "item": "m3", "topic": "t0", "citation": "Retention.md r4" })
        );
        // Denied memory of another agent.
        go(ui, "#/agents/researcher/memory");
        ui.wait("document.querySelector('[data-state=\"denied\"]')");
        matrix(ui, "agent-memory-denied");
        // Scope: the coder's memory text is nowhere else.
        let phrase = "SECRET-MEMORY-PHRASE";
        for hash in [
            "#/knowledge",
            "#/knowledge/notes/audit",
            "#/agents",
            "#/agents/manager",
            "#/usage",
        ] {
            go(ui, hash);
            std::thread::sleep(std::time::Duration::from_millis(200));
            assert!(
                !page_text(ui).contains(phrase),
                "{hash} shows private memory"
            );
        }
        assert!(
            palette(ui, "SECRET").is_empty()
                || palette(ui, "SECRET").iter().all(|r| !r.contains(phrase))
        );
        assert!(palette(ui, "deploy key")
            .iter()
            .all(|r| !r.contains(phrase)));
        go(ui, "#/knowledge/notes/t/m9");
        ui.wait("document.querySelector('[data-state=\"not_found\"]')");
        // An unknown agent or tab is not found.
        go(ui, "#/agents/nobody");
        ui.wait("document.querySelector('[data-state=\"not_found\"]')");
        go(ui, "#/agents/manager/budget");
        ui.wait("document.querySelector('[data-state=\"not_found\"]')");
        // Searching agents by name works in the palette; searching memory text does not.
        assert!(palette(ui, "manager")
            .iter()
            .any(|r| r.contains("Manager") && r.contains("Agents")));
    });
}

/// Usage separates actual, estimated and unknown. Notifications link to the record, mark it read on
/// open and show the unread count on the bell.
pub(super) fn usage_notifications(dir: &Path) {
    space_scene(dir, &["usage", "notifications"], |ui| {
        go(ui, "#/usage");
        ui.wait("document.querySelector('[data-usage-agent]')");
        assert_eq!(count(ui, "[data-usage=\"actual\"]"), 1);
        assert_eq!(count(ui, "[data-usage=\"estimated\"]"), 1);
        assert_eq!(count(ui, "[data-usage=\"unknown\"]"), 2);
        // Unknown has no bar: it never reads as zero.
        assert_eq!(count(ui, "[data-usage=\"unknown\"] .bar"), 0);
        assert_eq!(ui.eval("[...document.querySelectorAll('.bar')].every((b) => { const w = b.firstElementChild.style.width; return w !== '' && parseFloat(w) >= 0 && parseFloat(w) <= 100; })"), true);
        matrix(ui, "usage");
        assert_eq!(
            ui.text("document.querySelector('[data-k=\"bell-count\"]').textContent"),
            "2"
        );
        assert!(ui
            .text("document.querySelector('[data-k=\"bell\"]').getAttribute('aria-label')")
            .contains("2 unread"));
        ui.click("bell");
        ui.wait("location.hash === '#/notifications'");
        ui.wait("document.querySelector('[data-note]')");
        assert_eq!(count(ui, "[data-note]"), 3);
        matrix(ui, "notifications");
        ui.eval("document.querySelector('[data-k=\"nt-n1\"]').addEventListener('click', (e) => e.preventDefault(), { once: true }), true");
        ui.click("nt-n1");
        ui.wait("window.__sf.calls.some((c) => c.name === 'notifications.read')");
        ui.wait("document.querySelector('[data-k=\"bell-count\"]').textContent === '1'");
    });
}

/// Every screen shows its loading, denied, error, offline and empty states with a distinct state frame.
pub(super) fn states(dir: &Path) {
    space_scene(
        dir,
        &[
            "knowledge",
            "agents",
            "usage",
            "notifications",
            "filesGraph",
        ],
        |ui| {
            let screens = [
                ("knowledge", "#/knowledge", "knowledge-audit-x"),
                ("agents", "#/agents", ""),
                ("usage", "#/usage", ""),
                ("notifications", "#/notifications", ""),
                ("filesGraph", "#/files/graph", ""),
            ];
            for (model, hash, _) in screens {
                go(ui, hash);
                ui.wait("document.querySelector('[data-state=\"ready\"]')");
                for (state, selector) in [
                    ("loading", "[data-state=\"loading\"]"),
                    ("denied", "[data-state=\"denied\"]"),
                    ("error", "[data-error]"),
                    ("offline", "[data-state=\"offline\"]"),
                ] {
                    let extra = if state == "error" {
                        "m.error = { code: 'unavailable' };"
                    } else {
                        ""
                    };
                    sf(ui, &format!("const m = window.__sf.models.{model}; m.__keep ??= m.state; m.state = '{state}'; {extra}"));
                    ui.wait(&format!(
                        "document.querySelector('{}')",
                        selector.replace('\'', "\\'")
                    ));
                    if model == "knowledge" || model == "usage" {
                        matrix(ui, &format!("state-{model}-{state}"));
                    }
                    sf(
                        ui,
                        &format!("const m = window.__sf.models.{model}; m.state = 'ready'; delete m.error;"),
                    );
                    // The screen recovers on its own when the source does.
                    ui.wait(&format!(
                        "document.querySelector('[data-state=\"ready\"]') && !document.querySelector('{}')",
                        selector.replace('\'', "\\'")
                    ));
                }
                // Empty.
                let clear = match model {
                    "knowledge" => "m.projects = [];",
                    "agents" => "m.agents = [];",
                    "usage" => "m.agents = [];",
                    "notifications" => "m.items = [];",
                    _ => "m.nodes = [];",
                };
                sf(ui, &format!("const m = window.__sf.models.{model}; m.__save = JSON.stringify(m); {clear}"));
                ui.wait("document.querySelector('[data-state=\"empty\"]')");
                if model == "knowledge" || model == "notifications" {
                    matrix(ui, &format!("state-{model}-empty"));
                }
                let _ = Value::Null;
            }
        },
    );
}

fn type_into(ui: &Ui, key: &str, value: &str) {
    ui.eval(&format!("(() => {{ const i = document.querySelector('[data-k=\"{key}\"]'); i.value = '{value}'; i.dispatchEvent(new Event('input', {{ bubbles: true }})); }})(), true"));
}

/// Schedules: Agenda and Week, one schedule with its catch-up policy, Pause and Resume, Run now and a
/// per-occurrence Stop that is distinct from Pause. An expired grant blocks every control and says why.
pub(super) fn schedules(dir: &Path) {
    space_scene(dir, &["schedules"], |ui| {
        go(ui, "#/schedules");
        ui.wait("document.querySelector('[data-form=\"agenda\"]')");
        assert_eq!(count(ui, "[data-form=\"agenda\"] [data-occurrence]"), 4);
        matrix(ui, "schedules-agenda");
        ui.click("sch-form-week");
        ui.wait("document.querySelector('[data-form=\"week\"]')");
        matrix(ui, "schedules-week");
        go(ui, "#/schedules/s1");
        ui.wait("document.querySelector('[data-schedule-page=\"s1\"] [data-k=\"sch-pause\"]')");
        assert_eq!(
            ui.eval("document.querySelector('[data-k=\"sch-catchup-run_once\"]').checked"),
            true
        );
        matrix(ui, "schedule-detail");
        // The catch-up policy is the owner's choice, written through the action.
        ui.click("sch-catchup-skip");
        ui.wait("window.__sf.calls.some((c) => c.name === 'schedules.catchup' && c.payload.value === 'skip')");
        // Stop on a running occurrence stops that run only; the schedule stays active.
        ui.click("sch-stop-o3");
        ui.wait("window.__sf.calls.some((c) => c.name === 'schedules.stop')");
        assert_eq!(
            ui.text("document.querySelector('[data-schedule-page] [data-status]').dataset.status"),
            "active"
        );
        assert!(page_text(ui).contains(
            "Pause stops future runs. Stop on a running occurrence stops only that run."
        ));
        ui.click("sch-pause");
        ui.wait("document.querySelector('[data-k=\"sch-resume\"]')");
        assert_eq!(
            ui.text("document.querySelector('[data-status]').dataset.status"),
            "paused"
        );
        ui.click("sch-resume");
        ui.wait("document.querySelector('[data-k=\"sch-pause\"]')");
        ui.click("sch-run");
        ui.wait("window.__sf.calls.some((c) => c.name === 'schedules.run')");
        // Expired grant: nothing can start, and the page says so.
        go(ui, "#/schedules/s3");
        ui.wait("document.querySelector('[data-k=\"sch-expired\"]')");
        assert_eq!(ui.eval("document.querySelector('[data-k=\"sch-run\"]').disabled && document.querySelector('[data-k=\"sch-pause\"]').disabled"), true);
        matrix(ui, "schedule-expired");
        // Read-only without the action.
        sf(ui, "delete window.__sf.models.schedules.act;");
        go(ui, "#/schedules/s1");
        ui.wait("document.querySelector('[data-k=\"sch-pause\"]')");
        assert_eq!(ui.eval("[...document.querySelectorAll('[data-schedule-page] button.btn, [data-schedule-page] input')].every((e) => e.disabled)"), true);
        go(ui, "#/schedules/nope");
        ui.wait("document.querySelector('[data-state=\"not_found\"]')");
    });
}

/// Skills: the mode of each agent is one of four radio buttons and nothing is preselected for a new
/// agent. MCP: health, destination, data policy, and the reason each denied tool is denied.
pub(super) fn skills_mcp(dir: &Path) {
    space_scene(dir, &["skills", "mcp"], |ui| {
        go(ui, "#/skills");
        ui.wait("document.querySelector('[data-skill]')");
        assert_eq!(count(ui, "[data-skill]"), 2);
        matrix(ui, "skills");
        go(ui, "#/skills/review");
        ui.wait("document.querySelector('[data-skill-page=\"review\"]')");
        assert_eq!(count(ui, "[role=\"radiogroup\"]"), 3);
        assert_eq!(ui.eval("document.querySelector('[data-k=\"sk-coder-always\"]').getAttribute('aria-checked')"), "true");
        assert!(ui.eval("!!document.querySelector('[data-k=\"sk-block-note\"]')") == true);
        matrix(ui, "skill-detail");
        ui.click("sk-manager-block");
        ui.wait("window.__sf.calls.some((c) => c.name === 'skills.mode' && c.payload.mode === 'block' && c.payload.agent === 'manager')");
        ui.wait("document.querySelector('[data-k=\"sk-manager-block\"]').getAttribute('aria-checked') === 'true'");
        sf(ui, "delete window.__sf.models.skills.act;");
        ui.wait("document.querySelector('[data-k=\"sk-readonly\"]')");
        assert_eq!(
            ui.eval("[...document.querySelectorAll('[role=\"radio\"]')].every((b) => b.disabled)"),
            true
        );
        go(ui, "#/skills/none");
        ui.wait("document.querySelector('[data-state=\"not_found\"]')");

        go(ui, "#/mcp");
        ui.wait("document.querySelector('[data-server]')");
        assert_eq!(
            ui.text("document.querySelector('[data-server=\"web\"] [data-health]').dataset.health"),
            "unreachable"
        );
        matrix(ui, "mcp");
        go(ui, "#/mcp/web");
        ui.wait("document.querySelector('[data-server-page=\"web\"]')");
        assert!(ui
            .text("document.querySelector('[data-k=\"mcp-why-fetch\"]').textContent")
            .contains("outside the approved list"));
        assert!(ui
            .text("document.querySelector('[data-k=\"mcp-why-post\"]').textContent")
            .contains("project data off this computer"));
        assert!(page_text(ui).contains("Leaves this computer"));
        matrix(ui, "mcp-detail");
        ui.eval("(() => { const s = document.querySelector('[data-k=\"mcp-policy-fetch\"]'); s.value = 'ask'; s.dispatchEvent(new Event('change', { bubbles: true })); })(), true");
        ui.wait(
            "window.__sf.calls.some((c) => c.name === 'mcp.policy' && c.payload.policy === 'ask')",
        );
        sf(ui, "delete window.__sf.models.mcp.act;");
        ui.wait("document.querySelector('[data-k=\"mcp-readonly\"]')");
        assert_eq!(
            ui.eval(
                "[...document.querySelectorAll('[data-tool] select')].every((s) => s.disabled)"
            ),
            true
        );
        go(ui, "#/mcp/wiki");
        ui.wait("document.querySelector('[data-server-page=\"wiki\"]')");
    });
}

/// Labs: prerequisites explained, Terminal, Tests, Changes with a per-file promotion conflict, Preview
/// ready or failed, and Start blocked while Docker is missing.
pub(super) fn labs(dir: &Path) {
    space_scene(dir, &["labs"], |ui| {
        go(ui, "#/labs");
        ui.wait("document.querySelector('[data-lab]')");
        assert_eq!(
            ui.text("document.querySelector('[data-k=\"lab-prereq\"]').dataset.prereq"),
            "ok"
        );
        matrix(ui, "labs");
        go(ui, "#/labs/site");
        ui.wait("document.querySelector('[data-lab-page=\"site\"] pre')");
        assert!(page_text(ui).contains("PASS price.test.ts"));
        matrix(ui, "lab-terminal");
        go(ui, "#/labs/site/changes");
        ui.wait("document.querySelector('[data-change]')");
        assert_eq!(count(ui, "[data-change][data-conflict=\"true\"]"), 1);
        assert!(page_text(ui)
            .contains("Promotion copies each file as a new revision and keeps the original"));
        matrix(ui, "lab-changes");
        ui.click("lab-promote");
        ui.wait("window.__sf.calls.some((c) => c.name === 'labs.promote')");
        go(ui, "#/labs/site/preview");
        ui.wait("document.querySelector('[data-preview=\"ready\"]')");
        go(ui, "#/labs/site/config");
        ui.wait("document.querySelector('[data-tab=\"config\"] dl')");
        go(ui, "#/labs/api");
        ui.wait("document.querySelector('[data-lab-page=\"api\"]')");
        assert_eq!(
            ui.eval("document.querySelector('[data-k=\"lab-start\"]').disabled"),
            false
        );
        assert_eq!(
            ui.eval("document.querySelector('[data-k=\"lab-stop\"]').disabled"),
            true
        );
        assert!(ui.eval("!!document.querySelector('[data-state=\"empty\"]')") == true);
        go(ui, "#/labs/api/preview");
        ui.wait("document.querySelector('[data-k=\"lab-preview-fail\"]')");
        matrix(ui, "lab-preview-failed");
        // Docker missing: the reason is named and Start is blocked. Nothing was started.
        sf(
            ui,
            "window.__sf.models.labs.prerequisites = { docker: 'missing', isolation: 'unknown' };",
        );
        go(ui, "#/labs/api");
        ui.wait("document.querySelector('[data-prereq=\"missing\"]')");
        assert_eq!(
            ui.eval("document.querySelector('[data-k=\"lab-start\"]').disabled"),
            true
        );
        assert!(page_text(ui).contains("Docker Desktop is not installed"));
        matrix(ui, "lab-docker-missing");
        sf(
            ui,
            "window.__sf.models.labs.prerequisites = { docker: 'ok', isolation: 'failed' };",
        );
        go(ui, "#/labs");
        ui.wait("document.querySelector('[data-prereq=\"isolation\"]')");
        go(ui, "#/labs/none");
        ui.wait("document.querySelector('[data-state=\"not_found\"]')");
        go(ui, "#/labs/site/nope");
        ui.wait("document.querySelector('[data-state=\"not_found\"]')");
    });
}

/// Settings › Documents: each format's state with its reason, and the Office add-on, off by default and
/// changed only through the action.
pub(super) fn documents_settings(dir: &Path) {
    space_scene(dir, &["documentFormats"], |ui| {
        ui.wait("document.querySelector('[data-k=\"nav-activity\"]')");
        go(ui, "#/settings/documents");
        ui.wait("document.querySelector('[data-section=\"documents\"]')");
        assert_eq!(count(ui, "[data-format]"), 4);
        assert!(ui
            .text("document.querySelector('[data-k=\"fmt-why-office\"]').textContent")
            .contains("Editing needs the Office add-on"));
        assert_eq!(
            ui.text("document.querySelector('[data-addon]').dataset.addon"),
            "off"
        );
        matrix(ui, "settings-documents");
        ui.click("fmt-toggle");
        ui.wait("document.querySelector('[data-addon=\"on\"]')");
        sf(ui, "delete window.__sf.models.documentFormats.act;");
        ui.wait("document.querySelector('[data-k=\"fmt-readonly\"]')");
        assert_eq!(
            ui.eval("document.querySelector('[data-k=\"fmt-toggle\"]').disabled"),
            true
        );
        let _ = type_into;
    });
}

/// Alt+1...9 reach the visible sidebar destinations in the order the sidebar lists them. The keys do
/// not reach a ninth-plus entry or Settings, and Alt+0 does nothing. Synthetic key events drive the
/// shipping handler here; the real-key delivery is checked in `native_a11y`.
pub(super) fn alt_digits(dir: &Path) {
    full_scene(
        dir,
        &[
            "knowledge",
            "agents",
            "usage",
            "notifications",
            "schedules",
            "skills",
            "mcp",
            "labs",
            "documentFormats",
        ],
        |ui| {
            go(ui, "#/home");
            ui.wait(
                "document.querySelectorAll('.side-scroll nav.nav:not(.recent) > a').length >= 11",
            );
            let order = ui.eval(
                "[...document.querySelectorAll('.side-scroll nav.nav:not(.recent) > a')].map(a => [a.dataset.k, a.getAttribute('href')])",
            );
            let order = order.as_array().expect("sidebar order").clone();
            assert!(
                order.len() >= 8,
                "sidebar lists the registered screens: {order:?}"
            );
            let key = |n: u32| {
                format!(
                    "document.dispatchEvent(new KeyboardEvent('keydown', {{ key: '{n}', altKey: true, bubbles: true, cancelable: true }})), true"
                )
            };
            for (i, entry) in order.iter().enumerate().take(9) {
                let k = entry[0].as_str().unwrap().to_string();
                let href = entry[1].as_str().unwrap().to_string();
                go(ui, "#/settings");
                ui.wait("location.hash === '#/settings'");
                ui.eval(&key(i as u32 + 1));
                if k == "nav-chat" {
                    ui.wait("location.hash.startsWith('#/chat')");
                } else {
                    ui.wait(&format!("location.hash === '{href}'"));
                }
            }
            go(ui, "#/settings");
            ui.eval(&key(0));
            std::thread::sleep(std::time::Duration::from_millis(150));
            assert_eq!(
                ui.eval("location.hash"),
                "#/settings",
                "Alt+0 reaches nothing"
            );
        },
    );
}

/// The surfaces that put every main route in the sidebar.
const ROUTE_SOURCES: &[&str] = &[
    "knowledge",
    "agents",
    "usage",
    "notifications",
    "schedules",
    "skills",
    "mcp",
    "labs",
    "documentFormats",
];

/// Every main route draws without overflow at the current size in both languages and themes. The
/// page ends in English with the theme it had.
fn routes_fit(ui: &Ui, name: &str) {
    let folder = std::env::var_os("APOLLO_FRONTEND_CAPTURES").map(std::path::PathBuf::from);
    if let Some(folder) = &folder {
        std::fs::create_dir_all(folder).unwrap();
    }
    let width = ui.eval("window.innerWidth").as_f64().unwrap();
    let was = ui.text("document.documentElement.dataset.theme");
    for lang in ["en", "vi"] {
        for theme in ["light", "dark"] {
            show(ui, lang, theme);
            for route in [
                "home",
                "chat",
                "inbox",
                "activity",
                "files",
                "knowledge",
                "agents",
                "usage",
                "schedules",
                "notifications",
                "skills",
                "mcp",
                "labs",
                "settings/general",
            ] {
                go(ui, &format!("#/{route}"));
                std::thread::sleep(std::time::Duration::from_millis(200));
                let overflow = ui.eval(
                    "[document.documentElement, ...document.querySelectorAll('.view, .topbar, .chat-main, .wpanel, .panel-body')]
                       .filter((e) => e.scrollWidth > e.clientWidth + 1).map((e) => e.className || e.tagName)",
                );
                assert_eq!(
                    overflow,
                    serde_json::json!([]),
                    "{route} overflows when {name} ({lang}, {theme}, {width} px)"
                );
                if let Some(folder) = &folder {
                    let cell = format!("{name}-{}", route.replace('/', "-"));
                    write_cell(ui, folder, &cell, width, theme, lang);
                }
            }
        }
    }
    show(ui, "en", &was);
}

/// Wait until the native window has the wanted maximized state and the page has laid out at the
/// client width Windows gave it. Returns that width in physical px.
fn window_settles(ui: &Ui, maximized: bool) -> f64 {
    let window = &ui.0.window;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let state = window.is_maximized().unwrap();
        let client = f64::from(window.inner_size().unwrap().width);
        let scale = window.scale_factor().unwrap();
        let page = ui.eval("window.innerWidth").as_f64().unwrap();
        if state == maximized && (page - client / scale).abs() <= 1.0 {
            println!("maximized={state} client={client} px scale={scale} page={page} CSS px");
            return client;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "wanted maximized={maximized}: state={state} client={client} px scale={scale} page={page} CSS px"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// A maximized window fills the width of its monitor's work area, whatever that is on this host, and
/// every main route fits it. `wide` covers the layout above 1280 CSS px on its own.
pub(super) fn maximized(dir: &Path) {
    full_scene(dir, ROUTE_SOURCES, |ui| {
        window_settles(ui, false);
        ui.0.window.maximize().unwrap();
        let client = window_settles(ui, true);
        let monitor = ui.0.window.current_monitor().unwrap().expect("a monitor");
        let work = f64::from(monitor.work_area().size.width);
        assert!(
            (client - work).abs() <= 2.0,
            "the maximized client is {client} px in a work area of {work} px"
        );
        ui.wait(
            "document.getElementById('app').classList.contains('mini') === (window.innerWidth < 1180)",
        );
        routes_fit(ui, "maximized");
        ui.0.window.unmaximize().unwrap();
        window_settles(ui, false);
        ui.fits(1024.0);
    });
}

/// The layout above the 1280 CSS px of the matrix, at a set width that does not depend on the host's
/// screen.
pub(super) fn wide(dir: &Path) {
    full_scene(dir, ROUTE_SOURCES, |ui| {
        ui.fits(1440.0);
        routes_fit(ui, "wide");
        ui.fits(1024.0);
    });
}

/// Each screen of the second group opens from the sidebar and Back returns to where it was left with
/// focus on the entry that opened it. Settings lists its sections, each opens on its own page, and the
/// back link returns to the list with focus on the section.
pub(super) fn entry_exit(dir: &Path) {
    space_scene(
        dir,
        &[
            "agents",
            "usage",
            "notifications",
            "schedules",
            "skills",
            "mcp",
            "labs",
            "documentFormats",
        ],
        |ui| {
            for id in ["agents", "usage", "schedules", "skills", "mcp", "labs"] {
                go(ui, "#/home");
                ui.click(&format!("nav-{id}"));
                ui.wait(&format!("location.hash === '#/{id}'"));
                ui.wait("document.querySelector('main h1, main .page-head h1, .page h1, h1')");
                assert_eq!(
                    ui.eval(&format!("document.querySelector('[data-k=\"nav-{id}\"]').getAttribute('aria-current')")),
                    "page",
                    "{id}: the sidebar marks the open screen"
                );
                ui.eval("history.back(), true");
                ui.wait("location.hash === '#/home'");
                ui.wait_focus(&format!("nav-{id}"));
            }
            // The bell opens Notifications and Back returns focus to it.
            go(ui, "#/home");
            ui.click("bell");
            ui.wait("location.hash === '#/notifications'");
            ui.eval("history.back(), true");
            ui.wait("location.hash === '#/home'");
            ui.wait_focus("bell");
            // With the sidebar collapsed the unread count still sits on the bell, clear of the theme button.
            ui.fits(1024.0);
            let clear = ui.eval(
                "(() => { const r = (k) => document.querySelector(`[data-k=\"${k}\"]`)?.getBoundingClientRect();
                   const b = r('bell-count'), bell = r('bell'), theme = r('pref-theme');
                   if (!b || !bell || !theme) return 'missing';
                   const inside = b.left >= bell.left - 1 && b.right <= bell.right + 1 && b.top >= bell.top - 1 && b.bottom <= bell.bottom + 1;
                   const apart = b.right <= theme.left || b.left >= theme.right || b.bottom <= theme.top || b.top >= theme.bottom;
                   return inside && apart ? 'ok' : JSON.stringify([b, bell, theme]); })()",
            );
            assert_eq!(
                clear, "ok",
                "the bell count leaves its button when collapsed"
            );
            ui.fits(1280.0);
            // Settings: the list, then each section on its own page.
            go(ui, "#/home");
            ui.click("nav-settings");
            ui.wait("document.querySelector('[data-section=\"general\"]')");
            for id in ["general", "runner", "projects", "about", "documents"] {
                go(ui, "#/settings");
                ui.wait("document.querySelector('[data-detail=\"false\"]')");
                ui.click(&format!("set-{id}"));
                ui.wait(&format!(
                    "document.querySelector('[data-section=\"{id}\"]') && location.hash === '#/settings/{id}'"
                ));
                assert_eq!(
                    ui.eval(&format!("document.querySelector('[data-k=\"set-{id}\"]').getAttribute('aria-current')")),
                    "page"
                );
                assert!(
                    ui.eval(&format!(
                        "document.querySelector('[data-section=\"{id}\"]').innerText.trim().length"
                    ))
                    .as_u64()
                    .unwrap()
                        > 20,
                    "{id} is empty"
                );
                match id {
                    "general" => matrix(ui, "settings-general"),
                    "runner" => matrix(ui, "settings-runner"),
                    "projects" => matrix(ui, "settings-projects"),
                    "about" => matrix(ui, "settings-about"),
                    _ => matrix(ui, "settings-documents"),
                }
                ui.click("set-back");
                ui.wait("document.querySelector('[data-detail=\"false\"]')");
            }
            // A section that does not exist is not found, and the list stays reachable.
            go(ui, "#/settings/nope");
            ui.wait("document.querySelector('[data-state=\"not_found\"]')");
        },
    );
}

/// The states of the second group: loading, denied, error, offline and empty.
pub(super) fn states_later(dir: &Path) {
    space_scene(
        dir,
        &["schedules", "skills", "mcp", "labs", "documentFormats"],
        |ui| {
            let screens = [
                ("schedules", "#/schedules", "m.items = [];"),
                ("skills", "#/skills", "m.skills = [];"),
                ("mcp", "#/mcp", "m.servers = [];"),
                ("labs", "#/labs", "m.labs = [];"),
                ("documentFormats", "#/settings/documents", "m.formats = [];"),
            ];
            for (model, hash, clear) in screens {
                go(ui, hash);
                ui.wait("document.querySelector('[data-state=\"ready\"]')");
                for (state, selector) in [
                    ("loading", "[data-state=\"loading\"]"),
                    ("denied", "[data-state=\"denied\"]"),
                    ("error", "[data-error]"),
                    ("offline", "[data-state=\"offline\"]"),
                ] {
                    let extra = if state == "error" {
                        "m.error = { code: 'unavailable' };"
                    } else {
                        ""
                    };
                    sf(
                        ui,
                        &format!(
                            "const m = window.__sf.models.{model}; m.state = '{state}'; {extra}"
                        ),
                    );
                    ui.wait(&format!(
                        "document.querySelector('{}')",
                        selector.replace('\'', "\\'")
                    ));
                    if model == "schedules" {
                        matrix(ui, &format!("state-{model}-{state}"));
                    }
                    sf(
                        ui,
                        &format!("const m = window.__sf.models.{model}; m.state = 'ready'; delete m.error;"),
                    );
                    // The screen recovers on its own when the source does.
                    ui.wait(&format!(
                        "document.querySelector('[data-state=\"ready\"]') && !document.querySelector('{}')",
                        selector.replace('\'', "\\'")
                    ));
                }
                sf(
                    ui,
                    &format!("const m = window.__sf.models.{model}; {clear}"),
                );
                ui.wait("document.querySelector('[data-state=\"empty\"]')");
                if model == "labs" {
                    matrix(ui, "state-labs-empty");
                }
            }
        },
    );
}
