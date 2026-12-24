use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use apollo_client::connect::ApiClient;
use apollo_core::wire::{RegisterProject, RegisterSource};
use apollo_desktop::{shell, Bridge};
use apollo_service::api::{FixtureHooks, MutationFaultControl, MutationFaultKind};
use apollo_service::bootstrap::{start_service_with_metrics, ListenerMetrics, RunningService};
use apollo_service::executor::ExecutorConfig;
use serde_json::{json, Value};
use tokio::runtime::Runtime;

use crate::page::{attach, with_bridge, Page, Scenario};
use crate::ui::{english, Ui};

pub const ALL: &[Scenario] = &[
    ("goal_send_once_opens_the_exact_attempt", send_once),
    (
        "goal_plain_request_is_a_report_not_a_comparison",
        plain_request,
    ),
    (
        "goal_comparison_shows_and_swaps_its_direction",
        comparison_direction,
    ),
    ("goal_draft_survives_reload_and_composition", draft),
    ("goal_lost_response_waits_for_send_again", lost_response),
    ("goal_refusals_keep_the_draft", refusals),
    ("goal_receipt_handoff_survives_reload", receipt_handoff),
];

/// Long enough for an automatic resend to show up.
const QUIET: Duration = Duration::from_millis(1200);
const GOAL: &str = "  So s\u{e1}nh th\u{1edd}i h\u{1ea1}n l\u{1b0}u tr\u{1eef}  ";

pub(crate) struct Stage {
    pub(crate) runtime: Runtime,
    pub(crate) root: PathBuf,
    pub(crate) service: RunningService,
    pub(crate) client: ApiClient,
    posts: Arc<AtomicUsize>,
    stops: Arc<AtomicUsize>,
    retries: Arc<AtomicUsize>,
    fault: Arc<MutationFaultControl>,
}

impl Stage {
    pub(crate) fn sent(&self) -> Sent {
        Sent {
            posts: self.posts.clone(),
            stops: self.stops.clone(),
            retries: self.retries.clone(),
            handle: self.runtime.handle().clone(),
        }
    }

    pub(crate) fn fault_handle(&self) -> Arc<MutationFaultControl> {
        self.fault.clone()
    }

    /// What a restarted runner of this stage needs, so that its requests keep being counted.
    pub(crate) fn restart_metrics(&self) -> ListenerMetrics {
        self.restart_metrics_with(ExecutorConfig::default())
    }

    /// As `restart_metrics`, for a runner with its own executor, such as fixture step adapters.
    pub(crate) fn restart_metrics_with(&self, executor_config: ExecutorConfig) -> ListenerMetrics {
        metrics(
            &self.posts,
            &self.stops,
            &self.retries,
            &self.fault,
            executor_config,
        )
    }
}

fn metrics(
    posts: &Arc<AtomicUsize>,
    stops: &Arc<AtomicUsize>,
    retries: &Arc<AtomicUsize>,
    fault: &Arc<MutationFaultControl>,
    executor_config: ExecutorConfig,
) -> ListenerMetrics {
    ListenerMetrics {
        executor_config,
        fixture_hooks: FixtureHooks {
            post_tasks_counter: Some(posts.clone()),
            post_stop_counter: Some(stops.clone()),
            post_retry_counter: Some(retries.clone()),
            mutation_fault: Some(fault.clone()),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// A real runner with one project holding the notes `old` and `new`. It lists them by ID.
pub(crate) fn stage(dir: &Path) -> Stage {
    stage_with(dir, ExecutorConfig::default())
}

pub(crate) fn stage_with(dir: &Path, executor_config: ExecutorConfig) -> Stage {
    stage_faulting(dir, MutationFaultKind::DropAfterCommit, executor_config)
}

/// `kind` is where an armed fault loses the answer to a mutation.
pub(crate) fn stage_faulting(
    dir: &Path,
    kind: MutationFaultKind,
    executor_config: ExecutorConfig,
) -> Stage {
    let scope = dir.join("T\u{e0}i li\u{1ec7}u");
    std::fs::create_dir(&scope).unwrap();
    std::fs::write(scope.join("old.md"), "# Policy v1\n\nRetention: 30 days\n").unwrap();
    std::fs::write(scope.join("new.md"), "# Policy v2\n\nRetention: 90 days\n").unwrap();
    let posts = Arc::new(AtomicUsize::new(0));
    let fault = Arc::new(MutationFaultControl::new(kind));
    fault.disarm();
    let stops = Arc::new(AtomicUsize::new(0));
    let retries = Arc::new(AtomicUsize::new(0));
    let metrics = metrics(&posts, &stops, &retries, &fault, executor_config);
    let runtime = Runtime::new().unwrap();
    let root = dir.join("data");
    let service = runtime
        .block_on(start_service_with_metrics(&root, metrics))
        .unwrap();
    crate::common::choose_default_workspace(&service);
    let client = runtime.block_on(async {
        let client = attach(&root).await.client;
        let project = RegisterProject {
            project_id: "policies".into(),
            scope_root: scope.to_str().unwrap().into(),
            grant_read: true,
        };
        client.register_project("test:p", &project).await.unwrap();
        for name in ["old", "new"] {
            let source = RegisterSource {
                source_id: name.into(),
                path: scope.join(format!("{name}.md")).to_str().unwrap().into(),
                grant_read: true,
            };
            let key = format!("test:{name}");
            let sent = client.register_source("policies", &key, &source).await;
            sent.unwrap();
        }
        client
    });
    Stage {
        runtime,
        root,
        service,
        client,
        posts,
        stops,
        retries,
        fault,
    }
}

/// Open the production window on Home in English and run `scenario`.
pub(crate) fn on_home(
    stage: Stage,
    scenario: impl FnOnce(&Page, &ApiClient, &Sent, &MutationFaultControl) + Send + 'static,
) {
    let sent = stage.sent();
    let Stage {
        runtime,
        root,
        service,
        client,
        fault,
        ..
    } = stage;
    let generation = runtime.block_on(attach(&root));
    let discovery = generation.client.discovery();
    with_bridge(
        &root,
        shell::context(),
        Bridge::new(generation),
        move |page| {
            let ui = Ui(&page);
            ready(&ui);
            english(&ui);
            scenario(&page, &client, &sent, &fault);
            page.assert_no_secret(&discovery);
        },
    );
    runtime.block_on(service.shutdown()).unwrap();
}

/// What the runner received and holds.
pub(crate) struct Sent {
    posts: Arc<AtomicUsize>,
    stops: Arc<AtomicUsize>,
    retries: Arc<AtomicUsize>,
    pub(crate) handle: tokio::runtime::Handle,
}

impl Sent {
    pub(crate) fn posts(&self) -> usize {
        self.posts.load(Ordering::SeqCst)
    }

    pub(crate) fn stops(&self) -> usize {
        self.stops.load(Ordering::SeqCst)
    }

    pub(crate) fn retries(&self) -> usize {
        self.retries.load(Ordering::SeqCst)
    }

    /// Every attempt, as `apollo list` reads it.
    pub(crate) fn runs(&self, client: &ApiClient) -> Vec<Value> {
        let page = self.handle.block_on(client.list_run_summaries(""));
        let mut page = serde_json::to_value(page.unwrap().data).unwrap();
        serde_json::from_value(page["items"].take()).unwrap()
    }
}

/// Home is up with its notes and the Send state settled.
pub(crate) fn ready(ui: &Ui) {
    ui.wait("location.hash === '#/home' && document.querySelector('[data-k=\"goal\"]')");
    ui.wait("document.querySelector('[data-source]')");
}

/// Choose Compare notes when the runner also offers reviewed reports. A plain request is a
/// reviewed report there (PLAN WF1.2b), so a comparison scene asks for one explicitly, as the
/// owner would.
pub(crate) fn choose_comparison(ui: &Ui) {
    ui.eval(
        "(() => { const b = document.querySelector('[data-k=\"workflow-comparison\"]');
           if (b && b.getAttribute('aria-pressed') !== 'true') b.click(); })()",
    );
    ui.wait(
        "!document.querySelector('[data-k=\"workflow-comparison\"]')
           || document.querySelector('[data-k=\"workflow-comparison\"]').getAttribute('aria-pressed') === 'true'",
    );
}

/// Type a comparison goal: Compare notes is chosen first where reports are offered.
pub(crate) fn type_goal(ui: &Ui, text: &str) {
    choose_comparison(ui);
    type_goal_only(ui, text);
}

/// Type the goal without changing what Apollo does with it.
pub(crate) fn type_goal_only(ui: &Ui, text: &str) {
    ui.eval(&format!(
        "(() => {{ const e = document.querySelector('[data-k=\"goal\"]');
           e.focus(); e.value = {}; e.dispatchEvent(new Event('input', {{ bubbles: true }})); }})()",
        json!(text)
    ));
}

/// Press Enter in the goal field. Returns whether the field took the key.
fn enter(ui: &Ui, extra: &str) -> bool {
    ui.eval(&format!(
        "!document.querySelector('[data-k=\"goal\"]').dispatchEvent(new KeyboardEvent('keydown',
           {{ key: 'Enter', bubbles: true, cancelable: true{extra} }}))"
    )) == true
}

fn goal_value(ui: &Ui) -> String {
    ui.text("document.querySelector('[data-k=\"goal\"]').value")
}

fn disabled(ui: &Ui, key: &str) -> bool {
    ui.eval(&format!(
        "document.querySelector('[data-k=\"{key}\"]').disabled"
    )) == true
}

/// The notes by send position.
fn positions(ui: &Ui) -> Vec<String> {
    let script = "[...document.querySelectorAll('[data-source][data-position]')]
        .sort((a, b) => a.dataset.position - b.dataset.position).map((e) => e.dataset.source)";
    serde_json::from_value(ui.eval(script)).unwrap()
}

pub(crate) fn attempt_shown(ui: &Ui) -> (String, String) {
    ui.wait("document.querySelector('[data-attempt] [data-run-id]')");
    let run = ui.text("document.querySelector('[data-run-id]').textContent");
    let task = ui.text("document.querySelector('[data-task-id]').textContent");
    assert_eq!(ui.text("location.hash"), format!("#/chat/{run}"));
    (run, task)
}

/// WF1.2b: on a runner that offers reviewed reports, a plain request is a report. Without a
/// configured profile nothing is sent, the request is kept and the composer says what is missing.
fn plain_request(dir: &Path) {
    on_home(stage(dir), |page, client, sent, _| {
        let ui = Ui(page);
        ui.wait("document.querySelector('[data-k=\"workflow-reviewed_report\"]')");
        assert_eq!(
            ui.text("document.querySelector('[data-k=\"workflow-reviewed_report\"]').getAttribute('aria-pressed')"),
            "true",
            "a plain request is a reviewed report"
        );
        type_goal_only(&ui, "Write to the vendor about the new prices");
        ui.wait("document.querySelector('[data-report=\"empty\"], [data-report=\"few\"]')");
        assert!(disabled(&ui, "send"), "no profile can write it yet");
        // Enter belongs to the composer, and sends nothing either.
        enter(&ui, "");
        assert_eq!(sent.posts(), 0);
        assert!(sent.runs(client).is_empty(), "no comparison ran instead");
        assert_eq!(goal_value(&ui), "Write to the vendor about the new prices");
        // The report name comes from the request until the owner types one.
        assert_eq!(
            ui.text("document.querySelector('[data-k=\"report-path\"]').placeholder"),
            "write-to-the-vendor-about-the-new-prices.md"
        );
        assert!(ui.eval("!document.querySelector('[data-direction]')") == true);
    });
}

/// WF1.2b: Compare notes names Before and After, Swap turns them around, and the attempt reads
/// the notes in the order shown.
fn comparison_direction(dir: &Path) {
    on_home(stage(dir), |page, client, sent, _| {
        let ui = Ui(page);
        choose_comparison(&ui);
        ui.wait("document.querySelector('[data-direction]')");
        assert_eq!(positions(&ui), ["new", "old"]);
        assert_eq!(
            ui.text("document.querySelector('[data-before]').dataset.before"),
            "new"
        );
        assert_eq!(
            ui.text("document.querySelector('[data-after]').dataset.after"),
            "old"
        );
        ui.click("compare-swap");
        ui.wait("document.querySelector('[data-before=\"old\"]')");
        assert_eq!(positions(&ui), ["old", "new"]);
        ui.wait_focus("compare-swap");
        assert_eq!(
            ui.text("document.querySelector('[data-direction]').innerText")
                .replace('\n', " "),
            "Before: old.md → After: new.md Swap"
        );
        type_goal_only(&ui, "Compare retention, oldest first");
        assert!(!disabled(&ui, "send"));
        ui.click("send");
        attempt_shown(&ui);
        let runs = sent.runs(client);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0]["submitted_source_ids"], json!(["old", "new"]));
        for width in [720.0, 1280.0] {
            ui.fits(width);
        }
    });
}

fn send_once(dir: &Path) {
    on_home(stage(dir), |page, client, sent, _| {
        let ui = Ui(page);
        // Both notes are preselected in the runner's list order.
        assert_eq!(positions(&ui), ["new", "old"]);
        assert!(disabled(&ui, "send"), "an empty goal cannot be sent");
        ui.wait("document.querySelector('[data-empty=\"recent\"]')");
        ui.wait("document.querySelector('[data-empty=\"inbox\"]')");
        ui.wait_focus("page-title");

        type_goal(&ui, GOAL);
        assert!(!disabled(&ui, "send"));
        assert!(
            !enter(&ui, ", isComposing: true"),
            "composition keeps Enter"
        );
        assert!(!enter(&ui, ", shiftKey: true"), "Shift+Enter is a newline");
        assert_eq!(sent.posts(), 0);
        assert!(enter(&ui, ""));

        let (run_id, task_id) = attempt_shown(&ui);
        ui.wait_focus("page-title");
        assert_eq!(sent.posts(), 1);
        assert_eq!(
            ui.values("[data-attempt-source]", "attemptSource"),
            ["new", "old"]
        );
        assert!(ui.eval("!document.querySelector('[data-replayed]')") == true);
        let runs = sent.runs(client);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0]["run_id"], run_id.as_str());
        assert_eq!(runs[0]["task_id"], task_id.as_str());
        assert_eq!(runs[0]["goal"], GOAL, "the goal is sent untrimmed");
        assert_eq!(runs[0]["submitted_source_ids"], json!(["new", "old"]));
        assert_eq!(page.ok("intent_list", json!({})), json!([]));
        for width in [720.0, 1024.0, 1180.0, 1280.0] {
            ui.fits(width);
        }

        // Reload keeps the exact route and sends nothing.
        page.reload();
        assert_eq!(attempt_shown(&ui), (run_id.clone(), task_id));

        // The same run finishes with no decision, and Home links to it.
        ui.eval("location.hash = '#/home'");
        ui.wait(&format!(
            "document.querySelector('[data-section=\"recent\"] [data-run=\"{run_id}\"] [data-run-state=\"succeeded\"]')"
        ));
        assert_eq!(goal_value(&ui), "", "a sent draft is cleared");
        ui.wait("document.querySelector('[data-empty=\"inbox\"]')");
        assert_eq!(sent.posts(), 1);
        let runs = sent.runs(client);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0]["state"], "succeeded");
        assert!(runs[0].get("pending_decision").is_none(), "{}", runs[0]);

        // A page reload reads the sections again although nothing changed.
        page.reload();
        ui.wait(&format!(
            "document.querySelector('[data-section=\"recent\"] [data-run=\"{run_id}\"]')"
        ));
        for width in [720.0, 1024.0, 1180.0, 1280.0] {
            ui.fits(width);
        }
        ui.click(&format!("run-{run_id}"));
        attempt_shown(&ui);

        ui.click("pref-lang");
        ui.wait("document.documentElement.lang === 'vi'");
        ui.wait("document.querySelector('[data-attempt-meta]')?.textContent.includes('Ti\u{1ebf}p nh\u{1ead}n')");
        ui.eval("location.hash = '#/home'");
        ui.wait("document.querySelector('[data-k=\"send\"]')?.textContent === 'G\u{1eed}i'");
        ui.wait(
            "document.querySelector('[data-section=\"recent\"] h2').textContent.startsWith('K\u{1ebf}t qu\u{1ea3}')",
        );
        for width in [720.0, 1280.0] {
            ui.fits(width);
        }

        // A receipt that the page never handled: reload opens its attempt and sends nothing.
        ui.eval("location.hash = '#/home'");
        ready(&ui);
        let receipt = create_and_send(page, "Unhandled receipt");
        assert_eq!(sent.posts(), 2);
        page.reload();
        assert_eq!(attempt_shown(&ui).0, receipt);
        assert_eq!(page.ok("intent_list", json!({})), json!([]));
        assert_eq!(sent.posts(), 2);

        ui.eval("location.hash = '#/chat/00000000-0000-4000-8000-000000000000'");
        ui.wait("document.getElementById('app').dataset.state === 'not_found'");
    });
}

/// Submit through the bridge alone and return the admitted run, leaving the receipt unhandled.
fn create_and_send(page: &Page, goal: &str) -> String {
    let view = page.ok("intent_create", intent_args(goal));
    let result = page.ok("intent_send", json!({ "intent_id": view["intent_id"] }));
    assert_eq!(result["state"], "settled", "{result}");
    result["data"]["run_id"].as_str().unwrap().to_string()
}

fn intent_args(goal: &str) -> Value {
    let payload = json!({ "project_id": "policies", "goal": goal, "source_ids": ["new", "old"] });
    json!({ "kind": "submit", "payload": payload })
}

fn draft(dir: &Path) {
    on_home(stage(dir), |page, client, sent, _| {
        let ui = Ui(page);
        type_goal(&ui, "Keep this draft");

        // One note names the later decision, and checking a note again sends it last.
        ui.click("source-new");
        ui.wait("document.querySelector('[data-hint=\"one\"]')");
        ui.wait_focus("source-new");
        assert_eq!(positions(&ui), ["old"]);
        ui.click("source-new");
        ui.wait_focus("source-new");
        assert_eq!(positions(&ui), ["old", "new"]);

        page.reload();
        ready(&ui);
        assert_eq!(goal_value(&ui), "Keep this draft");
        assert_eq!(positions(&ui), ["old", "new"]);
        std::thread::sleep(QUIET);
        assert_eq!(sent.posts(), 0, "a reload sends nothing");

        // An intent that was never sent waits for the owner, also after a reload.
        page.ok("intent_create", intent_args("Not sent yet"));
        page.reload();
        ready(&ui);
        ui.wait("document.querySelector('[data-intent=\"ready\"]')");
        assert!(disabled(&ui, "send"));
        std::thread::sleep(QUIET);
        assert_eq!(sent.posts(), 0);
        ui.click("submit-discard");
        ui.wait_focus("dialog-keep");
        ui.click("dialog-discard");
        ui.wait("!document.querySelector('[data-intent]')");
        ui.wait_focus("goal");
        assert_eq!(goal_value(&ui), "Keep this draft");
        assert!(!disabled(&ui, "send"));
        assert_eq!(sent.posts(), 0);

        // A render waits for the composition to end, so the field is never moved under the IME.
        ui.eval(
            "(() => { const app = document.getElementById('app');
               window.__moved = 0;
               new MutationObserver((list) => { window.__moved += list.length; })
                 .observe(app, { childList: true });
               const goal = document.querySelector('[data-k=\"goal\"]');
               goal.focus();
               goal.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true })); })()",
        );
        let settled = page.settle("import('./js/render.js').then((m) => { m.rerender(); })");
        assert!(settled.get("ok").is_some(), "{settled}");
        assert_eq!(ui.eval("window.__moved"), 0);
        ui.eval(
            "document.querySelector('[data-k=\"goal\"]')
               .dispatchEvent(new CompositionEvent('compositionend', { bubbles: true }))",
        );
        ui.wait("window.__moved > 0");
        ui.wait_focus("goal");
        assert_eq!(goal_value(&ui), "Keep this draft");

        // One note: the single decision appears under Needs you.
        ui.click("source-old");
        ui.wait("document.querySelector('[data-hint=\"one\"]')");
        ui.click("send");
        let (run_id, _) = attempt_shown(&ui);
        ui.eval("location.hash = '#/home'");
        ui.wait(&format!(
            "document.querySelector('[data-section=\"inbox\"] [data-run=\"{run_id}\"] [data-run-state=\"waiting_for_input\"]')"
        ));
        assert_eq!(sent.posts(), 1);
        assert_eq!(sent.runs(client)[0]["submitted_source_ids"], json!(["new"]));
    });
}

fn lost_response(dir: &Path) {
    on_home(stage(dir), |page, client, sent, fault| {
        let ui = Ui(page);
        type_goal(&ui, "Compare retention");
        // The owner's order is the order sent.
        ui.click("source-new");
        ui.wait("document.querySelector('[data-hint=\"one\"]')");
        ui.click("source-new");
        assert_eq!(positions(&ui), ["old", "new"]);
        fault.arm();
        ui.click("send");
        ui.wait("document.querySelector('[data-intent=\"unknown\"]')");
        ui.wait_focus("submit-again");
        assert_eq!(ui.text("location.hash"), "#/home");
        assert_eq!(sent.posts(), 1);
        assert_eq!(goal_value(&ui), "Compare retention");
        assert!(
            disabled(&ui, "send"),
            "a new key would risk a second attempt"
        );
        enter(&ui, "");

        // Neither a reload nor waiting repeats the request.
        page.reload();
        ready(&ui);
        ui.wait("document.querySelector('[data-intent=\"unknown\"]')");
        assert_eq!(goal_value(&ui), "Compare retention");
        assert!(disabled(&ui, "send"));
        std::thread::sleep(QUIET);
        assert_eq!(sent.posts(), 1);
        let admitted = sent.runs(client);
        assert_eq!(admitted.len(), 1, "the lost send did commit");
        assert_eq!(admitted[0]["submitted_source_ids"], json!(["old", "new"]));

        // Discard asks first, and Keep changes nothing.
        ui.click("submit-discard");
        ui.wait_focus("dialog-keep");
        ui.click("dialog-keep");
        ui.wait_focus("submit-discard");

        // The owner's repeat returns the original receipt.
        ui.click("submit-again");
        let (run_id, task_id) = attempt_shown(&ui);
        ui.wait("document.querySelector('[data-replayed]')");
        assert_eq!(admitted[0]["run_id"], run_id.as_str());
        assert_eq!(admitted[0]["task_id"], task_id.as_str());
        assert_eq!(sent.posts(), 2);
        assert_eq!(sent.runs(client).len(), 1, "one durable attempt");
        assert_eq!(page.ok("intent_list", json!({})), json!([]));
        ui.eval("location.hash = '#/home'");
        ready(&ui);
        assert_eq!(goal_value(&ui), "");
        assert!(ui.eval("!document.querySelector('[data-intent]')") == true);
    });
}

fn refusals(dir: &Path) {
    let stage = stage(dir);
    let handle = stage.runtime.handle().clone();
    on_home(stage, move |page, client, sent, _| {
        let ui = Ui(page);
        type_goal(&ui, "Compare after revoke");
        handle
            .block_on(client.revoke_source("policies", "new"))
            .unwrap();
        ui.click("send");
        ui.wait("document.querySelector('[data-k=\"submit-error\"]')");
        let code = ui.text("document.querySelector('[data-k=\"submit-error\"]').dataset.error");
        assert_eq!(code, "grant_revoked");
        ui.wait_focus("goal");
        assert_eq!(goal_value(&ui), "Compare after revoke");
        // The picker no longer offers the revoked note.
        assert_eq!(ui.values("[data-source]", "source"), ["old"]);
        assert_eq!(sent.posts(), 1);
        assert!(sent.runs(client).is_empty());
        assert_eq!(page.ok("intent_list", json!({})), json!([]));
    });
}

/// Replace one bridge call of the loaded page. `body` sees the real call as `real` and its
/// arguments as `args`; a reload restores the original.
pub(crate) fn wrap_bridge(page: &Page, name: &str, body: &str) {
    let settled = page.settle(&format!(
        "import('./js/bridge.js').then(({{ bridge }}) => {{ const real = bridge.{name};
           bridge.{name} = (...args) => {body}; }})"
    ));
    assert!(settled.get("ok").is_some(), "{settled}");
}

/// Wait until the bridge holds no intent, asking Rust rather than the page state.
fn wait_discarded(page: &Page) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while page.ok("intent_list", json!({})) != json!([]) {
        assert!(Instant::now() < deadline, "the receipt was not consumed");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn receipt_handoff(dir: &Path) {
    on_home(stage(dir), |page, client, sent, _| {
        let ui = Ui(page);

        // Rust has dropped the receipt and the page never hears of it: the route already names
        // the attempt, so a reload here keeps it.
        wrap_bridge(
            page,
            "intentDiscard",
            "real(...args).then(() => { window.__discarded = 1; return new Promise(() => {}); })",
        );
        type_goal(&ui, "Held after discard");
        ui.click("send");
        // Rust has answered the discard. `intent_list` alone is also empty before the send starts.
        ui.wait("window.__discarded");
        assert_eq!(page.ok("intent_list", json!({})), json!([]));
        page.reload();
        let (run_id, _) = attempt_shown(&ui);
        assert_eq!(sent.runs(client)[0]["run_id"], run_id.as_str());
        assert_eq!(sent.posts(), 1);

        // The discard never reaches Rust: the attempt route consumes the receipt after reload,
        // so a later visit to Home is not sent back to it.
        ui.eval("location.hash = '#/home'");
        ready(&ui);
        wrap_bridge(page, "intentDiscard", "new Promise(() => {})");
        type_goal(&ui, "Held before discard");
        ui.click("send");
        let (run_id, _) = attempt_shown(&ui);
        assert_ne!(page.ok("intent_list", json!({})), json!([]));
        page.reload();
        assert_eq!(attempt_shown(&ui).0, run_id);
        wait_discarded(page);
        ui.eval("location.hash = '#/home'");
        ready(&ui);
        std::thread::sleep(QUIET);
        assert_eq!(ui.text("location.hash"), "#/home");
        assert_eq!(goal_value(&ui), "");
        assert_eq!(sent.posts(), 2);

        // Leaving while the request is pending is respected.
        wrap_bridge(
            page,
            "intentSend",
            "real(...args).then((result) => new Promise((resolve) => {
               window.__release = () => resolve(result); }))",
        );
        type_goal(&ui, "Left before the answer");
        ui.click("send");
        ui.wait("window.__release");
        ui.eval("location.hash = '#/settings/general'");
        ui.eval("window.__release()");
        wait_discarded(page);
        std::thread::sleep(QUIET);
        assert_eq!(ui.text("location.hash"), "#/settings/general");
        assert_eq!(sent.posts(), 3);
        assert_eq!(sent.runs(client).len(), 3, "one attempt per send");
    });
}
