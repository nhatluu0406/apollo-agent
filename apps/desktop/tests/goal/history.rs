//! Activity (`#/activity`) and the command palette (J4, J6): paged rows with the identity, checks and report digest
//! that `apollo run list` reads, state filters, accent-insensitive search over the loaded pages,
//! keyboard links, revocation with reads in flight, profile replacement and a runner restart.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use apollo_client::connect::ApiClient;
use apollo_core::wire::Submit;
use apollo_desktop::{shell, Bridge};
use apollo_service::bootstrap::start_service_with_metrics;
use serde_json::{json, Value};
use tauri::Emitter;
use uuid::Uuid;

use crate::decisions::{go, wait_state};
use crate::page::{attach, with_bridge, Page, Scenario};
use crate::scenarios::{on_home, ready, stage, wrap_bridge, Sent, Stage};
use crate::ui::{english, Ui};

pub const ALL: &[Scenario] = &[
    ("history_settled_attempt_replays_its_events", settled_events),
    (
        "history_pages_filters_search_and_links_match_the_cli",
        pages,
    ),
    (
        "history_revocation_evicts_labels_and_reads_in_flight",
        revoked,
    ),
    (
        "history_revocation_reaches_the_open_attempt_and_decision",
        open_attempt,
    ),
    (
        "history_revocation_outlives_a_page_read_before_it",
        stale_push,
    ),
    ("history_refresh_keeps_every_attempt_after_reorder", reorder),
    ("history_profile_replacement_drops_rows_and_reads", profile),
    ("history_reopens_after_runner_restart", restart),
    ("palette_offers_only_what_can_run", palette),
    ("palette_omits_stop_while_one_is_in_flight", stop_in_flight),
];

const QUIET: Duration = Duration::from_millis(1200);
const PAGE: usize = 20;
const VIETNAMESE: &str = "So s\u{e1}nh th\u{1edd}i h\u{1ea1}n l\u{1b0}u tr\u{1eef}";
const ROWS: &str = "[data-activity-row]";

pub(crate) fn submit(sent: &Sent, client: &ApiClient, goal: &str, sources: &[&str]) -> String {
    let body = Submit {
        project_id: "policies".into(),
        goal: goal.into(),
        source_ids: sources.iter().map(|id| id.to_string()).collect(),
    };
    let key = format!("test:{}", Uuid::new_v4());
    let admitted = sent.handle.block_on(client.submit_task(&key, &body));
    admitted.unwrap().data.run_id.to_string()
}

/// One page of `apollo run list` with these arguments.
fn listed(sent: &Sent, client: &ApiClient, query: &str) -> Value {
    let page = sent.handle.block_on(client.list_run_summaries(query));
    serde_json::to_value(page.unwrap().data).unwrap()
}

fn ids(page: &Value) -> Vec<String> {
    let items = page["items"].as_array().unwrap();
    items
        .iter()
        .map(|run| run["run_id"].as_str().unwrap().to_string())
        .collect()
}

/// The runner orders attempts by the second they last changed: what follows is strictly newer.
fn next_second() {
    std::thread::sleep(Duration::from_millis(1100));
}

/// Wait until no attempt is queued, running or verifying.
pub(crate) fn settle(sent: &Sent, client: &ApiClient) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !ids(&listed(sent, client, "state=queued,running,verifying")).is_empty() {
        assert!(Instant::now() < deadline, "attempts did not settle");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn rows(ui: &Ui) -> Vec<String> {
    ui.values(ROWS, "activityRow")
}

fn wait_rows(ui: &Ui, count: usize) {
    ui.wait(&format!(
        "document.querySelectorAll('{ROWS}').length === {count}"
    ));
}

/// Open Activity from the sidebar and wait for the first page.
fn open_history(ui: &Ui, count: usize) {
    ui.click("nav-activity");
    wait_rows(ui, count);
}

/// Type into a field, as the owner does.
fn type_into(ui: &Ui, key: &str, text: &str) {
    ui.eval(&format!(
        "(() => {{ const f = document.querySelector('[data-k=\"{key}\"]'); f.focus();
           f.value = {}; f.dispatchEvent(new Event('input')); }})()",
        json!(text)
    ));
}

fn press(ui: &Ui, key: &str, ctrl: bool) {
    ui.eval(&format!(
        "void document.activeElement.dispatchEvent(new KeyboardEvent('keydown',
           {{ key: {}, ctrlKey: {ctrl}, bubbles: true, cancelable: true }}))",
        json!(key)
    ));
}

fn body_text(ui: &Ui) -> String {
    ui.text("document.body.textContent")
}

fn row_text(ui: &Ui, run: &str) -> String {
    ui.text(&format!(
        "document.querySelector('[data-activity-row=\"{run}\"]').textContent"
    ))
}

fn commands(ui: &Ui) -> Vec<String> {
    ui.values("[data-command]", "command")
}

fn open_palette(ui: &Ui) {
    press(ui, "k", true);
    ui.wait_focus("palette-field");
}

fn pages(dir: &Path) {
    on_home(stage(dir), |page, client, sent, _| {
        let ui = Ui(page);
        // The oldest attempt, which only the second page holds.
        let old = submit(sent, client, VIETNAMESE, &["new", "old"]);
        settle(sent, client);
        next_second();
        for n in 1..=22 {
            submit(sent, client, &format!("Goal {n}"), &["new", "old"]);
        }
        let waiting = submit(sent, client, "Waits for a note", &["old"]);
        let stopped = submit(sent, client, "Stopped by the owner", &["new"]);
        sent.handle
            .block_on(client.stop_run(Uuid::parse_str(&stopped).unwrap()))
            .unwrap();
        settle(sent, client);

        let first = listed(sent, client, "limit=20");
        let second = listed(
            sent,
            client,
            &format!("limit=20&cursor={}", first["next_cursor"].as_str().unwrap()),
        );
        open_history(&ui, PAGE);
        ui.wait_focus("page-title");
        assert_eq!(rows(&ui), ids(&first));
        assert_eq!(
            ui.text(
                "document.querySelector('[data-k=\"nav-activity\"]').getAttribute('aria-current')"
            ),
            "page"
        );

        // The scope is named while older attempts are not loaded, and the search stays within it.
        ui.wait("document.querySelector('[data-search-scope]')");
        type_into(&ui, "activity-search", "luu tru");
        ui.wait("document.querySelector('[data-empty=\"search\"]')");
        assert_eq!(ui.text("location.hash"), "#/activity?q=luu+tru");
        ui.wait_focus("activity-search");
        type_into(&ui, "activity-search", "");
        wait_rows(&ui, PAGE);

        ui.click("activity-more");
        wait_rows(&ui, 25);
        let all = [ids(&first), ids(&second)].concat();
        assert_eq!(rows(&ui), all);
        ui.wait("!document.querySelector('[data-search-scope], [data-k=\"activity-more\"]')");
        // The button left with the last page: focus is on the first row that it added.
        ui.wait_focus(&format!("activity-{}", ids(&second)[0]));
        for query in ["luu tru", "L\u{1af}U TR\u{1eee}", "thoi han"] {
            type_into(&ui, "activity-search", query);
            wait_rows(&ui, 1);
            assert_eq!(rows(&ui), std::slice::from_ref(&old));
        }
        type_into(&ui, "activity-search", "tai lieu");
        wait_rows(&ui, 25);
        type_into(&ui, "activity-search", "");

        // Checks, reasons and report digests are those of the CLI.
        for item in [&first, &second]
            .iter()
            .flat_map(|page| page["items"].as_array().unwrap())
        {
            let run = item["run_id"].as_str().unwrap();
            let shown = ui.eval(&format!(
                "(() => {{ const r = document.querySelector('[data-activity-row=\"{run}\"]');
                   return [r.querySelector('[data-run-state]').dataset.runState,
                     r.querySelector('[data-checks]')?.dataset.checks ?? null,
                     r.querySelector('[data-reason]')?.dataset.reason ?? null,
                     r.querySelector('[data-report-sha256]')?.dataset.reportSha256 ?? null,
                     r.querySelector('[data-goal]').textContent]; }})()"
            ));
            let checks = item["checks"].as_array().unwrap();
            let passed = checks.iter().filter(|c| c["status"] == "passed").count();
            let checks = (!checks.is_empty()).then(|| format!("{passed}/{}", checks.len()));
            assert_eq!(
                shown,
                json!([
                    item["state"],
                    checks,
                    item["outcome_reason"],
                    item["report"]["sha256"],
                    item["goal"]
                ]),
                "{run}"
            );
        }

        // Each filter shows what the CLI lists for those states.
        for (group, states, count) in [
            ("active", "queued,running,verifying", 0),
            ("needs_you", "waiting_for_input", 1),
            ("not_completed", "failed,cancelled,interrupted", 1),
            ("succeeded", "succeeded", PAGE),
        ] {
            ui.click(&format!("activity-filter-{group}"));
            ui.wait(&format!("location.hash === '#/activity?state={group}'"));
            if count == 0 {
                ui.wait("document.querySelector('[data-empty=\"filter\"]')");
            }
            wait_rows(&ui, count);
            ui.wait_focus(&format!("activity-filter-{group}"));
            let query = format!("state={states}&limit=20");
            assert_eq!(rows(&ui), ids(&listed(sent, client, &query)), "{group}");
        }
        // By state, not by position: attempts that changed in the same second have no fixed order,
        // and the waiting or the stopped one has no row under this filter.
        let done = first["items"].as_array().unwrap();
        let done = done.iter().find(|run| run["state"] == "succeeded").unwrap();
        let done = done["run_id"].as_str().unwrap();
        assert!(row_text(&ui, done).contains("5 of 5 checks passed"));
        ui.click("activity-filter-needs_you");
        wait_rows(&ui, 1);
        assert_eq!(rows(&ui), std::slice::from_ref(&waiting));
        ui.click("activity-filter-all");
        wait_rows(&ui, PAGE);
        ui.click("activity-more");
        wait_rows(&ui, 25);

        // Keyboard: the row is a link to the exact attempt, and Back returns focus to it.
        for key in [format!("activity-{old}"), format!("activity-report-{old}")] {
            ui.click(&key);
            ui.wait("location.hash.startsWith('#/runs/') && document.querySelector('[data-run-id], [data-content-state=\"ready\"]')");
            assert!(ui.text("location.hash").contains(&old));
            ui.eval("history.back()");
            ui.wait("location.hash === '#/activity'");
            ui.wait_focus(&key);
            // The focused row is scrolled into view, and every loaded page is still there.
            assert_eq!(
                ui.eval(
                    "(() => { const r = document.activeElement.getBoundingClientRect();
                   return r.top >= 0 && r.bottom <= window.innerHeight; })()"
                ),
                true
            );
            wait_rows(&ui, 25);
        }
        // A reload reads the filter and the search from the address.
        go(&ui, "#/activity?state=needs_you&q=note");
        wait_rows(&ui, 1);
        page.reload();
        wait_rows(&ui, 1);
        assert_eq!(
            ui.text("document.querySelector('[data-k=\"activity-search\"]').value"),
            "note"
        );

        go(&ui, "#/activity");
        for theme in ["dark", "light"] {
            while ui.text("document.documentElement.dataset.theme") != theme {
                ui.click("pref-theme");
            }
            for width in [720.0, 1024.0, 1180.0, 1280.0] {
                ui.fits(width);
            }
        }
        ui.click("pref-lang");
        ui.wait("document.documentElement.lang === 'vi'");
        ui.wait("document.querySelector('[data-search-scope]')");
        let text = body_text(&ui);
        assert!(text.contains("Ho\u{1ea1}t \u{111}\u{1ed9}ng"), "{text}");
        assert!(
            text.contains("\u{110}\u{1ea1}t 5/5 ki\u{1ec3}m tra"),
            "{text}"
        );
        assert!(text.contains("T\u{1ea3}i th\u{ea}m"), "{text}");
        ui.fits(720.0);
        open_palette(&ui);
        ui.fits(720.0);
        press(&ui, "Escape", false);
        english(&ui);
        let keys = ui.0.settle(
            "import('./js/i18n.js').then((m) => { const k = m.catalogKeys();
               return JSON.stringify(k.en.sort()) === JSON.stringify(k.vi.sort()); })",
        );
        assert_eq!(keys, json!({ "ok": true }));
    });
}

/// Hold the first answer of the next summaries read in `window.__release`.
fn hold_next_read(page: &Page) {
    wrap_bridge(
        page,
        "runSummariesQuery",
        "real(...args).then((read) => window.__held ? read : new Promise((resolve) => {
           window.__held = 1; window.__release = () => resolve(read); }))",
    );
}

/// The events of `apollo watch RUN --after 0`, as `(seq, type)`.
fn retained(sent: &Sent, client: &ApiClient, run: &str) -> Vec<(String, String)> {
    let run = Uuid::parse_str(run).unwrap();
    sent.handle.block_on(async {
        let mut stream = client.open_watch(run, 0).await.unwrap();
        let mut events = Vec::new();
        while let Some(event) = stream.next_event().await.unwrap() {
            events.push((event.seq.to_string(), event.event_type));
        }
        events
    })
}

/// A settled attempt opened afterwards lists every retained event once, in Chat and in the run
/// details, also after a reload and after its notes are revoked. Nothing is sent again.
fn settled_events(dir: &Path) {
    on_home(stage(dir), |page, client, sent, _| {
        let ui = Ui(page);
        let run = submit(
            sent,
            client,
            "Settled before it was opened",
            &["new", "old"],
        );
        settle(sent, client);
        let events = retained(sent, client, &run);
        assert!(events.len() > 2, "{events:?}");
        let expected: Vec<String> = events.iter().map(|(seq, _)| seq.clone()).collect();
        let posts = sent.posts();
        let listed = |ui: &Ui| ui.values(".steps-log li[data-seq]", "seq");
        // Chat starts with one `admitted` line of its own in place of that event.
        let in_chat: Vec<String> = std::iter::once("0".to_string())
            .chain(
                events
                    .iter()
                    .filter(|(_, kind)| kind != "admitted")
                    .map(|(seq, _)| seq.clone()),
            )
            .collect();
        for route in [format!("#/chat/{run}"), format!("#/runs/{run}")] {
            go(&ui, &route);
            ui.wait(&format!(
                "document.querySelectorAll('.steps-log li[data-seq]').length === {}",
                in_chat.len()
            ));
            std::thread::sleep(QUIET);
            assert_eq!(listed(&ui), in_chat, "{route}");
            page.reload();
            ui.wait(&format!(
                "document.querySelectorAll('.steps-log li[data-seq]').length === {}",
                in_chat.len()
            ));
            assert_eq!(listed(&ui), in_chat, "{route} after reload");
            go(&ui, "#/home");
        }
        assert!(expected.len() >= in_chat.len() - 1);
        revoke(sent, client, "old");
        go(&ui, &format!("#/chat/{run}"));
        ui.wait("document.querySelector('[data-denied]')");
        ui.wait(&format!(
            "document.querySelectorAll('.steps-log li[data-seq]').length === {}",
            in_chat.len()
        ));
        assert!(!body_text(&ui).contains("Settled before it was opened"));
        assert_eq!(retained(sent, client, &run), events);
        assert_eq!((sent.posts(), sent.stops(), sent.retries()), (posts, 0, 0));
    });
}

fn revoked(dir: &Path) {
    on_home(stage(dir), |page, client, sent, _| {
        let ui = Ui(page);
        // Only the oldest attempt reads the note `old`, and it is on the second page.
        let both = submit(sent, client, "Secret comparison", &["new", "old"]);
        settle(sent, client);
        next_second();
        for n in 1..=PAGE {
            submit(sent, client, &format!("Kept goal {n}"), &["new"]);
        }
        settle(sent, client);
        open_history(&ui, PAGE);
        ui.click("activity-more");
        wait_rows(&ui, PAGE + 1);
        assert!(row_text(&ui, &both).contains("Secret comparison"));

        // The runner answered a read before the revocation, and the answer arrives after it.
        hold_next_read(page);
        ui.click("activity-refresh");
        ui.wait("window.__release");
        sent.handle
            .block_on(client.revoke_source("policies", "old"))
            .unwrap();
        // The first page shows nothing of it: the grants do.
        ui.eval("window.dispatchEvent(new Event('focus'))");
        ui.wait(&format!(
            "document.querySelector('[data-activity-row=\"{both}\"]').textContent.includes('Goal hidden')"
        ));
        ui.eval("window.__release()");
        std::thread::sleep(QUIET);
        wait_rows(&ui, PAGE + 1);
        let text = body_text(&ui);
        assert!(!text.contains("Secret comparison"), "{text}");
        assert!(text.contains("Kept goal 1"), "{text}");

        // What stays is the attempt's authorized record, as the CLI reads it.
        let first = listed(sent, client, "limit=20");
        let rest = listed(
            sent,
            client,
            &format!("limit=20&cursor={}", first["next_cursor"].as_str().unwrap()),
        );
        let record = &rest["items"][0];
        assert_eq!(record["run_id"], both.as_str());
        for field in ["goal", "project_id", "submitted_source_ids"] {
            assert_eq!(record[field], Value::Null, "{field}");
        }
        let row = row_text(&ui, &both);
        for kept in ["Attempt 1", "Succeeded", "5 of 5 checks passed", "Report"] {
            assert!(row.contains(kept), "{row}");
        }
        assert!(!row.contains("T\u{e0}i li\u{1ec7}u"), "{row}");
        // Neither Activity nor the palette finds it by its old label.
        type_into(&ui, "activity-search", "Secret");
        ui.wait("document.querySelector('[data-empty=\"search\"]')");
        type_into(&ui, "activity-search", "");
        open_palette(&ui);
        type_into(&ui, "palette-field", "Secret");
        ui.wait("!document.querySelector('[data-command]')");
        press(&ui, "Escape", false);

        // Its report shows the metadata card.
        ui.click(&format!("activity-report-{both}"));
        ui.wait("document.querySelector('[data-content-state=\"denied\"]')");
        assert!(!body_text(&ui).contains("Secret comparison"));

        // Home names no revoked goal either.
        go(&ui, "#/home");
        ui.wait("document.querySelector('[data-section=\"recent\"] [data-run]')");
        assert!(!body_text(&ui).contains("Secret comparison"));

        // With the palette open on a loaded label, the next read takes it away.
        go(&ui, "#/activity");
        wait_rows(&ui, PAGE + 1);
        open_palette(&ui);
        type_into(&ui, "palette-field", "Kept goal");
        ui.wait("document.querySelector('[data-command^=\"run-\"]')");
        sent.handle
            .block_on(client.revoke_source("policies", "new"))
            .unwrap();
        // A revocation that happened elsewhere is seen when the palette opens again.
        press(&ui, "Escape", false);
        open_palette(&ui);
        type_into(&ui, "palette-field", "Kept goal");
        ui.wait("!document.querySelector('[data-command^=\"run-\"]')");
        press(&ui, "Escape", false);
        ui.wait("!document.body.textContent.includes('Kept goal')");
        wait_rows(&ui, PAGE + 1);
    });
}

/// Open and close the palette: it reads the grants, which shows a revocation made elsewhere.
fn observe(ui: &Ui) {
    open_palette(ui);
    press(ui, "Escape", false);
}

fn wait_gone(ui: &Ui, text: &str) {
    ui.wait(&format!(
        "!document.body.textContent.includes({})",
        json!(text)
    ));
}

fn revoke(sent: &Sent, client: &ApiClient, source: &str) {
    sent.handle
        .block_on(client.revoke_source("policies", source))
        .unwrap();
}

fn open_attempt(dir: &Path) {
    on_home(stage(dir), |page, client, sent, _| {
        let ui = Ui(page);
        let settled = submit(sent, client, "Open secret", &["new", "old"]);
        settle(sent, client);
        let waiting = submit(sent, client, "Waiting secret", &["new"]);
        settle(sent, client);
        go(&ui, &format!("#/chat/{settled}"));
        wait_state(&ui, "succeeded");
        assert!(body_text(&ui).contains("Open secret"));

        // A read of the attempt answered before the revocation arrives after it.
        wrap_bridge(
            page,
            "runSummaryGet",
            "real(...args).then((read) => window.__held ? read : new Promise((resolve) => {
               window.__held = 1; window.__release = () => resolve(read); }))",
        );
        ui.click("attempt-refresh");
        ui.wait("window.__release");
        revoke(sent, client, "old");
        observe(&ui);
        wait_gone(&ui, "Open secret");
        ui.eval("window.__release()");
        std::thread::sleep(QUIET);
        assert!(!body_text(&ui).contains("Open secret"));
        ui.wait("document.querySelector('[data-denied]')");

        // The open decision loses its goal and the note names that it read.
        let decision = listed(sent, client, "pending_decisions=true")["items"][0]
            ["pending_decision"]["decision_id"]
            .as_str()
            .unwrap()
            .to_string();
        go(&ui, &format!("#/inbox/{waiting}/{decision}"));
        ui.wait("document.querySelector('[data-option=\"old\"]')");
        assert!(body_text(&ui).contains("Waiting secret"));
        revoke(sent, client, "new");
        observe(&ui);
        wait_gone(&ui, "Waiting secret");
        // The runner then withholds the decision too.
        ui.wait("document.querySelector('[data-closed]')");
        std::thread::sleep(QUIET);
        let text = body_text(&ui);
        assert!(!text.contains("Waiting secret"), "{text}");
        assert!(!text.contains("old.md"), "{text}");
    });
}

fn stale_push(dir: &Path) {
    on_home(stage(dir), |page, client, sent, _| {
        let ui = Ui(page);
        submit(sent, client, "Pushed secret", &["new", "old"]);
        settle(sent, client);
        ui.wait("document.querySelector('[data-section=\"recent\"]').textContent.includes('Pushed secret')");
        // What a poll that started before the revocation answers.
        let old = page.ok(
            "run_summaries_list",
            json!({ "terminal_only": true, "limit": 5 }),
        );
        assert_eq!(old["data"]["items"][0]["goal"], "Pushed secret");
        revoke(sent, client, "old");
        observe(&ui);
        wait_gone(&ui, "Pushed secret");
        let push = json!({ "query": "recent", "g": old["g"], "data": old["data"] });
        page.app().emit("apollo://summaries", push).unwrap();
        std::thread::sleep(QUIET);
        let text = body_text(&ui);
        assert!(!text.contains("Pushed secret"), "{text}");
        ui.wait("document.querySelector('[data-section=\"recent\"] [data-run]')");
    });
}

fn reorder(dir: &Path) {
    on_home(stage(dir), |page, client, sent, _| {
        let ui = Ui(page);
        let batch = |name: &str, count: usize, sources: &[&str]| {
            let runs: Vec<String> = (0..count)
                .map(|n| submit(sent, client, &format!("{name} {n}"), sources))
                .collect();
            settle(sent, client);
            next_second();
            runs
        };
        batch("Oldest", 5, &["new"]);
        let middle = batch("Middle", PAGE, &["new"]);
        batch("Newest", PAGE, &["new", "old"]);
        open_history(&ui, PAGE);
        ui.click("activity-more");
        wait_rows(&ui, 2 * PAGE);
        ui.click("activity-more");
        wait_rows(&ui, 2 * PAGE + 5);

        // A whole page of older attempts changes and moves above the loaded ones.
        for run in &middle {
            let run = Uuid::parse_str(run).unwrap();
            sent.handle.block_on(client.stop_run(run)).unwrap();
        }
        settle(sent, client);
        let first = listed(sent, client, "limit=20");
        ui.click("activity-refresh");
        ui.wait(&format!(
            "document.querySelector('{ROWS}').dataset.activityRow === '{}'",
            ids(&first)[0]
        ));
        wait_rows(&ui, PAGE);
        ui.click("activity-more");
        wait_rows(&ui, 2 * PAGE);
        ui.click("activity-more");
        wait_rows(&ui, 2 * PAGE + 5);
        assert_eq!(rows(&ui), ids(&listed(sent, client, "limit=100")));

        // A first page that did not move keeps the later pages.
        ui.click("activity-refresh");
        std::thread::sleep(QUIET);
        assert_eq!(rows(&ui).len(), 2 * PAGE + 5);
    });
}

fn profile(dir: &Path) {
    on_home(stage(dir), |page, client, sent, _| {
        let ui = Ui(page);
        for n in 1..=PAGE + 2 {
            submit(sent, client, &format!("Goal {n}"), &["new", "old"]);
        }
        settle(sent, client);
        open_history(&ui, PAGE);
        // A later page is in flight when another profile takes over.
        hold_next_read(page);
        ui.click("activity-more");
        ui.wait("window.__release");
        open_palette(&ui);
        type_into(&ui, "palette-field", "Goal");
        ui.wait("document.querySelector('[data-command^=\"run-\"]')");

        // Reads of the new profile do not answer yet, so only kept rows could show.
        wrap_bridge(page, "runSummariesQuery", "new Promise(() => {})");
        let mut view = page.ok("attach_get", json!({}));
        view["profile_id"] = json!(Uuid::new_v4());
        page.app().emit("apollo://attach", view).unwrap();
        ui.wait("!document.querySelector('[data-state=\"palette\"]')");
        wait_rows(&ui, 0);
        ui.eval("window.__release()");
        std::thread::sleep(QUIET);
        wait_rows(&ui, 0);
        assert!(!body_text(&ui).contains("Goal 1"));
        open_palette(&ui);
        type_into(&ui, "palette-field", "Goal");
        std::thread::sleep(QUIET);
        assert!(!commands(&ui).iter().any(|id| id.starts_with("run-")));
    });
}

fn restart(dir: &Path) {
    let stage: Stage = stage(dir);
    let sent = stage.sent();
    let restart = stage.restart_metrics();
    let root: PathBuf = stage.root.clone();
    let runtime = stage.runtime;
    let client = stage.client;
    let generation = runtime.block_on(attach(&root));
    let runner = Arc::new(Mutex::new(Some(stage.service)));
    let held = runner.clone();
    with_bridge(
        &root.clone(),
        shell::context(),
        Bridge::new(generation),
        move |page: Page| {
            let ui = Ui(&page);
            ready(&ui);
            english(&ui);
            for n in 1..=PAGE + 1 {
                submit(&sent, &client, &format!("Goal {n}"), &["new", "old"]);
            }
            settle(&sent, &client);
            // One attempt is still waiting when the runner stops.
            let waiting = submit(&sent, &client, "Waits through the restart", &["old"]);
            let before = listed(&sent, &client, "limit=100");
            open_history(&ui, PAGE);
            ui.click("activity-more");
            wait_rows(&ui, PAGE + 2);
            assert_eq!(rows(&ui), ids(&before));

            let service = held.lock().unwrap().take().unwrap();
            sent.handle.block_on(service.shutdown()).unwrap();
            ui.wait("document.querySelector('[data-connection=\"disconnected\"]')");
            assert_eq!(rows(&ui), ids(&before));
            assert_eq!(
                ui.eval("document.querySelector('[data-k=\"activity-refresh\"]').getAttribute('aria-disabled')"),
                "true"
            );

            let service = sent
                .handle
                .block_on(start_service_with_metrics(&root, restart))
                .unwrap();
            *held.lock().unwrap() = Some(service);
            ui.wait("!document.querySelector('[data-connection], [data-banner]')");
            let fresh = sent.handle.block_on(attach(&root)).client;
            let after = listed(&sent, &fresh, "limit=100");
            wait_rows(&ui, PAGE + 2);
            ui.wait(&format!(
                "document.querySelector('[data-activity-row=\"{waiting}\"] [data-run-state=\"waiting_for_input\"]')"
            ));
            let mut shown = rows(&ui);
            let mut known = ids(&after);
            shown.sort();
            known.sort();
            assert_eq!(shown, known);
            // The same attempts, digests and checks as before the stop.
            for old in before["items"].as_array().unwrap() {
                let new = after["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|run| run["run_id"] == old["run_id"])
                    .unwrap();
                for field in ["task_id", "attempt_number", "report", "checks"] {
                    assert_eq!(new[field], old[field], "{field}");
                }
            }
            page.reload();
            wait_rows(&ui, PAGE);
            assert_eq!(rows(&ui), ids(&listed(&sent, &fresh, "limit=20")));
        },
    );
    let service = runner.lock().unwrap().take().unwrap();
    runtime.block_on(service.shutdown()).unwrap();
}

fn palette(dir: &Path) {
    on_home(stage(dir), |page, client, sent, _| {
        let ui = Ui(page);
        // Away from an attempt there is nothing to stop, retry or copy.
        ui.eval("document.querySelector('[data-k=\"goal\"]').focus()");
        open_palette(&ui);
        let offered = commands(&ui);
        for present in [
            "go-home",
            "go-chat",
            "go-inbox",
            "go-activity",
            "go-settings",
            "new-goal",
        ] {
            assert!(offered.contains(&present.to_string()), "{offered:?}");
        }
        for absent in ["stop", "retry", "copy-link", "go-agents", "go-usage"] {
            assert!(!offered.contains(&absent.to_string()), "{offered:?}");
        }
        // The current language and theme are not offered.
        assert!(
            offered.contains(&"lang-vi".to_string()) && !offered.contains(&"lang-en".to_string())
        );
        assert_eq!(
            offered.iter().filter(|id| id.starts_with("theme-")).count(),
            2
        );
        press(&ui, "Escape", false);
        ui.wait("!document.querySelector('[data-state=\"palette\"]')");
        ui.wait_focus("goal");
        // Ctrl+K also closes it, and the top bar button is an opener too.
        open_palette(&ui);
        press(&ui, "k", true);
        ui.wait_focus("goal");
        ui.click("palette-open");
        ui.wait_focus("palette-field");
        press(&ui, "Tab", false);
        ui.wait_focus("palette-field");
        press(&ui, "Escape", false);
        ui.wait_focus("palette-open");

        // Arrows move the selection that the field announces, and wrap.
        open_palette(&ui);
        let selected = "document.querySelector('[data-k=\"palette-field\"]').getAttribute('aria-activedescendant')";
        assert_eq!(ui.text(selected), "pal-go-home");
        press(&ui, "ArrowDown", false);
        assert_eq!(ui.text(selected), "pal-go-chat");
        press(&ui, "ArrowUp", false);
        press(&ui, "ArrowUp", false);
        assert_eq!(
            ui.text(selected),
            format!("pal-{}", offered.last().unwrap())
        );
        type_into(&ui, "palette-field", "no such command");
        ui.wait("!document.querySelector('[data-command]')");
        assert!(body_text(&ui).contains("No matching command."));
        type_into(&ui, "palette-field", "activity");
        press(&ui, "Enter", false);
        ui.wait("location.hash === '#/activity'");
        ui.wait_focus("page-title");

        open_palette(&ui);
        type_into(&ui, "palette-field", "new goal");
        press(&ui, "Enter", false);
        ui.wait("location.hash === '#/chat'");
        ui.wait_focus("goal");

        // A waiting attempt can be stopped, not retried.
        let run = submit(sent, client, "Stop me from the palette", &["old"]);
        go(&ui, &format!("#/chat/{run}"));
        wait_state(&ui, "waiting_for_input");
        open_palette(&ui);
        ui.wait("document.querySelector('[data-command=\"stop\"]')");
        assert!(!commands(&ui).contains(&"retry".to_string()));
        ui.eval("window.__copied = null; navigator.clipboard.writeText = (t) => { window.__copied = t; return Promise.resolve(); }");
        type_into(&ui, "palette-field", "copy link");
        press(&ui, "Enter", false);
        ui.wait(&format!("window.__copied === '#/runs/{run}'"));
        open_palette(&ui);
        type_into(&ui, "palette-field", "stop current");
        press(&ui, "Enter", false);
        wait_state(&ui, "cancelled");
        ui.wait_focus("state-chip");
        assert_eq!(sent.stops(), 1);

        // Stopped: retry replaces stop, and asks before it sends.
        ui.wait("document.querySelector('[data-k=\"retry\"]:not([disabled])')");
        open_palette(&ui);
        ui.wait("document.querySelector('[data-command=\"retry\"]')");
        assert!(!commands(&ui).contains(&"stop".to_string()));
        type_into(&ui, "palette-field", "retry last");
        press(&ui, "Enter", false);
        ui.wait("document.querySelector('[data-k=\"dialog-cancel\"]')");
        // The palette does not open over a dialog.
        press(&ui, "k", true);
        assert_eq!(
            ui.eval("!!document.querySelector('[data-state=\"palette\"]')"),
            false
        );
        ui.click("dialog-cancel");
        assert_eq!(sent.retries(), 0);

        // From the run details, the retry opens on the attempt itself.
        go(&ui, &format!("#/runs/{run}"));
        ui.wait("document.querySelector('[data-run-details]')");
        open_palette(&ui);
        type_into(&ui, "palette-field", "retry last");
        ui.wait("document.querySelector('[data-command=\"retry\"]')");
        press(&ui, "Enter", false);
        ui.wait("document.querySelector('[data-k=\"dialog-retry\"]')");
        ui.click("dialog-retry");
        ui.wait(&format!(
            "location.hash.startsWith('#/chat/') && location.hash !== '#/chat/{run}'"
        ));
        assert_eq!(sent.retries(), 1);

        // Language and theme.
        open_palette(&ui);
        type_into(&ui, "palette-field", "dark theme");
        press(&ui, "Enter", false);
        ui.wait("document.documentElement.dataset.theme === 'dark'");
        open_palette(&ui);
        type_into(&ui, "palette-field", "switch language");
        press(&ui, "Enter", false);
        ui.wait("document.documentElement.lang === 'vi'");
        open_palette(&ui);
        type_into(&ui, "palette-field", "hoat dong");
        ui.wait("document.querySelector('[data-command=\"go-activity\"]')");
        press(&ui, "Escape", false);
        english(&ui);
    });
}

fn stop_in_flight(dir: &Path) {
    on_home(stage(dir), |page, client, sent, _| {
        let ui = Ui(page);
        let run = submit(sent, client, "Stop me once", &["old"]);
        go(&ui, &format!("#/chat/{run}"));
        wait_state(&ui, "waiting_for_input");
        // Held before the runner hears of it: no read can show the Stop, so only the page knows.
        wrap_bridge(
            page,
            "runStop",
            "new Promise((resolve) => {
               window.__stopCalls = (window.__stopCalls || 0) + 1;
               window.__release = () => resolve(real(...args)); })",
        );
        ui.click("stop");
        ui.wait("window.__release && document.querySelector('[data-k=\"stop\"]:disabled')");

        ui.click("palette-open");
        ui.wait("document.querySelector('[data-command=\"copy-link\"]')");
        let offered = commands(&ui);
        for absent in ["stop", "retry"] {
            assert!(!offered.contains(&absent.to_string()), "{offered:?}");
        }
        assert_eq!(sent.stops(), 0);

        // The open palette follows the answer: the attempt is stopped and can be retried.
        ui.eval("window.__release()");
        wait_state(&ui, "cancelled");
        ui.wait("document.querySelector('[data-command=\"retry\"]')");
        let offered = commands(&ui);
        assert!(!offered.contains(&"stop".to_string()), "{offered:?}");
        assert!(offered.contains(&"copy-link".to_string()), "{offered:?}");
        assert_eq!(ui.eval("window.__stopCalls"), 1);
        assert_eq!((sent.stops(), sent.retries()), (1, 0));
    });
}
