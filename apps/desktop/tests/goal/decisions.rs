//! The verified outcome (J1) and the one decision shared by Chat and the Inbox (J2), with its
//! denial, stale, expiry and revocation paths. IDs and outcomes are compared with the shared
//! client that `apollo show` and `apollo list` use.

use std::path::Path;

use apollo_client::connect::ApiClient;
use apollo_core::wire::DecisionResponse;
use apollo_service::executor::ExecutorConfig;
use chrono::Duration as ChronoDuration;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::page::{Page, Scenario};
use crate::scenarios::{
    attempt_shown, on_home, ready, stage, stage_with, type_goal, wrap_bridge, Sent,
};
use crate::ui::{english, Ui};

pub const ALL: &[Scenario] = &[
    ("inbox_success_shows_the_verified_outcome", success),
    ("inbox_one_decision_is_shared_with_chat", shared_decision),
    ("inbox_deny_moves_to_the_next_decision", deny),
    ("inbox_stale_answers_show_the_recorded_truth", stale),
    ("inbox_expired_decision_ends_the_attempt", expired),
    ("inbox_revoked_notes_cannot_be_chosen", revoked),
];

const CHECKS: [&str; 5] = [
    "pinned_revisions_valid",
    "citation_resolves",
    "report_structure_valid",
    "comparison_claims_valid",
    "staged_digest_matches",
];

pub(crate) fn go(ui: &Ui, hash: &str) {
    ui.eval(&format!("location.hash = {}", json!(hash)));
}

/// Submit one note from Home, which needs one decision. Returns the run, shown in Chat.
pub(crate) fn submit_one(ui: &Ui, goal: &str) -> String {
    let run = send_one(ui, goal);
    wait_card(ui);
    run
}

/// As `submit_one`, without waiting for the note names.
fn send_one(ui: &Ui, goal: &str) -> String {
    go(ui, "#/home");
    ready(ui);
    type_goal(ui, goal);
    // Keep only the older note, so the newer one is offered.
    ui.eval(
        "(() => { const e = document.querySelector('[data-k=\"source-new\"]');
           if (e.checked) e.click(); })()",
    );
    ui.wait("document.querySelector('[data-hint=\"one\"]')");
    ui.click("send");
    attempt_shown(ui).0
}

/// The decision card with its options read.
pub(crate) fn wait_card(ui: &Ui) {
    ui.wait("document.querySelector('[data-decision] [data-option]')");
}

/// The run as the shared client reads it.
pub(crate) fn show(sent: &Sent, client: &ApiClient, run: &str) -> Value {
    let id = Uuid::parse_str(run).unwrap();
    let snapshot = sent.handle.block_on(client.get_run(id)).unwrap().data;
    serde_json::to_value(snapshot).unwrap()
}

fn decision_of(sent: &Sent, client: &ApiClient, run: &str) -> (String, String) {
    let snapshot = show(sent, client, run);
    let decision = &snapshot["decision"];
    let text = |field: &str| decision[field].as_str().unwrap().to_string();
    (text("decision_id"), text("expires_at"))
}

pub(crate) fn wait_state(ui: &Ui, state: &str) {
    ui.wait(&format!(
        "document.querySelector('[data-section=\"progress\"] [data-run-state=\"{state}\"]')"
    ));
}

pub(crate) fn headline(ui: &Ui) -> String {
    ui.text("document.querySelector('[data-section=\"outcome\"] h2').textContent")
}

/// A failed attempt with its reason and no report.
fn assert_failed(ui: &Ui, reason: &str) {
    wait_state(ui, "failed");
    ui.wait(&format!(
        "document.querySelector('[data-section=\"outcome\"] [data-reason=\"{reason}\"]')"
    ));
    assert_eq!(headline(ui), "Failed");
    assert!(
        ui.eval(
            "!document.querySelector('[data-report-ref]')
               && document.querySelector('[data-section=\"outcome\"]').dataset.verified === 'false'
               && !document.querySelector('[data-decision]')"
        ) == true
    );
}

fn badge(ui: &Ui, text: Option<&str>) {
    let condition = match text {
        Some(text) => format!("document.querySelector('[data-badge=\"{text}\"]')"),
        None => "!document.querySelector('[data-badge]')".into(),
    };
    ui.wait(&condition);
}

/// Open the decision of `run` from the Inbox list.
pub(crate) fn open_from_inbox(ui: &Ui, run: &str, decision: &str) {
    ui.click("nav-inbox");
    ui.wait("location.hash === '#/inbox'");
    ui.wait(&format!(
        "document.querySelector('[data-decision-row=\"{decision}\"]')"
    ));
    ui.click(&format!("inbox-{decision}"));
    ui.wait(&format!("location.hash === '#/inbox/{run}/{decision}'"));
    wait_card(ui);
}

/// Gaining window focus reads again without replacing controls, so the click that focused the
/// window is not lost.
fn assert_focus_keeps_controls(ui: &Ui, key: &str) {
    // Let the reads of this entry finish first.
    std::thread::sleep(std::time::Duration::from_millis(600));
    ui.eval(&format!(
        "(() => {{ window.__held = document.querySelector('[data-k=\"{key}\"]');
           window.dispatchEvent(new Event('focus')); }})()"
    ));
    std::thread::sleep(std::time::Duration::from_millis(600));
    assert!(
        ui.eval("window.__held.isConnected") == true,
        "{key} was replaced"
    );
}

fn success(dir: &Path) {
    on_home(stage(dir), |page, client, sent, _| {
        let ui = Ui(page);
        type_goal(&ui, "Compare retention");
        ui.click("send");
        let (run, _) = attempt_shown(&ui);
        wait_state(&ui, "succeeded");
        ui.wait("document.querySelector('[data-section=\"details\"] [data-check]')");
        assert_eq!(headline(&ui), "Verified report, 5 of 5 checks passed");
        // The goal leads, the preview follows the outcome and the codes stay in Details.
        ui.wait("document.querySelector('[data-section=\"preview\"] [data-preview-body]')");
        assert!(
            ui.eval(
                "document.querySelector('h1[data-title]').textContent === 'Compare retention'
                   && !document.querySelector('[data-section=\"outcome\"] [data-check]')
                   && !document.querySelector('[data-section=\"outcome\"]').textContent.includes('_')
                   && !document.querySelector('[data-section=\"details\"]').open
                   && document.querySelector('[data-section=\"outcome\"]').nextElementSibling.dataset.section === 'preview'"
            ) == true
        );
        // An opened Details stays open over a render.
        ui.click("attempt-details");
        ui.wait("document.querySelector('[data-section=\"details\"]').open");
        ui.click("pref-lang");
        ui.wait("document.documentElement.lang === 'vi'");
        assert!(ui.eval("document.querySelector('[data-section=\"details\"]').open") == true);
        english(&ui);
        assert_eq!(ui.values("[data-check]", "check"), CHECKS);
        assert_eq!(ui.values("[data-check]", "checkStatus"), ["passed"; 5]);
        assert!(ui.eval("!document.querySelector('[data-decision]')") == true);

        let snapshot = show(sent, client, &run);
        let report = &snapshot["outcome"]["report"];
        let shown = |ui: &Ui| {
            let read = |field: &str| {
                ui.text(&format!(
                    "document.querySelector('[data-report-ref]').dataset.{field}"
                ))
            };
            (read("reportRef"), read("reportSha256"))
        };
        let wire = (
            report["ref_id"].as_str().unwrap().to_string(),
            report["sha256"].as_str().unwrap().to_string(),
        );
        assert_eq!(shown(&ui), wire);
        assert_focus_keeps_controls(&ui, "attempt-new");

        // Reload, direct entry and Back show the same attempt and report.
        page.reload();
        wait_state(&ui, "succeeded");
        assert_eq!(shown(&ui), wire);
        go(&ui, "#/home");
        ui.wait("document.querySelector('[data-empty=\"inbox\"]')");
        ui.eval("history.back()");
        ui.wait("document.querySelector('[data-report-ref]')");
        assert_eq!(shown(&ui), wire);
        assert_eq!(ui.text("location.hash"), format!("#/chat/{run}"));
        assert_eq!(sent.posts(), 1);
        for width in [720.0, 1024.0, 1180.0, 1280.0] {
            ui.fits(width);
        }

        // Both catalogs name every code, and an unknown one stays neutral.
        let catalog = page.settle(
            "Promise.all([import('./js/i18n.js'), import('./js/codes.js')]).then(([i18n, codes]) => {
               const keys = i18n.catalogKeys();
               const named = [...codes.REASONS.map((c) => 'reason.' + c), ...codes.CHECKS.map((c) => 'check.' + c)];
               return {
                 parity: JSON.stringify(keys.en.slice().sort()) === JSON.stringify(keys.vi.slice().sort()),
                 missing: named.filter((k) => !keys.en.includes(k)),
                 unknown: [codes.reasonText('brand_new'), codes.checkText('brand_new'),
                           codes.eventText({ type: 'brand_new' })] }; })",
        );
        assert_eq!(catalog["ok"]["parity"], true, "{catalog}");
        assert_eq!(catalog["ok"]["missing"], json!([]));
        assert_eq!(
            catalog["ok"]["unknown"],
            json!([
                "The runner reported a reason that this version does not know.",
                "A check this version does not know",
                "Update from the runner (brand_new)."
            ])
        );

        ui.click("pref-lang");
        ui.wait("document.documentElement.lang === 'vi'");
        assert_eq!(
            headline(&ui),
            "B\u{e1}o c\u{e1}o \u{111}\u{e3} ki\u{1ec3}m ch\u{1ee9}ng, \u{111}\u{1ea1}t 5/5 ph\u{e9}p ki\u{1ec3}m tra"
        );
        for width in [720.0, 1280.0] {
            ui.fits(width);
        }
    });
}

fn shared_decision(dir: &Path) {
    on_home(stage(dir), |page, client, sent, _| {
        let ui = Ui(page);
        let run = submit_one(&ui, "Compare with one note");
        let (decision, expires) = decision_of(sent, client, &run);
        let card = |ui: &Ui| {
            (
                ui.values("[data-decision]", "decision"),
                ui.values("[data-option]", "option"),
                ui.values("[data-expires]", "expires"),
            )
        };
        let expected = (
            vec![decision.clone()],
            vec!["new".to_string()],
            vec![expires.clone()],
        );
        assert_eq!(card(&ui), expected);
        ui.wait("document.querySelector('[data-section=\"progress\"] [data-run-state=\"waiting_for_input\"]')");
        let named = ui.text("document.querySelector('[data-option=\"new\"] .t').textContent");
        assert_eq!(named, "new.md");
        let folder = ui.text("document.querySelector('[data-folder]').textContent");
        assert!(folder.ends_with("T\u{e0}i li\u{1ec7}u"), "{folder}");
        assert_focus_keeps_controls(&ui, "decision-deny");
        badge(&ui, Some("1"));

        // The same decision in the Inbox.
        open_from_inbox(&ui, &run, &decision);
        ui.wait_focus("page-title");
        assert_eq!(card(&ui), expected);
        for width in [720.0, 1024.0, 1180.0, 1280.0] {
            ui.fits(width);
        }
        ui.click("pref-lang");
        ui.wait("document.documentElement.lang === 'vi'");
        ui.wait(
            "document.querySelector('[data-decision] h2').textContent.startsWith('Ch\u{1ecd}n')",
        );
        ui.fits(720.0);
        ui.click("pref-lang");
        ui.wait("document.documentElement.lang === 'en'");
        ui.fits(1280.0);

        // Answer in the Inbox: focus lands on the Inbox heading, Back returns to Chat.
        ui.click("option-new");
        ui.click("decision-answer");
        ui.wait("location.hash === '#/inbox'");
        ui.wait_focus("page-title");
        ui.wait("document.querySelector('[data-empty=\"decisions\"]')");
        badge(&ui, None);
        ui.eval("history.back()");
        ui.wait(&format!("location.hash === '#/chat/{run}'"));
        wait_state(&ui, "succeeded");
        assert!(ui.eval("!document.querySelector('[data-decision]')") == true);
        assert_eq!(headline(&ui), "Verified report, 5 of 5 checks passed");
        let runs = sent.runs(client);
        assert_eq!(runs.len(), 1, "no second attempt");
        assert_eq!(runs[0]["run_id"], run.as_str());
        assert_eq!(runs[0]["attempt_number"], 1);
        assert_eq!(sent.posts(), 1);

        // The answered link stays openable and offers the attempt.
        go(&ui, &format!("#/inbox/{run}/{decision}"));
        ui.wait(&format!(
            "document.querySelector('[data-closed=\"{decision}\"]')"
        ));
        ui.click("inbox-run");
        ui.wait(&format!("location.hash === '#/chat/{run}'"));

        // Answer in Chat: focus reaches the outcome heading. Chat in the sidebar opens the
        // active attempt.
        let second = submit_one(&ui, "Answer in Chat");
        go(&ui, "#/home");
        ready(&ui);
        ui.click("nav-chat");
        ui.wait(&format!("location.hash === '#/chat/{second}'"));
        wait_card(&ui);
        ui.click("option-new");
        ui.click("decision-answer");
        ui.wait_focus("outcome-title");
        assert_eq!(headline(&ui), "Verified report, 5 of 5 checks passed");
        assert!(
            ui.eval("!!document.querySelector('[data-section=\"progress\"] li[data-seq]')") == true
        );
        assert_eq!(sent.runs(client).len(), 2);

        // A first read of the note names replaces the card, so nothing can be pressed before it.
        wrap_bridge(
            page,
            "sourcesList",
            "(bridge.sourcesList = real,
              new Promise((resolve) => { window.__names = () => resolve(real(...args)); }))",
        );
        send_one(&ui, "Deny held");
        ui.wait("window.__names && document.querySelector('[data-k=\"decision-deny\"]')");
        assert!(ui.eval("document.querySelector('[data-k=\"decision-deny\"]').disabled") == true);
        ui.eval("window.__names()");
        wait_card(&ui);

        // A render while a control is pressed, by pointer or Space, would lose the click.
        for (down, up) in [
            (
                "new PointerEvent('pointerdown', { bubbles: true, button: 0, buttons: 1 })",
                "new PointerEvent('pointerup', { bubbles: true, button: 0 })",
            ),
            (
                "new KeyboardEvent('keydown', { bubbles: true, key: ' ' })",
                "new KeyboardEvent('keyup', { bubbles: true, key: ' ' })",
            ),
        ] {
            let kept = page.settle(&format!(
                "import('./js/render.js').then(async ({{ rerender }}) => {{
                   const e = document.querySelector('[data-k=\"decision-deny\"]');
                   e.dispatchEvent({down});
                   rerender();
                   const kept = e.isConnected;
                   e.dispatchEvent({up});
                   await new Promise((done) => setTimeout(done, 20));
                   return [kept, e.isConnected]; }})"
            ));
            assert_eq!(kept["ok"], json!([true, false]), "{kept}");
        }
        ui.click("decision-deny");
        ui.wait("!document.querySelector('[data-decision]')");

        // Deny settles before the answer returns: focus still reaches the outcome heading. Without
        // the watch, the read after the answer is the first to show the settled attempt.
        wrap_bridge(page, "watchOpen", "Promise.resolve()");
        submit_one(&ui, "Deny in Chat");
        ui.click("decision-deny");
        ui.wait_focus("outcome-title");
        assert_failed(&ui, "decision_denied");

        // Another profile takes over through Reconnect or Start, which update the view before
        // the attach event. A lost runner in between names no profile. Nothing of the old stays.
        submit_one(&ui, "Belongs to the old profile");
        // The new profile has not answered yet, so only the profile change can clear the screen.
        wrap_bridge(page, "runSummaryGet", "new Promise(() => {})");
        let switched = page.settle(
            "import('./js/state.js').then(({ store, setAttach, changed }) => {
               const old = store.attach;
               setAttach({ ...old, state: 'disconnected', g: null, profile_id: null });
               changed();
               setAttach({ ...old, g: old.g + 1,
                           profile_id: '00000000-0000-4000-8000-000000000001' });
               changed(); })",
        );
        assert!(switched.get("ok").is_some(), "{switched}");
        ui.wait(
            "!document.querySelector('[data-decision]')
               && !document.querySelector('.view').textContent.includes('old profile')",
        );

        // A read that began on the old profile does not write it back, and the new one is read.
        let projects = page.settle(
            "Promise.all([import('./js/state.js'), import('./js/bridge.js')])
               .then(async ([{ store, load, setAttach }, { bridge }]) => {
                 const real = bridge.projectsList;
                 let answer;
                 bridge.projectsList = () => {
                   bridge.projectsList = real;
                   return new Promise((resolve) => { answer = resolve; });
                 };
                 const reading = load();
                 setAttach({ ...store.attach, g: store.attach.g + 1,
                             profile_id: '00000000-0000-4000-8000-000000000002' });
                 answer({ data: { projects: [] } });
                 await reading;
                 return store.projects?.length ?? null; })",
        );
        assert!(projects["ok"].as_u64().is_some_and(|n| n > 0), "{projects}");
    });
}

fn deny(dir: &Path) {
    on_home(stage(dir), |page, client, sent, _| {
        let ui = Ui(page);
        // Leaving while the answer is in flight is respected.
        let left = submit_one(&ui, "Leave while answering");
        let (decision, _) = decision_of(sent, client, &left);
        open_from_inbox(&ui, &left, &decision);
        wrap_bridge(
            page,
            "decisionAnswer",
            "new Promise((resolve, reject) => {
               window.__answer = () => real(...args).then(resolve, reject); })",
        );
        ui.click("decision-deny");
        ui.wait("window.__answer");
        go(&ui, "#/settings/general");
        ui.wait("document.querySelector('[data-section=\"general\"]')");
        ui.eval("window.__answer()");
        badge(&ui, None);
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert_eq!(ui.text("location.hash"), "#/settings/general");
        page.reload();
        let first = submit_one(&ui, "Deny the first");
        let second = submit_one(&ui, "Deny the second");
        let (first_decision, _) = decision_of(sent, client, &first);
        let (second_decision, _) = decision_of(sent, client, &second);
        badge(&ui, Some("2"));
        open_from_inbox(&ui, &first, &first_decision);
        ui.click("decision-deny");
        // The next decision takes the panel and its heading takes focus.
        ui.wait(&format!(
            "location.hash === '#/inbox/{second}/{second_decision}'"
        ));
        ui.wait_focus("page-title");
        ui.wait(&format!(
            "document.activeElement.closest('[data-decision=\"{second_decision}\"]')"
        ));
        wait_card(&ui);
        badge(&ui, Some("1"));
        ui.click("decision-deny");
        ui.wait("location.hash === '#/inbox'");
        ui.wait_focus("page-title");
        ui.wait("document.querySelector('[data-empty=\"decisions\"]')");
        badge(&ui, None);
        for run in [&first, &second] {
            go(&ui, &format!("#/chat/{run}"));
            assert_failed(&ui, "decision_denied");
            assert_eq!(
                show(sent, client, run)["outcome"]["reason"],
                "decision_denied"
            );
        }
        assert_eq!(sent.runs(client).len(), 3);
    });
}

/// Hold the next answer in the page, let `before` change the run, then release it.
fn answer_late(page: &Page, before: impl FnOnce()) {
    let ui = Ui(page);
    wrap_bridge(
        page,
        "decisionAnswer",
        "new Promise((resolve, reject) => {
           window.__answer = () => real(...args).then(resolve, reject); })",
    );
    ui.click("option-new");
    ui.click("decision-answer");
    ui.wait("window.__answer");
    before();
    ui.eval("window.__answer()");
}

fn stale(dir: &Path) {
    on_home(stage(dir), |page, client, sent, _| {
        let ui = Ui(page);
        // Another window denies first.
        let run = submit_one(&ui, "Answered elsewhere");
        let (decision, _) = decision_of(sent, client, &run);
        answer_late(page, || {
            let deny = DecisionResponse::Deny {
                action: "deny".into(),
            };
            let ids = (
                Uuid::parse_str(&run).unwrap(),
                Uuid::parse_str(&decision).unwrap(),
            );
            sent.handle
                .block_on(client.decide(ids.0, ids.1, &deny))
                .unwrap();
        });
        ui.wait("document.querySelector('[data-decision-error=\"decision_conflict\"]')");
        assert_failed(&ui, "decision_denied");

        // Stopped while the card was open.
        page.reload();
        let run = submit_one(&ui, "Stopped elsewhere");
        answer_late(page, || {
            let id = Uuid::parse_str(&run).unwrap();
            sent.handle.block_on(client.stop_run(id)).unwrap();
        });
        ui.wait("document.querySelector('[data-decision-error=\"decision_closed\"]')");
        wait_state(&ui, "cancelled");
        ui.wait("document.querySelector('[data-reason=\"stop_requested\"]')");
        assert_eq!(headline(&ui), "Stopped");
        assert_eq!(sent.runs(client).len(), 2);
        assert_eq!(sent.posts(), 2);
    });
}

fn expired(dir: &Path) {
    let config = ExecutorConfig {
        decision_ttl: ChronoDuration::seconds(8),
        ..ExecutorConfig::default()
    };
    on_home(stage_with(dir, config), |page, client, sent, _| {
        let ui = Ui(page);
        let run = submit_one(&ui, "Let it expire");
        let (decision, _) = decision_of(sent, client, &run);
        assert!(ui.eval("!!document.querySelector('[data-countdown]').textContent") == true);
        assert_failed(&ui, "decision_expired");
        assert_eq!(
            show(sent, client, &run)["outcome"]["reason"],
            "decision_expired"
        );
        badge(&ui, None);
        go(&ui, &format!("#/inbox/{run}/{decision}"));
        ui.wait(&format!(
            "document.querySelector('[data-closed=\"{decision}\"]')"
        ));
        go(&ui, "#/inbox");
        ui.wait("document.querySelector('[data-empty=\"decisions\"]')");
        go(&ui, "#/home");
        ui.wait(&format!(
            "document.querySelector('[data-section=\"recent\"] [data-run=\"{run}\"]')
               ?.textContent.includes('The decision expired')"
        ));
    });
}

fn revoked(dir: &Path) {
    on_home(stage(dir), |page, client, sent, _| {
        let ui = Ui(page);
        let run = submit_one(&ui, "Revoked after the offer");
        let (decision, _) = decision_of(sent, client, &run);
        sent.handle
            .block_on(client.revoke_source("policies", "new"))
            .unwrap();
        // The answer is refused and the revoked note can no longer be chosen.
        ui.click("option-new");
        ui.click("decision-answer");
        ui.wait("document.querySelector('[data-decision-error=\"grant_revoked\"]')");
        ui.wait("document.querySelector('[data-option=\"new\"][data-available=\"false\"]')");
        ui.wait("document.querySelector('[data-hint=\"no-option\"]')");
        assert!(
            ui.eval(
                "document.querySelector('[data-k=\"decision-answer\"]').disabled
                   && !document.querySelector('[data-k=\"decision-deny\"]').disabled"
            ) == true
        );
        page.reload();
        ui.wait("document.querySelector('[data-option=\"new\"][data-available=\"false\"]')");
        open_from_inbox(&ui, &run, &decision);
        ui.wait("document.querySelector('[data-option=\"new\"][data-available=\"false\"]')");

        // Losing the submitted note hides the goal, the decision and the Inbox entry.
        sent.handle
            .block_on(client.revoke_source("policies", "old"))
            .unwrap();
        go(&ui, &format!("#/chat/{run}"));
        ui.wait("document.querySelector('[data-denied]')");
        assert!(
            ui.eval(
                "!document.querySelector('[data-decision]')
                   && !document.querySelector('.view').textContent.includes('Revoked after the offer')
                   && !!document.querySelector('[data-section=\"progress\"]')"
            ) == true
        );
        go(&ui, "#/inbox");
        ui.wait("document.querySelector('[data-empty=\"decisions\"]')");
        badge(&ui, None);
    });
}
