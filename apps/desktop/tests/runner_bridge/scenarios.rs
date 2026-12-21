use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use apollo_client::connect::ApiClient;
use apollo_core::protocol::PROTOCOL_RANGE;
use apollo_core::wire::{RegisterProject, RegisterSource, RunState, Submit};
use apollo_core::DB_SCHEMA_VERSION;
use apollo_desktop::spawn::{spawn_runner, wait_for_attach_after_spawn};
use apollo_desktop::Bridge;
use serde_json::{json, Value};
use tokio::runtime::Runtime;
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::common::api_fixture::{ApiFixture, Reply};
use crate::common::native::{processes_under, Desktop};
use crate::common::{
    prepare_profile, profile_id_from_root, stage_portable_bundle, write_protected_discovery,
};
use crate::page::{attach, bridge_context, with_bridge, Page, Scenario};

pub const ALL: &[Scenario] = &[
    ("v8_stop_and_start_real_runner", stop_and_start),
    ("v8_unanswered_stop_never_resends", unanswered_stop),
    ("v8_lost_ack_missing_discovery", lost_ack_missing_discovery),
    (
        "v8_stop_unresolved_profile_reconnect",
        stop_unresolved_profile_reconnect,
    ),
    (
        "v8_resolve_honors_stop_deadline",
        resolve_honors_stop_deadline,
    ),
];

/// Long enough for an automatic resend to show up.
const QUIET: Duration = Duration::from_millis(1500);
/// Stop waits up to 30 s for the runner and Start up to 15 s for discovery.
const PROCESS_WAIT: Duration = Duration::from_secs(45);
const ATTACH: &str = "apollo://attach";
const WATCH: &str = "apollo://watch";
const SHUTDOWN: &str = "/v1/service/shutdown";
const ACTIVE: [&str; 4] = ["queued", "running", "waiting_for_input", "verifying"];

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Collect the payloads of `event` in the page, as a renderer listener would.
fn listen(page: &Page, event: &str) {
    let name = json!(event);
    let answer = page.settle(&format!(
        "(window.__ev ??= {{}}, window.__ev[{name}] = [],
          window.__TAURI_INTERNALS__.invoke('plugin:event|listen', {{ event: {name},
            target: {{ kind: 'Any' }},
            handler: window.__TAURI_INTERNALS__.transformCallback((m) => window.__ev[{name}].push(m.payload)) }}))"
    ));
    assert!(answer.get("ok").is_some(), "listen {event}: {answer}");
}

fn received(page: &Page, event: &str) -> Vec<Value> {
    let all = page.eval(&format!("window.__ev[{}]", json!(event)));
    all.as_array().cloned().unwrap_or_default()
}

fn attach_states(page: &Page) -> Vec<String> {
    let views = received(page, ATTACH).into_iter();
    views
        .map(|view| view["state"].as_str().unwrap().to_string())
        .collect()
}

fn runners(dir: &Path) -> usize {
    let running = processes_under(dir).into_iter();
    running
        .filter(|(_, image)| image.ends_with("apollo-runner.exe"))
        .count()
}

async fn waiting_run(client: &ApiClient, scope: &Path) -> Uuid {
    let project = RegisterProject {
        project_id: "policies".into(),
        scope_root: scope.to_str().unwrap().into(),
        grant_read: true,
    };
    client.register_project("v8:p", &project).await.unwrap();
    for name in ["old", "new"] {
        let source = RegisterSource {
            source_id: name.into(),
            path: scope.join(format!("{name}.md")).to_str().unwrap().into(),
            grant_read: true,
        };
        let key = format!("v8:{name}");
        client
            .register_source("policies", &key, &source)
            .await
            .unwrap();
    }
    let submit = Submit {
        project_id: "policies".into(),
        goal: "Compare retention".into(),
        source_ids: vec!["old".into()],
    };
    let run_id = client
        .submit_task("v8:run", &submit)
        .await
        .unwrap()
        .data
        .run_id;
    let snapshot = client.wait_for_run(run_id).await.unwrap();
    assert_eq!(snapshot.state, RunState::WaitingForInput);
    run_id
}

/// V8 with the bundle runner: confirmation counts, graceful exit, a refused second Desktop that
/// leaves the runner stopped, and Start on the same profile.
fn stop_and_start(dir: &Path) {
    let bundle = dir.join("bundle");
    stage_portable_bundle(&bundle);
    let root = bundle.join("data");
    let runner = bundle.join("apollo-runner.exe");
    let scope = dir.join("Tài liệu");
    std::fs::create_dir(&scope).unwrap();
    std::fs::write(scope.join("old.md"), "# Policy v1\n\nRetention: 30 days\n").unwrap();
    std::fs::write(
        scope.join("new.md"),
        "# Chính sách v2\n\nRetention: 90 days\n",
    )
    .unwrap();

    let runtime = Runtime::new().unwrap();
    let (generation, run_id) = runtime.block_on(async {
        let (mut child, _) = spawn_runner(&runner, &root).unwrap();
        let observation = wait_for_attach_after_spawn(&root, &mut child, None)
            .await
            .unwrap();
        child.detach();
        let generation = observation.generation.expect("attached runner");
        let run_id = waiting_run(&generation.client, &scope).await;
        (generation, run_id)
    });
    let (first_g, first_instance) = (generation.g, generation.instance_id);
    let profile_id = generation.profile_id;
    let bridge = Bridge::new(generation).with_runner(runner);
    let dir = dir.to_path_buf();
    with_bridge(&root.clone(), bridge_context(), bridge, move |page| {
        listen(&page, ATTACH);
        listen(&page, WATCH);
        page.ok("watch_open", json!({ "run_id": run_id }));

        // The confirmation counts come from the first page of active summaries.
        let active = page.data("run_summaries_list", json!({ "state": ACTIVE }));
        let items = active["items"].as_array().unwrap();
        assert_eq!(items.len(), 1, "{active}");
        assert_eq!(items[0]["state"], "waiting_for_input");
        assert!(active["next_cursor"].is_null());

        // Another instance is refused before anything is sent.
        let other = json!({ "instance_id": Uuid::new_v4() });
        let refused = page.error("runner_stop", other);
        assert_eq!(refused["code"], "instance_mismatch", "{refused}");
        assert_eq!(page.ok("attach_get", json!({}))["state"], "attached");
        assert_eq!(runners(&dir), 1);

        let target = json!({ "instance_id": first_instance });
        let stopped = page.ok_within("runner_stop", target, PROCESS_WAIT);
        assert_eq!(stopped["outcome"], "stopped", "{stopped}");
        assert_eq!(stopped["exit_status"], 0);
        assert_eq!(stopped["attach"]["state"], "stopped");
        until("the runner exit", || runners(&dir) == 0);
        assert!(!root.join("runtime").join("endpoint.json").exists());
        until("the stop announcements", || {
            attach_states(&page).contains(&"stopped".to_string())
        });
        let states = attach_states(&page);
        assert!(states.contains(&"stopping".to_string()), "{states:?}");
        assert!(!states.contains(&"disconnected".to_string()), "{states:?}");
        let watch = received(&page, WATCH);
        let closed: Vec<_> = watch.iter().filter(|e| e["kind"] == "closed").collect();
        assert_eq!(closed.len(), 1, "{watch:?}");
        assert_eq!(closed[0]["reason"], "paused");

        // A second Desktop is refused before it can start a runner.
        let mut second = Desktop::start(&bundle, &dir);
        assert_eq!(second.refused(), "desktop_already_open");
        assert_eq!(second.close(), 3);
        // Background reconnect, the discovery check of a visible window and Reconnect only
        // observe the profile.
        page.ok(
            "surfaces_set",
            json!({ "surfaces": ["home_running"], "visible": true }),
        );
        let reconnect = page.ok("attach_retry", json!({}));
        assert_eq!(reconnect["state"], "stopped", "{reconnect}");
        std::thread::sleep(QUIET * 2);
        assert_eq!(runners(&dir), 0);
        assert_eq!(page.ok("attach_get", json!({}))["state"], "stopped");

        // Start: a new runner takes `owner.lock` on the same profile and is attached.
        let started = page.ok_within("runner_start", json!({}), PROCESS_WAIT);
        assert_eq!(started["state"], "attached", "{started}");
        assert!(started["g"].as_u64().unwrap() > first_g);
        assert_eq!(started["profile_id"], json!(profile_id));
        assert_ne!(started["instance_id"], json!(first_instance));
        assert_eq!(started["runner_owned_by_desktop"], true);
        assert_eq!(runners(&dir), 1);
        let again = page.error("runner_start", json!({}));
        assert_eq!(again["code"], "invalid_request", "{again}");
        let summary = page.data("run_summary_get", json!({ "run_id": run_id }));
        assert_eq!(summary["state"], "waiting_for_input");

        let target = json!({ "instance_id": started["instance_id"] });
        let stopped = page.ok_within("runner_stop", target, PROCESS_WAIT);
        assert_eq!(stopped["outcome"], "stopped", "{stopped}");
        until("the runner exit", || runners(&dir) == 0);
    });
}

fn capabilities() -> Value {
    json!({ "data": {
        "protocol_version": { "major": 1, "minor": 0 },
        "features": { "projects": true, "run_summaries": true, "shutdown": true },
        "limits": { "max_request_bytes": 65536 },
    }})
}

fn status(fixture: &ApiFixture, state: &str) -> Reply {
    let discovery = &fixture.discovery;
    Reply::Json(
        200,
        json!({ "data": {
            "profile_id": discovery.profile_id,
            "instance_id": discovery.instance_id,
            "service_version": "fixture",
            "protocol_range": PROTOCOL_RANGE,
            "schema_version": DB_SCHEMA_VERSION,
            "started_at": discovery.started_at,
            "state": state,
        }}),
    )
}

fn ack(fixture: &ApiFixture) -> Reply {
    let discovery = &fixture.discovery;
    Reply::Json(
        200,
        json!({ "data": {
            "profile_id": discovery.profile_id,
            "instance_id": discovery.instance_id,
            "pid": discovery.pid,
            "state": "draining",
            "already_draining": false,
        }}),
    )
}

fn shutdowns(fixture: &ApiFixture) -> usize {
    let target = format!("POST {SHUTDOWN}");
    let posts = fixture.posts().into_iter();
    posts.filter(|post| post.target == target).count()
}

// Contract 3.3 against fixture runners whose process is this test: unanswered requests are never
// sent again, a newer instance is attached and not stopped, and Start waits for the process.

// Lost shutdown with discovery removed while the fixture process is still alive: no stopped outcome
// and no Start, including after reconnect.

fn status_major_mismatch(fixture: &ApiFixture) -> Reply {
    Reply::Json(
        200,
        json!({ "data": {
            "profile_id": fixture.discovery.profile_id,
            "instance_id": fixture.discovery.instance_id,
            "service_version": "fixture",
            "protocol_range": { "major": 2, "min_minor": 0, "max_minor": 0 },
            "schema_version": DB_SCHEMA_VERSION,
            "started_at": fixture.discovery.started_at,
            "state": "ready",
        }}),
    )
}

/// Inconclusive profile read during lost-ack resolution must block Start through Reconnect until attach.
fn stop_unresolved_profile_reconnect(dir: &Path) {
    let runtime = Runtime::new().unwrap();
    let root = dir.join("data");
    let (a, b, generation) = runtime.block_on(async {
        prepare_profile(&root).await;
        let profile_id = profile_id_from_root(&root);
        let a = ApiFixture::start(profile_id).await;
        let b = ApiFixture::start(profile_id).await;
        for fixture in [&a, &b] {
            fixture.reply("/v1/capabilities", Reply::Json(200, capabilities()));
        }
        write_protected_discovery(&root, &a.discovery);
        let generation = attach(&root).await;
        (a, b, generation)
    });
    let bridge = Bridge::new(generation)
        .with_stop_timeout(Duration::from_secs(2))
        .with_runner(PathBuf::from(dir).join("missing.exe"));
    let window_root = root.clone();
    with_bridge(&window_root, bridge_context(), bridge, move |page| {
        let a_id = json!({ "instance_id": a.discovery.instance_id });
        a.reply(SHUTDOWN, Reply::Drop);
        a.reply("/v1/status", status_major_mismatch(&a));
        let lost = page.ok_within("runner_stop", a_id.clone(), Duration::from_secs(8));
        assert_eq!(lost["outcome"], "unresolved", "{lost}");
        assert_eq!(lost["attach"]["state"], "incompatible", "{lost}");
        assert_eq!(lost["attach"]["code"], "shutdown_unconfirmed", "{lost}");

        let endpoint = root.join("runtime").join("endpoint.json");
        std::fs::remove_file(&endpoint).expect("remove discovery");
        let view = page.ok("attach_retry", json!({}));
        assert_ne!(view["state"], "stopped", "{view}");
        let start = page.error("runner_start", json!({}));
        assert_eq!(start["code"], "shutdown_unconfirmed", "{start}");
        assert_eq!(shutdowns(&a), 1);

        a.reply("/v1/status", status(&a, "ready"));
        write_protected_discovery(&root, &b.discovery);
        b.reply("/v1/capabilities", Reply::Json(200, capabilities()));
        let recovered = page.ok("attach_retry", json!({}));
        assert_eq!(recovered["state"], "attached", "{recovered}");
        assert_eq!(recovered["instance_id"], json!(b.discovery.instance_id));
        page.assert_no_secret(&b.discovery);
    });
    drop(runtime);
}

/// Pinned status holds longer than the stop resolution window; the command still finishes on time.
fn resolve_honors_stop_deadline(dir: &Path) {
    let runtime = Runtime::new().unwrap();
    let root = dir.join("data");
    let a = runtime.block_on(async {
        prepare_profile(&root).await;
        let profile_id = profile_id_from_root(&root);
        let a = ApiFixture::start(profile_id).await;
        a.reply("/v1/capabilities", Reply::Json(200, capabilities()));
        write_protected_discovery(&root, &a.discovery);
        (a, attach(&root).await)
    });
    let (fixture, generation) = a;
    let stop_wait = Duration::from_secs(2);
    let bridge = Bridge::new(generation)
        .with_stop_timeout(stop_wait)
        .with_runner(PathBuf::from(dir).join("missing.exe"));
    let window_root = root.clone();
    with_bridge(&window_root, bridge_context(), bridge, move |page| {
        let gate = Arc::new(Semaphore::new(0));
        fixture.take_requests();
        fixture.reply(SHUTDOWN, Reply::Drop);
        fixture.reply(
            "/v1/status",
            Reply::Hold(gate.clone(), Box::new(status(&fixture, "ready"))),
        );
        let a_id = json!({ "instance_id": fixture.discovery.instance_id });
        let lost = page.ok_within("runner_stop", a_id, Duration::from_secs(8));
        assert_eq!(lost["outcome"], "unresolved", "{lost}");
        let seen = fixture.take_requests();
        let status_reads = seen
            .iter()
            .filter(|target| target.as_str() == "GET /v1/status")
            .count();
        assert_eq!(
            status_reads, 1,
            "pinned status must consume the window alone: {seen:?}"
        );
        assert!(
            !seen.iter().any(|target| target == "GET /v1/capabilities"),
            "no profile observation after deadline: {seen:?}"
        );
        assert_eq!(
            seen.iter()
                .filter(|target| target.as_str() == "POST /v1/service/shutdown")
                .count(),
            1,
            "single shutdown POST: {seen:?}"
        );
        gate.add_permits(1);
        page.assert_no_secret(&fixture.discovery);
    });
    drop(runtime);
}

fn lost_ack_missing_discovery(dir: &Path) {
    let runtime = Runtime::new().unwrap();
    let root = dir.join("data");
    let fixture = runtime.block_on(async {
        prepare_profile(&root).await;
        let profile_id = profile_id_from_root(&root);
        let a = ApiFixture::start(profile_id).await;
        a.reply("/v1/capabilities", Reply::Json(200, capabilities()));
        write_protected_discovery(&root, &a.discovery);
        let generation = attach(&root).await;
        (a, generation)
    });
    let (a, generation) = fixture;
    let bridge = Bridge::new(generation)
        .with_stop_timeout(Duration::from_secs(2))
        .with_runner(PathBuf::from(dir).join("missing.exe"));
    let window_root = root.clone();
    with_bridge(&window_root, bridge_context(), bridge, move |page| {
        listen(&page, ATTACH);
        let a_id = json!({ "instance_id": a.discovery.instance_id });
        let endpoint = root.join("runtime").join("endpoint.json");
        let gate = Arc::new(Semaphore::new(0));
        a.reply(SHUTDOWN, Reply::Hold(gate.clone(), Box::new(Reply::Drop)));
        let pending = page.start_invoke("runner_stop", a_id.clone());
        until("stopping", || {
            page.ok("attach_get", json!({}))["state"] == "stopping"
        });
        std::fs::remove_file(&endpoint).expect("remove discovery while target lives");
        gate.add_permits(1);
        let lost = page.answer_within(pending, Duration::from_secs(10));
        let lost = &lost["ok"];
        assert_eq!(lost["outcome"], "unresolved", "{lost}");
        assert_eq!(lost["attach"]["state"], "disconnected", "{lost}");
        assert_eq!(lost["attach"]["code"], "shutdown_unconfirmed", "{lost}");
        let start = page.error("runner_start", json!({}));
        assert_eq!(start["code"], "shutdown_unconfirmed", "{start}");
        let view = page.ok("attach_retry", json!({}));
        assert_eq!(view["state"], "disconnected", "{view}");
        assert_ne!(view["state"], "stopped");
        let start = page.error("runner_start", json!({}));
        assert_eq!(start["code"], "shutdown_unconfirmed", "{start}");
        std::thread::sleep(QUIET);
        assert_eq!(shutdowns(&a), 1, "only one shutdown POST");
        page.assert_no_secret(&a.discovery);
    });
    drop(runtime);
}

fn unanswered_stop(dir: &Path) {
    let runtime = Runtime::new().unwrap();
    let root = dir.join("data");
    let (a, b, generation) = runtime.block_on(async {
        prepare_profile(&root).await;
        let profile_id = profile_id_from_root(&root);
        let a = ApiFixture::start(profile_id).await;
        let b = ApiFixture::start(profile_id).await;
        for fixture in [&a, &b] {
            fixture.reply("/v1/capabilities", Reply::Json(200, capabilities()));
        }
        write_protected_discovery(&root, &a.discovery);
        let generation = attach(&root).await;
        (a, b, generation)
    });
    let bridge = Bridge::new(generation)
        .with_stop_timeout(Duration::from_secs(2))
        .with_runner(PathBuf::from(dir).join("missing.exe"));
    let window_root = root.clone();
    with_bridge(&window_root, bridge_context(), bridge, move |page| {
        listen(&page, ATTACH);
        let a_id = json!({ "instance_id": a.discovery.instance_id });
        let b_id = json!({ "instance_id": b.discovery.instance_id });

        let refused = page.error("runner_stop", b_id.clone());
        assert_eq!(refused["code"], "instance_mismatch", "{refused}");
        assert_eq!(shutdowns(&a), 0);

        // While the request is unanswered the window is stopping and refuses mutations.
        let gate = Arc::new(Semaphore::new(0));
        a.reply(SHUTDOWN, Reply::Hold(gate.clone(), Box::new(Reply::Drop)));
        let pending = page.start_invoke("runner_stop", a_id);
        until("stopping", || {
            page.ok("attach_get", json!({}))["state"] == "stopping"
        });
        let blocked = page.error("run_stop", json!({ "run_id": Uuid::new_v4() }));
        assert_eq!(blocked["code"], "service_draining", "{blocked}");
        assert_eq!(blocked["disposition"], "rejected");
        let intent = page.ok(
            "intent_create",
            json!({ "kind": "submit", "payload":
                { "project_id": "policies", "goal": "Held", "source_ids": ["old"] } }),
        );
        let intent_id = json!({ "intent_id": intent["intent_id"] });
        let blocked = page.error("intent_send", intent_id);
        assert_eq!(blocked["code"], "service_draining", "{blocked}");
        assert_eq!(page.ok("intent_list", json!({}))[0]["state"], "ready");
        assert_eq!(a.posts().len(), 1, "only the shutdown request");

        // A newer runner publishes before the answer is lost. It is attached, never stopped.
        write_protected_discovery(&root, &b.discovery);
        gate.add_permits(1);
        let replaced = page.answer(pending);
        let replaced = &replaced["ok"];
        assert_eq!(replaced["outcome"], "replaced", "{replaced}");
        assert_eq!(replaced["attach"]["state"], "attached");
        assert_eq!(replaced["attach"]["instance_id"], b_id["instance_id"]);

        // A lost answer while the same instance still serves: not confirmed, not repeated.
        b.reply(SHUTDOWN, Reply::Drop);
        let unconfirmed = page.ok("runner_stop", b_id.clone());
        assert_eq!(unconfirmed["outcome"], "not_confirmed", "{unconfirmed}");
        assert_eq!(unconfirmed["attach"]["state"], "attached");
        std::thread::sleep(QUIET);
        assert_eq!((shutdowns(&a), shutdowns(&b)), (1, 1));

        // Acknowledged, but the process outlives the wait: Start stays disabled.
        b.reply("/v1/status", status(&b, "draining"));
        b.reply(SHUTDOWN, ack(&b));
        let waiting = page.ok("runner_stop", b_id.clone());
        assert_eq!(waiting["outcome"], "unconfirmed", "{waiting}");
        assert_eq!(waiting["attach"]["state"], "draining");
        assert_eq!(waiting["attach"]["code"], "shutdown_unconfirmed");
        let start = page.error("runner_start", json!({}));
        assert_eq!(start["code"], "shutdown_unconfirmed", "{start}");
        let diagnostics = page.ok("diagnostics_copy", json!({}));
        let pid_line = format!("shutdown_unconfirmed_pid: {}", std::process::id());
        assert!(diagnostics.as_str().unwrap().contains(&pid_line));
        assert_eq!(shutdowns(&b), 2);

        // A lost answer while the same instance drains: wait on the confirmed process.
        b.reply("/v1/status", status(&b, "ready"));
        let view = page.ok("attach_retry", json!({}));
        assert_eq!(view["state"], "attached", "{view}");
        let gate = Arc::new(Semaphore::new(0));
        b.reply(SHUTDOWN, Reply::Hold(gate.clone(), Box::new(Reply::Drop)));
        let pending = page.start_invoke("runner_stop", b_id);
        until("stopping", || {
            page.ok("attach_get", json!({}))["state"] == "stopping"
        });
        b.reply("/v1/status", status(&b, "draining"));
        gate.add_permits(1);
        let draining = page.answer_within(pending, Duration::from_secs(20));
        assert_eq!(draining["ok"]["outcome"], "unconfirmed", "{draining}");
        assert_eq!(draining["ok"]["attach"]["state"], "draining");

        std::thread::sleep(QUIET);
        assert_eq!((shutdowns(&a), shutdowns(&b)), (1, 3));
        let states = attach_states(&page);
        assert!(!states.contains(&"disconnected".to_string()), "{states:?}");
        page.assert_no_secret(&b.discovery);
    });
    drop(runtime);
}
