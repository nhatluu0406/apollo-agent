use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use apollo_client::connect::ApiClient;
use apollo_core::wire::{DecisionResponse, RegisterProject, RegisterSource, RunState, Submit};
use apollo_desktop::Bridge;
use apollo_service::api::{FixtureHooks, MutationFaultControl, MutationFaultKind};
use apollo_service::bootstrap::{start_service_with_metrics, ListenerMetrics};
use serde_json::{json, Value};
use tauri::Manager;
use tokio::runtime::Handle;
use tokio::runtime::Runtime;
use uuid::Uuid;

use crate::common::api_fixture::ApiFixture;
use crate::common::api_fixture::Reply;
use crate::common::{prepare_profile, profile_id_from_root, write_protected_discovery};
use crate::page::{
    attach, attached_to_fixture, bridge_context, with_bridge, with_window, Page, Scenario,
};

pub const ALL: &[Scenario] = &[
    ("v5_watch_recovers_through_restart", watch_through_restart),
    ("v5_polling_follows_visibility_and_generations", polling),
    (
        "v5_watch_in_place_rediscovery_fenced",
        watch_in_place_rediscovery,
    ),
    (
        "v5_poll_in_place_rediscovery_fenced",
        poll_in_place_rediscovery,
    ),
    ("v5_watch_attach_before_claim", watch_attach_before_claim),
];

/// Long enough for an automatic resend or a stray poll to show up.
const QUIET: Duration = Duration::from_millis(1500);
const WATCH: &str = "apollo://watch";
const ATTACH: &str = "apollo://attach";
const SUMMARIES: &str = "apollo://summaries";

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

fn listen_ordered(page: &Page, event: &str, channel: &str) {
    let name = json!(event);
    let ch = json!(channel);
    let answer = page.settle(&format!(
        "(window.__tl ??= [], window.__ev ??= {{}}, window.__ev[{name}] = [],
          window.__TAURI_INTERNALS__.invoke('plugin:event|listen', {{ event: {name},
            target: {{ kind: 'Any' }},
            handler: window.__TAURI_INTERNALS__.transformCallback((m) => {{
              window.__ev[{name}].push(m.payload);
              window.__tl.push({{ ch: {ch}, payload: m.payload }});
            }}) }}))"
    ));
    assert!(answer.get("ok").is_some(), "listen {event}: {answer}");
}

fn timeline(page: &Page) -> Vec<Value> {
    page.eval("window.__tl ?? []")
        .as_array()
        .cloned()
        .unwrap_or_default()
}

fn received(page: &Page, event: &str) -> Vec<Value> {
    let all = page.eval(&format!("window.__ev[{}]", json!(event)));
    all.as_array().cloned().unwrap_or_default()
}

fn of_run(page: &Page, run_id: Uuid, kind: &str) -> Vec<Value> {
    let events = received(page, WATCH).into_iter();
    let run_id = json!(run_id);
    events
        .filter(|e| e["run_id"] == run_id && e["kind"] == kind)
        .collect()
}

fn notes(dir: &Path) -> PathBuf {
    let scope = dir.join("Tài liệu");
    std::fs::create_dir(&scope).unwrap();
    std::fs::write(scope.join("old.md"), "# Policy v1\n\nRetention: 30 days\n").unwrap();
    std::fs::write(
        scope.join("new.md"),
        "# Chính sách v2\n\nRetention: 90 days\n",
    )
    .unwrap();
    scope
}

async fn register(client: &ApiClient, scope: &Path) {
    let project = RegisterProject {
        project_id: "policies".into(),
        scope_root: scope.to_str().unwrap().into(),
        grant_read: true,
    };
    client.register_project("live:p", &project).await.unwrap();
    for name in ["old", "new"] {
        let source = RegisterSource {
            source_id: name.into(),
            path: scope.join(format!("{name}.md")).to_str().unwrap().into(),
            grant_read: true,
        };
        let key = format!("live:{name}");
        client
            .register_source("policies", &key, &source)
            .await
            .unwrap();
    }
}

/// Submit a one-source comparison, which stops at a decision.
async fn waiting_run(client: &ApiClient, key: &str) -> Uuid {
    let submit = Submit {
        project_id: "policies".into(),
        goal: "Compare retention".into(),
        source_ids: vec!["old".into()],
    };
    let run_id = client.submit_task(key, &submit).await.unwrap().data.run_id;
    let snapshot = client.wait_for_run(run_id).await.unwrap();
    assert_eq!(snapshot.state, RunState::WaitingForInput);
    run_id
}

/// Answer the open decision, if any, and wait for the end of the run.
async fn finish_run(client: &ApiClient, run_id: Uuid) -> i64 {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let snapshot = client.get_run(run_id).await.unwrap().data;
        if snapshot.state.is_terminal() {
            return snapshot.cursor_seq;
        }
        if let Some(decision) = snapshot.decision {
            let response = DecisionResponse::Select {
                action: "select".into(),
                option_id: decision.option_ids[0].clone(),
            };
            let _ = client.decide(run_id, decision.decision_id, &response).await;
        }
        assert!(Instant::now() < deadline, "run {run_id} did not end");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The retained events after `after`, read directly from the runner.
async fn events_after(client: &ApiClient, run_id: Uuid, after: i64) -> Vec<i64> {
    let mut stream = client.open_watch(run_id, after).await.unwrap();
    let mut seqs = Vec::new();
    while let Some(event) = stream.next_event().await.unwrap() {
        seqs.push(event.seq);
        if event.state.is_terminal() {
            break;
        }
    }
    seqs
}

fn metrics(hooks: FixtureHooks) -> ListenerMetrics {
    ListenerMetrics {
        fixture_hooks: hooks,
        ..Default::default()
    }
}

/// V5: same-profile restart, resume from `last_applied_seq`, cursor expiry and no automatic resend.
fn watch_through_restart(dir: &Path) {
    let scope = notes(dir);
    let runtime = Runtime::new().unwrap();
    let root = dir.join("data");
    let fault = Arc::new(MutationFaultControl::new(
        MutationFaultKind::DropAfterCommit,
    ));
    fault.disarm();
    let hooks = FixtureHooks {
        mutation_fault: Some(fault.clone()),
        ..Default::default()
    };
    let first = runtime
        .block_on(start_service_with_metrics(&root, metrics(hooks)))
        .unwrap();
    let generation = runtime.block_on(async {
        let generation = attach(&root).await;
        register(&generation.client, &scope).await;
        generation
    });
    let (first_g, first_instance) = (generation.g, generation.instance_id);
    let profile_id = generation.profile_id;
    let handle: Handle = runtime.handle().clone();
    let window_root = root.clone();
    with_bridge(
        &window_root,
        bridge_context(),
        Bridge::new(generation),
        move |page| {
            listen(&page, WATCH);
            listen(&page, ATTACH);
            let tester = handle.block_on(ApiClient::connect(&root)).unwrap();
            let resumed = handle.block_on(waiting_run(&tester, "live:resumed"));
            let expired = handle.block_on(waiting_run(&tester, "live:expired"));

            let opened = page.ok("watch_open", json!({ "run_id": resumed }));
            assert_eq!(opened["state"], "open", "{opened}");
            let joined = page.ok("watch_open", json!({ "run_id": resumed }));
            assert_eq!(joined["subscription_id"], opened["subscription_id"]);
            page.ok("watch_open", json!({ "run_id": expired }));
            let mut cursors = Vec::new();
            for run in [resumed, expired] {
                until("the first snapshot", || {
                    !of_run(&page, run, "snapshot").is_empty()
                });
                let snapshot = of_run(&page, run, "snapshot").remove(0);
                assert_eq!(snapshot["stale"], false);
                assert_eq!(snapshot["g"], first_g);
                assert_eq!(snapshot["data"]["state"], "waiting_for_input");
                cursors.push(snapshot["data"]["cursor_seq"].as_i64().unwrap());
            }
            assert_eq!(
                of_run(&page, resumed, "snapshot").len(),
                1,
                "duplicate opens share one watch"
            );

            // A submit whose answer is lost stays with the owner.
            let view = page.ok(
            "intent_create",
            json!({ "kind": "submit", "payload":
                { "project_id": "policies", "goal": "Lost before restart", "source_ids": ["old"] } }),
        );
            let intent = json!({ "intent_id": view["intent_id"] });
            fault.arm();
            let lost = page.ok("intent_send", intent.clone());
            assert_eq!(lost["state"], "unknown", "{lost}");

            // The runner stops while the window is hidden, so discovery is not checked.
            page.ok("surfaces_set", json!({ "surfaces": [], "visible": false }));
            handle.block_on(first.shutdown()).unwrap();
            until("disconnected", || {
                page.ok("attach_get", json!({}))["state"] == "disconnected"
            });
            for run in [resumed, expired] {
                until("recovering", || {
                    of_run(&page, run, "state")
                        .iter()
                        .any(|e| e["state"] == "recovering")
                });
            }

            // Restart on the same profile. Both runs advance while the window cannot see them, and
            // the events after the second watch's cursor leave retention.
            let posts = Arc::new(AtomicUsize::new(0));
            let hooks = FixtureHooks {
                post_tasks_counter: Some(posts.clone()),
                ..Default::default()
            };
            let second = handle
                .block_on(start_service_with_metrics(&root, metrics(hooks)))
                .unwrap();
            let tester = handle.block_on(ApiClient::connect(&root)).unwrap();
            handle.block_on(finish_run(&tester, resumed));
            let floor = handle.block_on(finish_run(&tester, expired));
            assert!(floor >= cursors[1] + 2, "events to prune after the cursor");
            second
                .store
                .prune_run_events_before(expired, floor)
                .unwrap();
            std::thread::sleep(QUIET);
            let view = page.ok("attach_get", json!({}));
            assert_eq!(view["state"], "disconnected", "a hidden window waits");
            assert_eq!(view["g"], first_g);
            assert_eq!(posts.load(Ordering::SeqCst), 0);

            // Visible again: discovery names another instance, so a new generation attaches.
            page.ok("surfaces_set", json!({ "surfaces": [], "visible": true }));
            until("a new generation", || {
                page.ok("attach_get", json!({}))["state"] == "attached"
            });
            let view = page.ok("attach_get", json!({}));
            let g = view["g"].as_u64().unwrap();
            assert!(g > first_g, "{view}");
            assert_eq!(view["profile_id"], json!(profile_id));
            assert_ne!(view["instance_id"], json!(first_instance));
            assert_eq!(view["instance_id"], json!(second.instance_id));
            let announced = received(&page, ATTACH);
            assert!(announced.iter().any(|v| v["state"] == "disconnected"));
            assert!(announced
                .iter()
                .any(|v| v["g"] == g && v["state"] == "attached"));
            for run in [resumed, expired] {
                until("the end of the watch", || {
                    !of_run(&page, run, "closed").is_empty()
                });
                assert_eq!(of_run(&page, run, "closed")[0]["reason"], "terminal");
            }

            // The resumed watch delivered exactly the retained events after its cursor, once each.
            let truth = handle.block_on(events_after(&tester, resumed, cursors[0]));
            let events = of_run(&page, resumed, "event");
            let delivered: Vec<i64> = events
                .iter()
                .map(|e| e["data"]["seq"].as_i64().unwrap())
                .collect();
            assert!(!truth.is_empty());
            assert_eq!(delivered, truth);
            assert!(events.iter().all(|e| e["g"] == g));
            assert_eq!(of_run(&page, resumed, "snapshot").len(), 1);

            // The expired cursor produced one fresh snapshot on the new generation.
            let snapshots = of_run(&page, expired, "snapshot");
            assert_eq!(snapshots.len(), 2, "{snapshots:?}");
            assert_eq!(snapshots[1]["stale"], true);
            assert_eq!(snapshots[1]["g"], g);
            assert_eq!(snapshots[1]["data"]["cursor_seq"], floor);
            assert!(of_run(&page, expired, "event").is_empty());

            // Nothing sent the unknown intent again. Only the owner's repeat reaches the runner.
            std::thread::sleep(QUIET);
            assert_eq!(posts.load(Ordering::SeqCst), 0);
            let listed = page.ok("intent_list", json!({}));
            assert_eq!(listed[0]["state"], "unknown", "{listed}");
            let repeat = page.ok("intent_send", intent);
            assert_eq!(repeat["state"], "settled", "{repeat}");
            assert_eq!(repeat["data"]["replayed"], true);
            assert_eq!(repeat["g"], g);
            assert_eq!(posts.load(Ordering::SeqCst), 1);
            handle.block_on(second.shutdown()).unwrap();
        },
    );
}

fn summaries(page: &Page, query: &str) -> Vec<Value> {
    let events = received(page, SUMMARIES).into_iter();
    events.filter(|e| e["query"] == query).collect()
}

/// Polling stays off without visible surfaces, uses the first-page queries, emits changes only,
/// and waits for a new generation after an attach failure.
fn polling(dir: &Path) {
    let (_runtime, root, api, generation) = attached_to_fixture(dir);
    let first_g = generation.g;
    let inbox = "/v1/run-summaries?pending_decisions=true&limit=20";
    let running = "/v1/run-summaries?state=queued,running,verifying&limit=20";
    let recent = "/v1/run-summaries?terminal_only=true&limit=5";
    let history = "/v1/run-summaries";
    let empty = json!({ "data": { "items": [], "has_more": false } });
    let partial = json!({ "data": { "items": [], "has_more": true, "next_cursor": "abc" } });
    api.reply(inbox, Reply::Json(200, partial));
    for path in [running, recent, history] {
        api.reply(path, Reply::Json(200, empty.clone()));
    }
    with_window(&root, bridge_context(), generation, move |page| {
        listen(&page, SUMMARIES);
        let polls = || -> Vec<String> {
            let requests = api.take_requests().into_iter();
            requests
                .filter(|r| r.contains("/v1/run-summaries"))
                .collect()
        };
        std::thread::sleep(QUIET);
        assert_eq!(polls(), Vec::<String>::new(), "no visible surface");

        let home = json!([
            "inbox_badge",
            "home_needs_you",
            "home_running",
            "home_recent"
        ]);
        page.ok("surfaces_set", json!({ "surfaces": home, "visible": true }));
        until("three first pages", || {
            received(&page, SUMMARIES).len() == 3
        });
        let mut first = polls();
        first.sort();
        let mut expected: Vec<String> = [inbox, recent, running]
            .iter()
            .map(|path| format!("GET {path}"))
            .collect();
        expected.sort();
        assert_eq!(first, expected, "one request per query");
        let badge = summaries(&page, "inbox").remove(0);
        assert_eq!(badge["count"], 0);
        assert_eq!(badge["partial"], true);
        assert_eq!(badge["g"], first_g);

        // An unchanged page is not emitted again.
        page.ok(
            "surfaces_set",
            json!({ "surfaces": home, "visible": true, "refresh": true }),
        );
        until("the refresh", || polls().len() == 3);
        std::thread::sleep(QUIET);
        assert_eq!(received(&page, SUMMARIES).len(), 3);

        // A hidden window polls nothing, also on an explicit refresh.
        page.ok(
            "surfaces_set",
            json!({ "surfaces": home, "visible": false }),
        );
        polls();
        page.ok(
            "surfaces_set",
            json!({ "surfaces": home, "visible": false, "refresh": true }),
        );
        std::thread::sleep(QUIET);
        assert_eq!(polls(), Vec::<String>::new());

        // History reads its default first page on entry.
        page.ok(
            "surfaces_set",
            json!({ "surfaces": ["history"], "visible": true }),
        );
        until("history", || summaries(&page, "history").len() == 1);
        assert_eq!(polls(), [format!("GET {history}")]);

        // An attach failure pauses every query until a new generation.
        let refused =
            json!({ "error": { "code": "invalid_credential", "message": "no", "details": {} } });
        api.reply(inbox, Reply::Json(401, refused));
        let badge_only = json!({ "surfaces": ["inbox_badge"], "visible": true, "refresh": true });
        page.ok("surfaces_set", badge_only.clone());
        until("disconnected", || {
            page.ok("attach_get", json!({}))["state"] == "disconnected"
        });
        polls();
        page.ok("surfaces_set", badge_only);
        std::thread::sleep(QUIET);
        assert_eq!(polls(), Vec::<String>::new(), "paused");

        let changed = json!({ "data": { "items": [], "has_more": false } });
        api.reply(inbox, Reply::Json(200, changed));
        let view = page.ok("attach_retry", json!({}));
        assert_eq!(view["state"], "attached", "{view}");
        let g = view["g"].as_u64().unwrap();
        assert!(g > first_g);
        until("the refresh of the new generation", || {
            summaries(&page, "inbox").len() == 2
        });
        let badge = summaries(&page, "inbox").remove(1);
        assert_eq!(badge["g"], g);
        assert_eq!(badge["partial"], false);
        page.assert_no_secret(&api.discovery);
    });
}

/// While generation `g` is still current, an in-place client rediscovery on `get_run` must not
/// classify the run as terminal or emit a foreign snapshot under the old `g`.
fn watch_in_place_rediscovery(dir: &Path) {
    let scope = notes(dir);
    let runtime = Runtime::new().unwrap();
    let root = dir.join("data");
    let first = runtime
        .block_on(start_service_with_metrics(
            &root,
            ListenerMetrics::default(),
        ))
        .unwrap();
    let generation = runtime.block_on(async {
        let generation = attach(&root).await;
        register(&generation.client, &scope).await;
        generation
    });
    let (first_g, first_instance) = (generation.g, generation.instance_id);
    let handle: Handle = runtime.handle().clone();
    let connect_root = root.clone();
    let service_root = root.clone();
    with_bridge(
        &root.clone(),
        bridge_context(),
        Bridge::new(generation),
        move |page| {
            listen(&page, WATCH);
            listen(&page, ATTACH);
            page.ok(
                "surfaces_set",
                json!({ "surfaces": ["home_running"], "visible": true }),
            );
            let tester = handle.block_on(ApiClient::connect(&connect_root)).unwrap();
            let run_id = handle.block_on(waiting_run(&tester, "live:inplace"));
            page.ok("watch_open", json!({ "run_id": run_id }));
            until("initial snapshot", || {
                !of_run(&page, run_id, "snapshot").is_empty()
            });
            let cursor = of_run(&page, run_id, "snapshot")[0]["data"]["cursor_seq"]
                .as_i64()
                .unwrap();
            assert_eq!(of_run(&page, run_id, "snapshot")[0]["g"], first_g);

            handle.block_on(first.shutdown()).unwrap();
            let second = handle
                .block_on(start_service_with_metrics(
                    &service_root,
                    ListenerMetrics::default(),
                ))
                .unwrap();
            until("recovering on the old generation", || {
                of_run(&page, run_id, "state")
                    .iter()
                    .any(|e| e["state"] == "recovering" && e["g"] == first_g)
            });
            assert!(
                of_run(&page, run_id, "closed").is_empty(),
                "must not close under the drifted read"
            );
            let snaps = of_run(&page, run_id, "snapshot");
            assert_eq!(snaps.len(), 1, "no foreign snapshot under old g: {snaps:?}");
            until("reattach to the replacement runner", || {
                let view = page.ok("attach_get", json!({}));
                view["state"] == "attached"
                    && view["g"].as_u64().unwrap() > first_g
                    && view["instance_id"] != json!(first_instance)
                    && view["instance_id"] == json!(second.instance_id)
            });
            let g = page.ok("attach_get", json!({}))["g"].as_u64().unwrap();
            handle.block_on(finish_run(&tester, run_id));
            until("watch completes on the new generation", || {
                !of_run(&page, run_id, "closed").is_empty()
            });
            assert!(of_run(&page, run_id, "event").iter().all(|e| e["g"] == g));
            assert!(
                of_run(&page, run_id, "event")
                    .iter()
                    .all(|e| e["data"]["seq"].as_i64().unwrap() > cursor),
                "cursor preserved across reattach"
            );
            handle.block_on(second.shutdown()).unwrap();
        },
    );
}

/// Summary polling must not publish a page under the old `g` after in-place client rediscovery.
fn poll_in_place_rediscovery(dir: &Path) {
    let runtime = Runtime::new().unwrap();
    let root = dir.join("data");
    runtime.block_on(prepare_profile(&root));
    let profile_id = profile_id_from_root(&root);
    let api_a = runtime.block_on(ApiFixture::start(profile_id));
    write_protected_discovery(&root, &api_a.discovery);
    let generation = runtime.block_on(attach(&root));
    let first_g = generation.g;
    let api_b = runtime.block_on(ApiFixture::start(profile_id));
    let inbox = "/v1/run-summaries?pending_decisions=true&limit=20";
    let page_b = json!({ "data": { "items": [], "has_more": true, "next_cursor": "b-page" } });
    let empty = json!({ "data": { "items": [], "has_more": false } });
    api_a.reply(inbox, Reply::Drop);
    api_b.reply(inbox, Reply::Json(200, page_b.clone()));
    for path in [
        "/v1/run-summaries?state=queued,running,verifying&limit=20",
        "/v1/run-summaries?terminal_only=true&limit=5",
        "/v1/run-summaries",
    ] {
        api_a.reply(path, Reply::Json(200, empty.clone()));
        api_b.reply(path, Reply::Json(200, empty.clone()));
    }
    write_protected_discovery(&root, &api_b.discovery);
    with_window(&root, bridge_context(), generation, move |page| {
        listen(&page, SUMMARIES);
        listen(&page, ATTACH);
        let before = received(&page, SUMMARIES).len();
        page.ok(
            "surfaces_set",
            json!({ "surfaces": ["inbox_badge"], "visible": true }),
        );
        until("reattach after drift", || {
            page.ok("attach_get", json!({}))["g"]
                .as_u64()
                .is_some_and(|g| g > first_g)
        });
        let new_g = page.ok("attach_get", json!({}))["g"].as_u64().unwrap();
        page.ok(
            "surfaces_set",
            json!({ "surfaces": ["inbox_badge"], "visible": true, "refresh": true }),
        );
        until("inbox on the new generation", || {
            summaries(&page, "inbox")
                .iter()
                .any(|e| e["g"].as_u64() == Some(new_g))
        });
        let mut saw_old_g = false;
        for event in received(&page, SUMMARIES).iter().skip(before) {
            if event["g"] == first_g {
                saw_old_g = true;
            }
        }
        assert!(
            !saw_old_g,
            "drifted fetch must not publish under the old generation"
        );
        let inbox = summaries(&page, "inbox")
            .into_iter()
            .find(|e| e["g"].as_u64() == Some(new_g))
            .unwrap();
        assert_eq!(inbox["partial"], true);
        page.assert_no_secret(&api_a.discovery);
        page.assert_no_secret(&api_b.discovery);
    });
}

/// Same-profile attach bumps `attached.g` before `claim_pending` moves `task_g`. An old task
/// must not advance the cursor or close the watch for the new generation.
fn watch_attach_before_claim(dir: &Path) {
    let scope = notes(dir);
    let runtime = Runtime::new().unwrap();
    let root = dir.join("data");
    let service = runtime
        .block_on(start_service_with_metrics(
            &root,
            ListenerMetrics::default(),
        ))
        .unwrap();
    let generation = runtime.block_on(async {
        let generation = attach(&root).await;
        register(&generation.client, &scope).await;
        generation
    });
    let first_g = generation.g;
    let handle: Handle = runtime.handle().clone();
    let connect_root = root.clone();
    with_bridge(
        &root.clone(),
        bridge_context(),
        Bridge::new(generation),
        move |page| {
            listen_ordered(&page, WATCH, "watch");
            listen_ordered(&page, ATTACH, "attach");
            let tester = handle.block_on(ApiClient::connect(&connect_root)).unwrap();
            let run_id = handle.block_on(waiting_run(&tester, "live:claim"));
            page.ok("watch_open", json!({ "run_id": run_id }));
            until("initial snapshot", || {
                !of_run(&page, run_id, "snapshot").is_empty()
            });
            let cursor = of_run(&page, run_id, "snapshot")[0]["data"]["cursor_seq"]
                .as_i64()
                .unwrap();
            let gen2 = handle.block_on(attach(&connect_root));
            assert!(gen2.g > first_g);
            page.app().state::<Bridge>().attach(gen2);
            until("attach notification for the new generation", || {
                timeline(&page).iter().any(|e| {
                    e["ch"] == "attach" && e["payload"]["g"].as_u64().is_some_and(|g| g > first_g)
                })
            });
            let attach_at = timeline(&page)
                .iter()
                .position(|e| {
                    e["ch"] == "attach" && e["payload"]["g"].as_u64().is_some_and(|g| g > first_g)
                })
                .expect("attach index");
            handle.block_on(finish_run(&tester, run_id));
            let new_g = page.ok("attach_get", json!({}))["g"].as_u64().unwrap();
            assert!(new_g > first_g);
            until("watch completes on the new generation", || {
                of_run(&page, run_id, "closed")
                    .iter()
                    .any(|e| e["g"].as_u64() == Some(new_g))
            });
            let truth = handle.block_on(events_after(&tester, run_id, cursor));
            assert!(
                !truth.is_empty(),
                "runner must retain events after the snapshot cursor"
            );
            let delivered: Vec<i64> = of_run(&page, run_id, "event")
                .into_iter()
                .filter(|e| e["g"].as_u64() == Some(new_g))
                .map(|e| e["data"]["seq"].as_i64().unwrap())
                .collect();
            assert_eq!(
                delivered, truth,
                "replacement watch must deliver every retained event exactly once"
            );
            for entry in timeline(&page).iter().skip(attach_at) {
                let payload = &entry["payload"];
                if entry["ch"] == "watch"
                    && payload["run_id"] == json!(run_id)
                    && payload["g"].as_u64() == Some(first_g)
                    && payload["kind"] == "event"
                {
                    let seq = payload["data"]["seq"].as_i64().unwrap_or(0);
                    panic!("old generation published event {seq} after attach: {payload}");
                }
            }
            let first_seq = truth[0];
            let first_new = timeline(&page)
                .iter()
                .position(|e| {
                    e["ch"] == "watch"
                        && e["payload"]["run_id"] == json!(run_id)
                        && e["payload"]["g"].as_u64() == Some(new_g)
                        && e["payload"]["kind"] == "event"
                        && e["payload"]["data"]["seq"].as_i64() == Some(first_seq)
                })
                .expect("first retained event on the replacement generation");
            assert!(
                attach_at < first_new,
                "attach must queue before the first post-cursor watch event"
            );
            handle.block_on(service.shutdown()).unwrap();
        },
    );
}
