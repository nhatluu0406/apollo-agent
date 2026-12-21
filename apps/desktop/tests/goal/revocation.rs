//! J6 through Settings, Projects: the owner revokes one note, and only that note. The revocation is
//! sent once, evicts what was cached or in flight, keeps the attempts and their Stop, and after an
//! uncertain answer waits for the owner.

use std::path::Path;
use std::time::Duration;

use apollo_client::connect::ApiClient;
use apollo_core::wire::{RegisterProject, RegisterSource};
use serde_json::json;

use crate::decisions::{go, open_from_inbox, show, submit_one, wait_state};
use crate::history::{settle, submit};
use crate::results::{content_state, has_body};
use crate::scenarios::{on_home, ready, stage, type_goal, wrap_bridge, Sent};
use crate::ui::Ui;

pub const ALL: &[crate::page::Scenario] = &[
    ("settings_revoke_one_note", revoke_one),
    ("settings_revoke_uncertain_waits_for_the_owner", uncertain),
    ("revocation_elsewhere_holds_send_for_review", elsewhere),
    (
        "revocation_seen_in_summaries_keeps_stop_on_home",
        held_on_home,
    ),
    ("revocation_drops_cached_decision_names", cached_names),
];

const QUIET: Duration = Duration::from_millis(1200);
const NOTES: &str = "[data-note]";
const EFFECT: &str =
    "Apollo will stop reading this note. Reports and evidence that used this grant will be \
     hidden. Adding the note again allows new work only. You can still stop an active attempt.";

fn notes(ui: &Ui) -> Vec<String> {
    ui.values(NOTES, "note")
}

fn open_projects(ui: &Ui) {
    go(ui, "#/settings/projects");
    ui.wait("document.querySelector('[data-section=\"projects\"] [data-note]')");
}

/// Count the revocations that the page sends.
fn count_revokes(page: &crate::page::Page) {
    wrap_bridge(
        page,
        "sourceRevoke",
        "(window.__revokes = (window.__revokes ?? 0) + 1, real(...args))",
    );
}

fn revokes(ui: &Ui) -> u64 {
    ui.eval("window.__revokes ?? 0").as_u64().unwrap()
}

/// The code with which the runner refuses a read of the note, or `None` while it is granted.
fn refusal(sent: &Sent, client: &ApiClient, source: &str) -> Option<String> {
    let read = sent.handle.block_on(client.get_source("policies", source));
    read.err().map(|error| error.code().to_string())
}

fn text(ui: &Ui, selector: &str) -> String {
    ui.text(&format!(
        "document.querySelector('{selector}')?.textContent"
    ))
}

fn disabled(ui: &Ui, key: &str) -> bool {
    ui.eval(&format!(
        "document.querySelector('[data-k=\"{key}\"]').disabled"
    )) == true
}

fn revoke_one(dir: &Path) {
    on_home(stage(dir), |page, client, sent, _| {
        let ui = Ui(page);
        let settled = submit(sent, client, "Prior secret", &["new", "old"]);
        settle(sent, client);
        let waiting = submit(sent, client, "Waiting secret", &["old"]);
        settle(sent, client);
        let snapshot = show(sent, client, &settled);
        let report = snapshot["outcome"]["report"]["ref_id"]
            .as_str()
            .unwrap()
            .to_string();
        let report_route = format!("#/runs/{settled}/report/{report}");

        // The composer shows both notes, chosen by default.
        ready(&ui);
        type_goal(&ui, "Next goal");
        ui.wait("document.querySelector('[data-k=\"source-old\"]').checked");
        // A note is placed by its folder, not by its ID.
        assert_eq!(
            text(&ui, "[data-source=\"old\"] [data-where]"),
            "T\u{e0}i li\u{1ec7}u"
        );
        // The report was read before the revocation.
        go(&ui, &report_route);
        content_state(&ui, "ready");

        open_projects(&ui);
        assert_eq!(notes(&ui), ["policies/new", "policies/old"]);
        let row = text(&ui, "[data-note=\"policies/old\"]");
        assert!(row.contains("old.md") && row.contains("ID old"), "{row}");
        assert_eq!(row.matches("old.md").count(), 1, "{row}");
        assert!(text(&ui, "[data-project=\"policies\"]").contains("Read only"));
        for width in [720.0, 1280.0] {
            ui.fits(width);
        }
        count_revokes(page);

        // Cancel and Escape send nothing and return focus to the row's button.
        for dismiss in ["cancel", "escape"] {
            ui.click("revoke:policies/old");
            ui.wait_focus("dialog-keep");
            let body = text(&ui, "#dialog-body");
            assert!(body.contains("old.md") && body.contains("ID old"), "{body}");
            assert!(body.contains(EFFECT), "{body}");
            if dismiss == "cancel" {
                ui.click("dialog-keep");
            } else {
                ui.eval(
                    "document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))",
                );
            }
            ui.wait("!document.querySelector('[role=\"dialog\"]')");
            ui.wait_focus("revoke:policies/old");
        }
        assert_eq!(revokes(&ui), 0);
        assert_eq!(refusal(sent, client, "old"), None);

        // A list of notes read before the revocation arrives after it.
        wrap_bridge(
            page,
            "sourcesList",
            "real(...args).then((read) => window.__held ? read : new Promise((resolve) => {
               window.__held = 1; window.__release = () => resolve(read); }))",
        );
        ui.click("projects-refresh");
        ui.wait("window.__release");
        ui.click("revoke:policies/old");
        ui.click("dialog-revoke");
        ui.wait("document.querySelector('[data-revoke=\"revoked\"]')");
        ui.wait_focus("revoke-status");
        assert_eq!(notes(&ui), ["policies/new"]);
        ui.eval("window.__release()");
        std::thread::sleep(QUIET);
        assert_eq!(notes(&ui), ["policies/new"]);
        assert_eq!(revokes(&ui), 1);
        // Only that note: the runner refuses it, keeps the other one and calls a repeat a replay.
        assert_eq!(
            refusal(sent, client, "old").as_deref(),
            Some("grant_revoked")
        );
        assert_eq!(refusal(sent, client, "new"), None);
        let again = sent
            .handle
            .block_on(client.revoke_source("policies", "old"));
        assert!(again.unwrap().data.already_revoked);
        assert!(!text(&ui, "body").contains("old.md"));

        // The composer refuses the selection that held the note, until the owner reviews it.
        go(&ui, "#/home");
        ui.wait("document.querySelector('[data-stale-selection=\"grant_revoked\"]')");
        let stale = text(&ui, "[data-stale-selection]");
        assert!(
            stale.contains("Access to these notes was revoked."),
            "{stale}"
        );
        assert!(disabled(&ui, "send"));
        assert_eq!(ui.values("[data-source]", "source"), ["new"]);
        let posts = sent.posts();
        ui.click("selection-keep");
        ui.wait("!document.querySelector('[data-stale-selection]')");
        ui.wait("!document.querySelector('[data-k=\"send\"]').disabled");
        assert_eq!(
            ui.text("document.querySelector('[data-k=\"goal\"]').value"),
            "Next goal"
        );
        assert_eq!(sent.posts(), posts, "nothing was sent");

        // Prior attempts keep their identity and lose their labels and content.
        go(&ui, "#/activity");
        ui.wait("document.querySelectorAll('[data-activity-row]').length === 2");
        let body = text(&ui, "body");
        assert!(
            !body.contains("Prior secret") && !body.contains("Waiting secret"),
            "{body}"
        );
        go(&ui, &report_route);
        content_state(&ui, "denied");
        assert!(!has_body(&ui));
        assert_eq!(text(&ui, "[data-run-id]"), settled);

        // The active attempt still stops.
        go(&ui, &format!("#/chat/{waiting}"));
        ui.wait("document.querySelector('[data-denied]')");
        ui.wait("document.querySelector('[data-k=\"stop\"]:not([disabled])')");
        ui.click("stop");
        ui.wait(&format!(
            "document.querySelector('[data-attempt=\"{waiting}\"] [data-k=\"state-chip\"]')"
        ));
        settle(sent, client);
        ui.wait("!document.querySelector('[data-k=\"stop\"]')");
        assert_eq!(show(sent, client, &waiting)["state"], json!("cancelled"));
        assert_eq!(sent.stops(), 1);
        assert_eq!(revokes(&ui), 1);

        // The same file under a new ID serves new work and reopens nothing.
        let again = RegisterSource {
            source_id: "old-2".into(),
            path: sent
                .handle
                .block_on(client.get_source("policies", "new"))
                .unwrap()
                .data
                .path
                .unwrap()
                .replace("new.md", "old.md"),
            grant_read: true,
        };
        sent.handle
            .block_on(client.register_source("policies", "test:old-2", &again))
            .unwrap();
        let next = submit(sent, client, "After the new grant", &["new", "old-2"]);
        settle(sent, client);
        go(&ui, &format!("#/chat/{next}"));
        ui.wait("document.querySelector('[data-preview-body]')");
        go(&ui, &report_route);
        content_state(&ui, "denied");
        assert!(!has_body(&ui));
        go(&ui, &format!("#/chat/{settled}"));
        ui.wait("document.querySelector('[data-denied]')");
        std::thread::sleep(QUIET);
        assert!(ui.eval("!document.querySelector('[data-preview-body]')") == true);
    });
}

fn uncertain(dir: &Path) {
    on_home(stage(dir), |page, client, sent, _| {
        let ui = Ui(page);
        // The composer shows both notes by default, never touched by the owner.
        ready(&ui);
        ui.wait("document.querySelector('[data-k=\"source-old\"]').checked");
        open_projects(&ui);
        page.settle("import('./js/bridge.js').then((m) => { window.__Error = m.BridgeError; })");
        // `__send` lets the call reach the runner; the answer is lost either way.
        wrap_bridge(
            page,
            "sourceRevoke",
            "{ window.__revokes = (window.__revokes ?? 0) + 1;
               const lost = () => { throw new window.__Error({ code: 'transport_interrupted',
                 message: '', disposition: 'unknown' }); };
               return window.__send ? real(...args).then(lost) : Promise.resolve().then(lost); }",
        );
        let confirm = |ui: &Ui| {
            ui.click("revoke:policies/old");
            ui.wait_focus("dialog-keep");
            ui.click("dialog-revoke");
        };

        // Nothing reached the runner: the note is still listed and nothing is sent again.
        confirm(&ui);
        ui.wait("document.querySelector('[data-revoke=\"unknown\"]')");
        ui.wait_focus("revoke-status");
        let status = text(&ui, "[data-revoke]");
        assert!(
            status.contains("Unknown whether this was sent."),
            "{status}"
        );
        assert!(status.contains("still granted"), "{status}");
        std::thread::sleep(QUIET);
        assert_eq!(revokes(&ui), 1);
        assert_eq!(refusal(sent, client, "old"), None);
        assert!(!disabled(&ui, "revoke:policies/old"));

        // The grants cannot be read after it: no repeat until a read succeeds.
        wrap_bridge(
            page,
            "projectsList",
            "window.__offline ? Promise.reject(new window.__Error({ code: 'transport_interrupted',
               message: '', disposition: 'unavailable' })) : real(...args)",
        );
        ui.eval("window.__offline = true");
        confirm(&ui);
        ui.wait("document.querySelector('[data-revoke=\"unknown\"]')");
        ui.wait("document.querySelector('[data-k=\"projects-error\"]')");
        assert!(text(&ui, "[data-revoke]").contains("Check again before repeating."));
        assert!(disabled(&ui, "revoke:policies/old"));
        ui.eval("window.__offline = false");
        ui.click("projects-refresh");
        ui.wait("!document.querySelector('[data-k=\"revoke:policies/old\"]').disabled");
        assert_eq!(revokes(&ui), 2);

        // It reached the runner and only the answer was lost: the read says it is revoked.
        ui.eval("window.__send = true");
        confirm(&ui);
        ui.wait("document.querySelector('[data-revoke=\"revoked\"]')");
        assert_eq!(notes(&ui), ["policies/new"]);
        std::thread::sleep(QUIET);
        assert_eq!(revokes(&ui), 3);
        assert_eq!(
            refusal(sent, client, "old").as_deref(),
            Some("grant_revoked")
        );
        // Also after a lost answer, the default selection does not shift silently.
        go(&ui, "#/home");
        ui.wait("document.querySelector('[data-stale-selection=\"grant_revoked\"]')");
    });
}

const STALE: &str = "document.querySelector('[data-stale-selection=\"grant_revoked\"]')";
/** Longer than the slowest poll of a visible, unfocused window. */
const POLLED: Duration = Duration::from_secs(40);

fn revoke(sent: &Sent, client: &ApiClient, source: &str) {
    let revoked = sent
        .handle
        .block_on(client.revoke_source("policies", source));
    revoked.unwrap();
}

fn focus_window(ui: &Ui) {
    ui.eval("window.dispatchEvent(new Event('focus'))");
}

/// The checked notes of the composer by send position.
fn chosen(ui: &Ui) -> Vec<String> {
    let script = "[...document.querySelectorAll('[data-source][data-position]')]
        .sort((a, b) => a.dataset.position - b.dataset.position).map((e) => e.dataset.source)";
    serde_json::from_value(ui.eval(script)).unwrap()
}

/// A revocation outside Settings, of a default that the owner never touched.
fn elsewhere(dir: &Path) {
    let stage = stage(dir);
    let scope = dir.join("T\u{e0}i li\u{1ec7}u");
    let other = dir.join("other");
    std::fs::create_dir(&other).unwrap();
    std::fs::write(scope.join("extra.md"), "# Extra\n").unwrap();
    std::fs::write(other.join("memo.md"), "# Memo\n").unwrap();
    stage.runtime.block_on(async {
        let extra = RegisterSource {
            source_id: "extra".into(),
            path: scope.join("extra.md").to_str().unwrap().into(),
            grant_read: true,
        };
        let sent = stage
            .client
            .register_source("policies", "test:extra", &extra);
        sent.await.unwrap();
        let project = RegisterProject {
            project_id: "zeta".into(),
            scope_root: other.to_str().unwrap().into(),
            grant_read: true,
        };
        let sent = stage.client.register_project("test:zeta", &project);
        sent.await.unwrap();
        let memo = RegisterSource {
            source_id: "memo".into(),
            path: other.join("memo.md").to_str().unwrap().into(),
            grant_read: true,
        };
        let sent = stage.client.register_source("zeta", "test:memo", &memo);
        sent.await.unwrap();
    });
    on_home(stage, |page, client, sent, _| {
        let ui = Ui(page);
        ready(&ui);
        type_goal(&ui, "Kept goal");
        assert_eq!(chosen(&ui), ["extra", "new"]);
        assert!(!disabled(&ui, "send"));

        revoke(sent, client, "new");
        focus_window(&ui);
        ui.wait(STALE);
        // The third note does not take the revoked one's place.
        assert_eq!(chosen(&ui), ["extra"]);
        assert!(disabled(&ui, "send"));
        page.reload();
        ui.wait(STALE);
        assert_eq!(chosen(&ui), ["extra"]);
        assert!(disabled(&ui, "send"));
        ui.click("selection-keep");
        ui.wait(&format!("!{STALE}"));
        assert_eq!(chosen(&ui), ["extra"]);
        assert!(!disabled(&ui, "send"));

        // The whole project of the selection goes: another one is shown, and Send waits.
        let gone = sent.handle.block_on(client.revoke_project("policies"));
        gone.unwrap();
        focus_window(&ui);
        ui.wait("document.querySelector('[data-source=\"memo\"]')");
        ui.wait(STALE);
        assert!(disabled(&ui, "send"));
        std::thread::sleep(QUIET);
        assert_eq!(sent.posts(), 0);
        ui.click("selection-keep");
        ui.wait(&format!("!{STALE}"));
        assert!(!disabled(&ui, "send"));
    });
}

/// A waiting attempt loses its grant elsewhere. Only polled summaries say so.
fn held_on_home(dir: &Path) {
    on_home(stage(dir), |page, client, sent, _| {
        let ui = Ui(page);
        let run = submit_one(&ui, "Secret goal");
        go(&ui, "#/home");
        ready(&ui);
        type_goal(&ui, "Next goal");
        ui.wait(&format!(
            "document.querySelector('[data-section=\"inbox\"] [data-run=\"{run}\"]')"
        ));
        assert_eq!(chosen(&ui), ["new", "old"]);

        // The bridge emits a page only when it differs from the one it emitted before, so let a
        // poll deliver the waiting attempt first: the longest cadence is 15 s.
        std::thread::sleep(Duration::from_secs(17));
        revoke(sent, client, "old");
        let held = format!("[data-section=\"held\"] [data-run=\"{run}\"]");
        ui.wait_within(&format!("document.querySelector('{held}')"), POLLED);
        let row = text(&ui, &held);
        assert!(
            row.contains("Goal hidden") && !row.contains("Secret"),
            "{row}"
        );
        ui.wait(&format!(
            "!document.querySelector('[data-section=\"inbox\"] [data-run=\"{run}\"]')"
        ));
        ui.wait(STALE);
        assert!(disabled(&ui, "send"));
        assert!(!text(&ui, "[data-state]").contains("Secret"));

        // Without any granted note, Home still leads to Stop, also after a reload.
        revoke(sent, client, "new");
        focus_window(&ui);
        ui.wait("!document.querySelector('[data-source]')");
        page.reload();
        ui.wait(&format!("document.querySelector('{held}')"));
        assert_eq!(ui.text("location.hash"), "#/home");
        ui.click(&format!("held-{run}"));
        ui.wait(&format!("location.hash === '#/chat/{run}'"));
        ui.wait("document.querySelector('[data-k=\"stop\"]:not([disabled])')");
        assert!(ui.eval("!document.querySelector('[data-decision]')") == true);
        let chip = "[data-section=\"progress\"] [data-run-state]";
        assert_eq!(text(&ui, chip), "Waiting, access revoked");
        ui.click("stop");
        wait_state(&ui, "cancelled");
        assert_eq!(show(sent, client, &run)["state"], "cancelled");
        assert_eq!(sent.stops(), 1);
    });
}

/// A decision card that was read keeps no note name once a summary shows a lost grant.
fn cached_names(dir: &Path) {
    on_home(stage(dir), |page, client, sent, _| {
        let ui = Ui(page);
        let both = submit(sent, client, "Uses both", &["new", "old"]);
        settle(sent, client);
        let run = submit_one(&ui, "Offered the newer note");
        let decision = show(sent, client, &run)["decision"]["decision_id"]
            .as_str()
            .unwrap()
            .to_string();
        open_from_inbox(&ui, &run, &decision);
        assert!(text(&ui, "[data-decision]").contains("new.md"));
        go(&ui, "#/home");
        let recent = format!("[data-section=\"recent\"] [data-run=\"{both}\"]");
        ui.wait(&format!(
            "document.querySelector('{recent}')?.textContent.includes('Uses both')"
        ));
        // No list of notes answers from here on, so only the summaries say what happened.
        wrap_bridge(
            page,
            "sourcesList",
            "window.__offline ? new Promise(() => {}) : real(...args)",
        );
        ui.eval("window.__offline = true");
        revoke(sent, client, "new");
        ui.wait_within(
            &format!("document.querySelector('{recent}')?.textContent.includes('Goal hidden')"),
            POLLED,
        );
        go(&ui, &format!("#/inbox/{run}/{decision}"));
        ui.wait("document.querySelector('[data-decision]')");
        std::thread::sleep(QUIET);
        assert!(!text(&ui, "[data-decision]").contains("new.md"));
        assert!(ui.eval("!document.querySelector('[data-option] input:not([disabled])')") == true);
        assert!(disabled(&ui, "decision-answer"));

        ui.eval("window.__offline = false");
        focus_window(&ui);
        ui.wait("document.querySelector('[data-option=\"new\"][data-available=\"false\"]')");
        assert!(!text(&ui, "[data-decision]").contains("new.md"));
    });
}
