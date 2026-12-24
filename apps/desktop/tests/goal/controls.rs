//! Stop, explicit Retry and reconnect (J3 and J5). Attempts, lineage and request counts are read
//! from the runner, through the client that `apollo stop`, `apollo retry` and `apollo list` use.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use apollo_client::connect::ApiClient;
use apollo_core::comparison::StagedComparison;
use apollo_desktop::attach::try_attach;
use apollo_desktop::{shell, Bridge};
use apollo_service::api::MutationFaultKind;
use apollo_service::bootstrap::{start_service_with_metrics, ListenerMetrics};
use apollo_service::executor::{ExecutionHooks, ExecutorConfig};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::decisions::{go, headline, open_from_inbox, show, submit_one, wait_card, wait_state};
use crate::page::{attach, with_bridge, Page, Scenario};
use crate::scenarios::{
    attempt_shown, on_home, ready, stage, stage_faulting, stage_with, type_goal, wrap_bridge, Sent,
};
use crate::ui::{english, Ui};

pub const ALL: &[Scenario] = &[
    (
        "controls_stop_then_retry_keeps_both_attempts",
        stop_then_retry,
    ),
    (
        "controls_stop_shows_stopped_only_after_the_runner",
        held_stop,
    ),
    ("controls_unconfirmed_stop_waits_for_the_owner", lost_stop),
    (
        "controls_unconfirmed_retry_waits_for_send_again",
        lost_retry,
    ),
    ("controls_retry_refusals_link_the_right_attempt", refusals),
    ("controls_unresolved_effect_blocks_retry", unresolved),
    ("controls_reconnect_reads_and_never_repeats", reconnect),
    (
        "controls_killed_runner_while_running_never_resubmits",
        killed,
    ),
];

/// Names the profile that a child of this binary serves until it is killed.
const RUNNER_ROOT: &str = "APOLLO_FIXTURE_RUNNER_ROOT";

/// Keeps the attempt `running` for as long as the process lives.
struct Stuck;

impl ExecutionHooks for Stuck {
    fn before_compare(&self, _run_id: Uuid) {
        loop {
            std::thread::park();
        }
    }
}

/// In the runner child: serve the fixture profile until the process is killed.
pub fn serve_fixture_runner() {
    let Some(root) = std::env::var_os(RUNNER_ROOT) else {
        return;
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let metrics = ListenerMetrics {
        executor_config: ExecutorConfig {
            hooks: Some(Arc::new(Stuck)),
            ..ExecutorConfig::default()
        },
        ..Default::default()
    };
    let service = runtime
        .block_on(start_service_with_metrics(Path::new(&root), metrics))
        .unwrap();
    crate::common::choose_default_workspace(&service);
    let _service = service;
    loop {
        std::thread::park();
    }
}

/// The runner child, which only this handle kills.
struct Runner(Child);

impl Runner {
    fn start(root: &Path) -> Self {
        let mut command = Command::new(std::env::current_exe().unwrap());
        let child = command.env(RUNNER_ROOT, root).stdout(Stdio::null()).spawn();
        Self(child.unwrap())
    }

    fn kill(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        self.kill();
    }
}

/// J5 with the attempt `running`: its runner process is killed and a new one serves the profile.
fn killed(dir: &Path) {
    let stage = stage(dir);
    let sent = stage.sent();
    let restart = stage.restart_metrics();
    let root: PathBuf = stage.root.clone();
    let runtime = stage.runtime;
    runtime.block_on(stage.service.shutdown()).unwrap();
    let mut runner = Runner::start(&root);
    let deadline = Instant::now() + Duration::from_secs(30);
    let generation = loop {
        if let Some(generation) = runtime.block_on(try_attach(&root)).generation {
            break generation;
        }
        assert!(
            Instant::now() < deadline,
            "the fixture runner did not start"
        );
        std::thread::sleep(Duration::from_millis(100));
    };
    let restarted = Arc::new(Mutex::new(None));
    let keep = restarted.clone();
    with_bridge(
        &root.clone(),
        shell::context(),
        Bridge::new(generation),
        move |page: Page| {
            let ui = Ui(&page);
            ready(&ui);
            english(&ui);
            let run = send_both(&ui, "Killed while running");
            wait_state(&ui, "running");
            let lines = ui.values("[data-seq]", "seq");

            runner.kill();
            ui.wait("document.querySelector('[data-connection=\"disconnected\"]')");
            wait_state(&ui, "running");
            assert!(text(&ui, "[data-connection]").contains("had not finished"));
            ui.wait("document.querySelector('[data-k=\"stop\"]').disabled");
            assert_eq!(ui.values("[data-seq]", "seq"), lines);
            go(&ui, "#/chat");
            ui.wait("document.querySelector('[data-k=\"goal\"]')");
            type_goal(&ui, "Not sent while disconnected");
            ui.wait("document.querySelector('[data-k=\"send\"]').disabled");

            let service = sent
                .handle
                .block_on(start_service_with_metrics(&root, restart))
                .unwrap();
            *keep.lock().unwrap() = Some(service);
            ui.wait("!document.querySelector('[data-k=\"send\"]').disabled");
            go(&ui, &format!("#/chat/{run}"));
            wait_state(&ui, "interrupted");
            ui.wait("!document.querySelector('[data-connection]')");
            // The state can show before the event line that records the interruption.
            ui.wait(&format!(
                "document.querySelectorAll('[data-seq]').length > {}",
                lines.len()
            ));
            let seen = ui.values("[data-seq]", "seq");
            assert!(seen.len() > lines.len(), "{seen:?}");
            assert_eq!(seen[..lines.len()], lines[..]);
            assert_eq!(attempt_shown(&ui).0, run);
            std::thread::sleep(QUIET);
            // The restarted runner got no submit, Stop or Retry, and holds the one attempt.
            assert_eq!((sent.posts(), sent.stops(), sent.retries()), (0, 0, 0));
            assert_eq!(sent.runs(&attach_now(&sent, &root)).len(), 1);
            assert_eq!(page.ok("intent_list", json!({})), json!([]));
        },
    );
    let service = restarted.lock().unwrap().take().unwrap();
    runtime.block_on(service.shutdown()).unwrap();
}

/// Long enough for an automatic resend to show up.
const QUIET: Duration = Duration::from_millis(1200);

fn id(run: &str) -> Uuid {
    Uuid::parse_str(run).unwrap()
}

fn absent(ui: &Ui, selector: &str) -> bool {
    ui.eval(&format!("!document.querySelector('{selector}')")) == true
}

fn text(ui: &Ui, selector: &str) -> String {
    ui.text(&format!("document.querySelector('{selector}').textContent"))
}

/// Stop the attempt on screen and wait for the runner's terminal answer.
fn stop_here(ui: &Ui) {
    ui.click("stop");
    wait_state(ui, "cancelled");
}

/// Open the effect statement of Retry.
fn ask_retry(ui: &Ui) {
    ui.wait("document.querySelector('[data-k=\"retry\"]:not([disabled])')");
    ui.click("retry");
    ui.wait("document.querySelector('[role=\"dialog\"]')");
}

/// The run that replaced `previous` on the Chat route.
fn moved_from(ui: &Ui, previous: &str) -> String {
    ui.wait(&format!("location.hash !== '#/chat/{previous}'"));
    ui.wait(&format!(
        "document.querySelector('[data-attempt]:not([data-attempt=\"{previous}\"])')"
    ));
    attempt_shown(ui).0
}

fn stop_then_retry(dir: &Path) {
    on_home(stage(dir), |page, client, sent, _| {
        let ui = Ui(page);
        let first = submit_one(&ui, "Stop me");
        assert!(absent(&ui, "[data-section=\"retry\"]"));
        stop_here(&ui);
        ui.wait_focus("state-chip");
        ui.wait("document.querySelector('[data-reason=\"stop_requested\"]')");
        assert_eq!(headline(&ui), "Stopped");
        assert!(absent(&ui, "[data-k=\"stop\"]"));
        assert!(absent(&ui, "[data-report-ref]"));
        assert!(absent(&ui, "[data-decision]"));
        assert_eq!((sent.stops(), sent.retries()), (1, 0));
        assert_eq!(show(sent, client, &first)["state"], "cancelled");

        // The effect is stated first, and Cancel sends nothing.
        ask_retry(&ui);
        let effect = text(&ui, "#dialog-body");
        assert!(
            effect.contains("Starts attempt 2 with the same goal"),
            "{effect}"
        );
        assert!(
            effect.contains("Attempt 1 and its evidence are kept"),
            "{effect}"
        );
        ui.wait_focus("dialog-cancel");
        ui.click("dialog-cancel");
        ui.wait_focus("retry");
        assert_eq!(sent.retries(), 0);

        ui.click("pref-lang");
        ui.wait("document.documentElement.lang === 'vi'");
        assert_eq!(text(&ui, "[data-k=\"retry\"]"), "Ch\u{1ea1}y l\u{1ea1}i");
        ask_retry(&ui);
        let effect = text(&ui, "#dialog-body");
        assert!(effect.contains("l\u{1ea7}n th\u{1eed} 2"), "{effect}");
        ui.fits(720.0);
        ui.click("dialog-cancel");
        ui.click("pref-lang");
        ui.wait("document.documentElement.lang === 'en'");
        ui.fits(1280.0);
        assert_eq!(sent.retries(), 0);

        ask_retry(&ui);
        ui.click("dialog-retry");
        let second = moved_from(&ui, &first);
        ui.wait_focus("page-title");
        wait_card(&ui);
        assert_eq!((sent.posts(), sent.retries()), (1, 1));
        assert_eq!(page.ok("intent_list", json!({})), json!([]));
        let runs = sent.runs(client);
        assert_eq!(runs.len(), 2);
        let newer = show(sent, client, &second);
        assert_eq!(newer["parent_run_id"], first.as_str());
        assert_eq!(newer["attempt_number"], 2);
        assert_eq!(newer["task_id"], show(sent, client, &first)["task_id"]);

        // The older attempt keeps its exact link and points at the newer one.
        go(&ui, &format!("#/chat/{first}"));
        ui.wait("document.querySelector('[data-retry-blocked=\"stale_attempt\"]')");
        wait_state(&ui, "cancelled");
        assert!(absent(&ui, "[data-k=\"retry\"]"));
        ui.click("retry-latest");
        ui.wait(&format!("location.hash === '#/chat/{second}'"));

        // A succeeded attempt offers neither control.
        wait_card(&ui);
        ui.click("option-new");
        ui.click("decision-answer");
        wait_state(&ui, "succeeded");
        assert!(absent(&ui, "[data-k=\"stop\"]"));
        assert!(absent(&ui, "[data-section=\"retry\"]"));
        assert_eq!((sent.stops(), sent.retries()), (1, 1));
    });
}

/// Holds verification until the test lets it go.
struct Held(Mutex<Receiver<()>>);

impl ExecutionHooks for Held {
    fn before_verify(&self, _run_id: Uuid, _staged: &mut StagedComparison) {
        // A dropped sender releases every later attempt.
        let _ = self.0.lock().unwrap().recv_timeout(Duration::from_secs(60));
    }
}

fn held() -> (ExecutorConfig, Sender<()>) {
    let (release, wait) = channel();
    let config = ExecutorConfig {
        hooks: Some(Arc::new(Held(Mutex::new(wait)))),
        ..ExecutorConfig::default()
    };
    (config, release)
}

/// Send both preselected notes, which needs no decision.
fn send_both(ui: &Ui, goal: &str) -> String {
    go(ui, "#/home");
    ready(ui);
    ui.eval(
        "['new', 'old'].forEach((id) => { const e = document.querySelector(`[data-k=\"source-${id}\"]`);
           if (!e.checked) e.click(); })",
    );
    type_goal(ui, goal);
    ui.click("send");
    attempt_shown(ui).0
}

fn held_stop(dir: &Path) {
    let (config, release) = held();
    on_home(stage_with(dir, config), move |page, client, sent, _| {
        let ui = Ui(page);
        let run = send_both(&ui, "Held in verification");
        wait_state(&ui, "verifying");
        ui.click("stop");
        // Recorded, not yet settled.
        wait_state(&ui, "stopping");
        ui.wait_focus("state-chip");
        assert!(absent(&ui, "[data-k=\"stop\"]"));
        assert!(absent(&ui, "[data-section=\"outcome\"]"));
        release.send(()).unwrap();
        wait_state(&ui, "cancelled");
        assert!(absent(&ui, "[data-report-ref]"));
        assert_eq!(show(sent, client, &run)["state"], "cancelled");

        // Stop from the Running row on Home.
        let run = send_both(&ui, "Stopped from Home");
        go(&ui, "#/home");
        ui.wait(&format!(
            "document.querySelector('[data-k=\"stop-{run}\"]:not([disabled])')"
        ));
        ui.fits(720.0);
        ui.fits(1280.0);
        ui.click(&format!("stop-{run}"));
        ui.wait(&format!(
            "!document.querySelector('[data-k=\"stop-{run}\"]')"
        ));
        ui.wait_focus(&format!("run-{run}"));
        release.send(()).unwrap();
        ui.wait(&format!(
            "document.querySelector('[data-section=\"recent\"] [data-run=\"{run}\"] [data-run-state=\"cancelled\"]')"
        ));

        // Stop beside a pending decision in the Inbox.
        let run = submit_one(&ui, "Stopped from the Inbox");
        let decision = show(sent, client, &run)["decision"]["decision_id"]
            .as_str()
            .unwrap()
            .to_string();
        open_from_inbox(&ui, &run, &decision);
        ui.click("stop");
        ui.wait("document.querySelector('[data-closed]') && document.querySelector('[data-run-state=\"cancelled\"]')");
        ui.wait_focus("state-chip");
        assert_eq!(sent.stops(), 3);
        assert_eq!(sent.retries(), 0);
    });
}

fn lost_stop(dir: &Path) {
    let stage = stage_faulting(
        dir,
        MutationFaultKind::DropBeforeAdmit,
        ExecutorConfig::default(),
    );
    on_home(stage, |page, client, sent, fault| {
        let ui = Ui(page);
        let run = submit_one(&ui, "Lose the Stop");
        fault.arm();
        ui.click("stop");
        ui.wait("document.querySelector('[data-stop-error]')");
        // Nothing is shown as stopped, and nothing is resent, also after Reconnect.
        wait_state(&ui, "waiting_for_input");
        ui.click("banner-reconnect");
        ui.wait("document.querySelector('[data-k=\"stop\"]:not([disabled])')");
        std::thread::sleep(QUIET);
        assert_eq!(sent.stops(), 1);
        assert_eq!(show(sent, client, &run)["state"], "waiting_for_input");
        stop_here(&ui);
        assert!(absent(&ui, "[data-stop-error]"));
        assert_eq!(sent.stops(), 2);
    });
}

fn lost_retry(dir: &Path) {
    on_home(stage(dir), |page, client, sent, fault| {
        let ui = Ui(page);
        let first = submit_one(&ui, "Lose the Retry");
        stop_here(&ui);
        ask_retry(&ui);
        fault.arm();
        ui.click("dialog-retry");
        ui.wait("document.querySelector('[data-retry-intent=\"unknown\"]')");
        ui.wait_focus("retry-again");
        assert_eq!(ui.text("location.hash"), format!("#/chat/{first}"));
        assert!(
            absent(&ui, "[data-k=\"retry\"]"),
            "a new key is not offered"
        );

        // Neither waiting nor a reload repeats it.
        page.reload();
        ui.wait("document.querySelector('[data-retry-intent=\"unknown\"]')");
        std::thread::sleep(QUIET);
        assert_eq!(sent.retries(), 1);
        assert_eq!(sent.runs(client).len(), 2, "the lost Retry did commit");
        ui.click("retry-discard");
        ui.wait_focus("dialog-keep");
        ui.click("dialog-keep");
        ui.wait_focus("retry-discard");

        ui.click("retry-again");
        let second = moved_from(&ui, &first);
        ui.wait("document.querySelector('[data-replayed]')");
        assert_eq!(show(sent, client, &second)["parent_run_id"], first.as_str());
        assert_eq!(sent.retries(), 2);
        assert_eq!(sent.runs(client).len(), 2, "one new attempt");
        assert_eq!(page.ok("intent_list", json!({})), json!([]));

        // The receipt is consumed once: the older attempt opens and stays.
        go(&ui, &format!("#/chat/{first}"));
        ui.wait("document.querySelector('[data-retry-blocked=\"stale_attempt\"]')");
        std::thread::sleep(QUIET);
        assert_eq!(ui.text("location.hash"), format!("#/chat/{first}"));
    });
}

fn refused(ui: &Ui, code: &str) {
    ui.wait(&format!(
        "document.querySelector('[data-retry-error=\"{code}\"]')"
    ));
    ui.wait_focus("retry-notice");
}

fn refusals(dir: &Path) {
    on_home(stage(dir), |page, client, sent, _| {
        let ui = Ui(page);
        // Another window retries while the effect is being read.
        let first = submit_one(&ui, "Retried elsewhere");
        stop_here(&ui);
        ask_retry(&ui);
        let newer = sent
            .handle
            .block_on(client.retry_run(id(&first), "test:elsewhere"))
            .unwrap()
            .data;
        ui.click("dialog-retry");
        refused(&ui, "stale_attempt");
        ui.wait(&format!(
            "document.querySelector('[data-k=\"retry-latest\"][href=\"#/chat/{}\"]')",
            newer.run_id
        ));
        assert!(absent(&ui, "[data-k=\"retry\"]"));
        assert_eq!(sent.retries(), 2);
        assert_eq!(sent.runs(client).len(), 2);

        // The runner's refusals that a current screen cannot provoke, as the bridge reports them.
        let run = submit_one(&ui, "Refused by the runner");
        stop_here(&ui);
        for code in [
            "run_already_active",
            "reconciliation_required",
            "already_terminal",
        ] {
            page.reload();
            wrap_bridge(
                page,
                "intentSend",
                &format!(
                    "bridge.intentDiscard(args[0]).then(() => ({{ g: 1, intent_id: args[0],
                       state: 'rejected', error: {{ code: '{code}', message: '',
                       disposition: 'rejected', details: null }} }}))"
                ),
            );
            ask_retry(&ui);
            ui.click("dialog-retry");
            refused(&ui, code);
        }
        assert_eq!(sent.retries(), 2, "nothing reached the runner");

        // Revoked while the effect is being read.
        page.reload();
        ask_retry(&ui);
        sent.handle
            .block_on(client.revoke_source("policies", "old"))
            .unwrap();
        ui.click("dialog-retry");
        refused(&ui, "grant_revoked");
        assert!(absent(&ui, "[data-k=\"retry\"]"));
        assert_eq!(
            ui.eval("document.querySelectorAll('[data-section=\"retry\"] .notice').length"),
            1
        );
        assert_eq!(sent.retries(), 3);

        // Read again, the attempt says why before anything is pressed.
        page.reload();
        ui.wait("document.querySelector('[data-retry-blocked=\"grant_revoked\"]')");
        assert!(absent(&ui, "[data-k=\"retry\"]"));
        assert_eq!(show(sent, client, &run)["state"], "cancelled");
        assert_eq!(sent.runs(client).len(), 3);
    });
}

/// Puts an unowned file where the report would go, so the effect cannot be proved.
struct Occupied;

impl ExecutionHooks for Occupied {
    fn before_publish(&self, _run_id: Uuid, target: &Path) {
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(target, b"# Unowned\n").unwrap();
    }
}

fn unresolved(dir: &Path) {
    let config = ExecutorConfig {
        hooks: Some(Arc::new(Occupied)),
        ..ExecutorConfig::default()
    };
    on_home(stage_with(dir, config), |page, client, sent, _| {
        let ui = Ui(page);
        let run = send_both(&ui, "Unresolved effect");
        wait_state(&ui, "interrupted");
        ui.wait("document.querySelector('[data-retry-blocked=\"reconciliation_required\"]')");
        assert!(absent(&ui, "[data-k=\"retry\"]"));
        assert!(absent(&ui, "[data-k=\"stop\"]"));
        assert!(absent(&ui, "[data-report-ref]"));
        let shown = show(sent, client, &run);
        assert_eq!(
            shown["outcome"]["reconciliation_required"],
            Value::Bool(true)
        );
        assert_eq!(sent.retries(), 0);
    });
}

fn reconnect(dir: &Path) {
    let stage = stage(dir);
    let sent = stage.sent();
    let restart = stage.restart_metrics();
    let root: PathBuf = stage.root.clone();
    let fault = stage.fault_handle();
    let runtime = stage.runtime;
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
            let first = submit_one(&ui, "Survive the restart");
            stop_here(&ui);
            ask_retry(&ui);
            fault.arm();
            ui.click("dialog-retry");
            ui.wait("document.querySelector('[data-retry-intent=\"unknown\"]')");
            let waiting = submit_one(&ui, "Waiting through the restart");
            let lines = ui.values("[data-seq]", "seq");

            // The runner goes away with the attempt on screen.
            let service = held.lock().unwrap().take().unwrap();
            sent.handle.block_on(service.shutdown()).unwrap();
            ui.wait("document.querySelector('[data-connection=\"disconnected\"]')");
            wait_state(&ui, "waiting_for_input");
            assert!(text(&ui, "[data-connection]").contains("had not finished"));
            ui.wait("document.querySelector('[data-k=\"stop\"]').disabled");
            assert_eq!(ui.values("[data-seq]", "seq"), lines);
            // Until the runner's cursor is reached, the screen says so.
            wrap_bridge(
                &page,
                "runGet",
                "real(...args).then((read) => {
                   read.data.cursor_seq += 1; return read; })",
            );

            let service = sent
                .handle
                .block_on(start_service_with_metrics(&root, restart))
                .unwrap();
            *held.lock().unwrap() = Some(service);
            ui.wait("document.querySelector('[data-connection=\"recovering\"]')");
            ui.wait("document.querySelector('[data-k=\"stop\"]:not([disabled])')");
            std::thread::sleep(QUIET);
            assert_eq!((sent.posts(), sent.stops(), sent.retries()), (2, 1, 1));

            // The watch resumes after its cursor, and the next events arrive once each.
            let fresh = attach_now(&sent, &root);
            sent.handle.block_on(fresh.stop_run(id(&waiting))).unwrap();
            wait_state(&ui, "cancelled");
            ui.wait("!document.querySelector('[data-connection]')");
            let mut seen = ui.values("[data-seq]", "seq");
            assert!(seen.len() > lines.len(), "{seen:?}");
            let total = seen.len();
            seen.dedup();
            assert_eq!(seen.len(), total);

            // The uncertain Retry is still the owner's to repeat, with the same key.
            go(&ui, &format!("#/chat/{first}"));
            ui.wait("document.querySelector('[data-retry-intent=\"unknown\"]')");
            assert_eq!(sent.retries(), 1);
            ui.click("retry-again");
            let second = moved_from(&ui, &first);
            ui.wait("document.querySelector('[data-replayed]')");
            assert_eq!(
                show(&sent, &attach_now(&sent, &root), &second)["parent_run_id"],
                first.as_str()
            );
            assert_eq!(sent.retries(), 2);
            assert_eq!(sent.runs(&attach_now(&sent, &root)).len(), 3);
        },
    );
    let service = runner.lock().unwrap().take().unwrap();
    runtime.block_on(service.shutdown()).unwrap();
}

/// A client of the runner that serves `root` now.
fn attach_now(sent: &Sent, root: &Path) -> ApiClient {
    sent.handle.block_on(attach(root)).client
}
