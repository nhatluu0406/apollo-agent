use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use apollo_client::connect::ApiClient;
use apollo_core::wire::{RegisterProject, RegisterSource};
use apollo_desktop::{AttachGeneration, Bridge};
use apollo_service::api::{FixtureHooks, MutationFaultControl, MutationFaultKind};
use apollo_service::bootstrap::{start_service_with_metrics, ListenerMetrics, RunningService};
use serde_json::{json, Value};
use tauri::Manager;
use tokio::runtime::Runtime;
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::common::api_fixture::{ApiFixture, Reply};
use crate::common::native::{own_dialogs, FileDialog};
use crate::common::{prepare_profile, profile_id_from_root, write_protected_discovery};
use crate::page::{
    attach, attached_to_fixture, bridge_context, second_window, with_bridge, Page, Scenario,
};

pub const ALL: &[Scenario] = &[
    ("v6_picks_come_from_the_native_dialog", native_picks),
    ("v6_an_expired_pick_registers_nothing", expired_pick),
    ("v6_invalid_mutations_send_no_request", invalid_arguments),
    ("v6_concurrent_sends_are_one_request", concurrent_sends),
    ("v6_a_lost_submit_waits_for_the_owner", lost_submit),
    ("v6_custody_stays_with_its_profile", profile_switch),
    ("v6_targeted_mutations_keep_core_rules", targeted_mutations),
    ("v11_mutation_failures_are_typed", typed_failures),
    ("v11_rust_rejects_a_second_window", second_window_rejected),
];

/// Long enough for an automatic resend to show up.
const QUIET: Duration = Duration::from_millis(1200);

fn submit(goal: &str, sources: Value) -> Value {
    let payload = json!({ "project_id": "policies", "goal": goal, "source_ids": sources });
    json!({ "kind": "submit", "payload": payload })
}

fn retry(run_id: &Value) -> Value {
    json!({ "kind": "retry", "payload": { "run_id": run_id } })
}

/// Create an intent and return the argument that names it.
fn create(page: &Page, args: Value) -> Value {
    let view = page.ok("intent_create", args);
    assert_eq!(view["state"], "ready", "{view}");
    json!({ "intent_id": view["intent_id"] })
}

fn states(page: &Page) -> Vec<String> {
    let intents = page.ok("intent_list", json!({}));
    let intents = intents.as_array().unwrap().iter();
    intents
        .map(|intent| intent["state"].as_str().unwrap().to_string())
        .collect()
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !done() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Two Markdown notes with different retention, and a file that is not Markdown.
fn notes(dir: &Path) -> PathBuf {
    let scope = dir.join("Tài liệu");
    std::fs::create_dir(&scope).unwrap();
    for (name, text) in [
        ("old.md", "# Policy v1\n\nRetention: 30 days\n"),
        ("new.md", "# Chính sách v2\n\nRetention: 90 days\n"),
        ("table.csv", "a,b\n"),
    ] {
        std::fs::write(scope.join(name), text).unwrap();
    }
    scope
}

/// A real runner in this process.
fn real_runner(dir: &Path, hooks: FixtureHooks) -> (Runtime, PathBuf, RunningService) {
    let runtime = Runtime::new().unwrap();
    let root = dir.join("data");
    let metrics = ListenerMetrics {
        fixture_hooks: hooks,
        ..Default::default()
    };
    let service = runtime
        .block_on(start_service_with_metrics(&root, metrics))
        .unwrap();
    (runtime, root, service)
}

async fn register(client: &ApiClient, scope: &Path) {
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
}

fn native_picks(dir: &Path) {
    let scope = notes(dir);
    let (runtime, root, service) = real_runner(dir, FixtureHooks::default());
    let generation = runtime.block_on(attach(&root));
    let discovery = generation.client.discovery();
    let bridge = Bridge::new(generation);
    with_bridge(&root, bridge_context(), bridge, move |page| {
        let project = json!({ "project_id": "policies" });

        // Cancelled dialogs are empty results. Only one dialog opens at a time.
        let folder = page.start_invoke("pick_folder", json!({}));
        let dialog = FileDialog::wait();
        let busy = page.error("pick_sources", project.clone());
        assert_eq!(busy["code"], "invalid_request");
        assert_eq!(own_dialogs().len(), 1);
        dialog.cancel();
        assert_eq!(page.answer(folder), json!({ "ok": null }));
        let files = page.start_invoke("pick_sources", project.clone());
        FileDialog::wait().cancel();
        assert_eq!(page.answer(files), json!({ "ok": [] }));

        let pick_files = |names: &str| {
            let files = page.start_invoke("pick_sources", project.clone());
            FileDialog::wait().choose(names);
            page.answer(files)
        };
        let folder = page.start_invoke("pick_folder", json!({}));
        FileDialog::wait().choose(scope.to_str().unwrap());
        let pick = page.answer(folder)["ok"].take();
        let fields: Vec<_> = pick.as_object().unwrap().keys().cloned().collect();
        assert_eq!(fields, ["display_name", "display_path", "pick_id"]);
        assert_eq!(pick["display_name"], "Tài liệu");
        let shown = pick["display_path"].as_str().unwrap();
        assert!(shown.ends_with("\\Tài liệu"), "{shown}");
        let home = std::env::var("USERPROFILE").unwrap();
        assert!(!shown.contains(&home), "{shown}");

        // The pick alone grants nothing. Registration names it and Rust supplies the path.
        let args = json!({ "kind": "register_project", "payload":
            { "project_id": "policies", "pick_id": pick["pick_id"], "grant_read": true } });
        let intent = create(&page, args);
        let none = json!({ "projects": [] });
        assert_eq!(page.data("projects_list", json!({})), none);
        let sent = page.ok("intent_send", intent.clone());
        assert_eq!(sent["state"], "settled", "{sent}");
        assert_eq!(sent["data"]["replayed"], false);
        let record = page.data("project_get", project.clone());
        // A source path is stored relative to its project folder.
        let same = |stored: &Value, chosen: &Path| {
            let stored = scope.join(stored.as_str().unwrap());
            let stored = std::fs::canonicalize(stored).unwrap();
            assert_eq!(stored, std::fs::canonicalize(chosen).unwrap());
        };
        same(&record["scope_root"], &scope);
        page.ok("intent_discard", intent);

        let source = |id: &str, pick: &Value| {
            json!({ "kind": "register_source", "payload": { "project_id": "policies",
                "source_id": id, "pick_id": pick["pick_id"], "grant_read": true } })
        };
        let wrong = page.error("intent_create", source("old", &pick));
        assert_eq!(wrong["code"], "invalid_request", "a folder is not a source");
        let csv = pick_files(scope.join("table.csv").to_str().unwrap());
        assert_eq!(csv["err"]["code"], "invalid_request", "{csv}");
        let quoted = |name: &str| format!("\"{}\"", scope.join(name).display());
        let picked = pick_files(&format!("{} {}", quoted("old.md"), quoted("new.md")));
        let picked = picked["ok"].as_array().unwrap().clone();
        assert_eq!(picked.len(), 2, "{picked:?}");
        for pick in &picked {
            let file = pick["display_name"].as_str().unwrap();
            let id = file.trim_end_matches(".md");
            let intent = create(&page, source(id, pick));
            let sent = page.ok("intent_send", intent);
            assert_eq!(sent["state"], "settled", "{sent}");
            let args = json!({ "project_id": "policies", "source_id": id });
            same(
                &page.data("source_get", args)["path"],
                &scope.join(format!("{id}.md")),
            );
        }
        let mut other = source("old", &picked[0]);
        other["payload"]["project_id"] = json!("elsewhere");
        let other = page.error("intent_create", other);
        assert_eq!(other["code"], "invalid_request", "a pick keeps its project");
        page.assert_no_secret(&discovery);
    });
    runtime.block_on(service.shutdown()).unwrap();
}

fn expired_pick(dir: &Path) {
    let (_runtime, root, api, generation) = attached_to_fixture(dir);
    let scope = notes(dir);
    let bridge = Bridge::new(generation).with_pick_lifetime(Duration::from_secs(1));
    with_bridge(&root, bridge_context(), bridge, move |page| {
        let register = |pick_id: &Value| {
            json!({ "kind": "register_project", "payload":
                { "project_id": "policies", "pick_id": pick_id, "grant_read": true } })
        };
        let folder = page.start_invoke("pick_folder", json!({}));
        FileDialog::wait().choose(scope.to_str().unwrap());
        let pick = page.answer(folder)["ok"]["pick_id"].take();
        create(&page, register(&pick));
        std::thread::sleep(Duration::from_millis(1100));
        for pick_id in [pick, json!(Uuid::new_v4())] {
            let error = page.error("intent_create", register(&pick_id));
            assert_eq!(error["code"], "pick_expired", "{error}");
            assert_eq!(error["disposition"], "rejected");
        }
        assert_eq!(states(&page), ["ready"]);
        assert_eq!(api.take_requests(), Vec::<String>::new());
        assert_eq!(api.take_connections(), 0);
    });
}

fn invalid_arguments(dir: &Path) {
    let (_runtime, root, api, mut generation) = attached_to_fixture(dir);
    generation.capabilities.limits.max_request_bytes = 20_000;
    let bridge = Bridge::new(generation);
    with_bridge(&root, bridge_context(), bridge, move |page| {
        let id = Uuid::new_v4();
        let path = "C:\\Windows";
        let with = |mut base: Value, pointer: &str, name: &str, value: Value| {
            base.pointer_mut(pointer).unwrap()[name] = value;
            base
        };
        let good = submit("Compare", json!(["old"]));
        let project = json!({ "kind": "register_project", "payload":
            { "project_id": "p", "pick_id": id, "grant_read": true } });
        let source = json!({ "kind": "register_source", "payload":
            { "project_id": "p", "source_id": "s", "pick_id": id, "grant_read": true } });
        let answer = json!({ "run_id": id, "decision_id": id, "response": { "action": "deny" } });
        let create = "intent_create";
        let cases = [
            // The renderer can name neither a key nor a path.
            (
                create,
                with(good.clone(), "", "idempotency_key", json!("k")),
            ),
            (create, with(good.clone(), "", "key", json!("k"))),
            (
                create,
                with(good.clone(), "/payload", "idempotency_key", json!("k")),
            ),
            (
                create,
                with(project.clone(), "/payload", "scope_root", json!(path)),
            ),
            (
                create,
                with(project.clone(), "/payload", "path", json!(path)),
            ),
            (
                create,
                with(project.clone(), "/payload", "pick_id", json!(path)),
            ),
            (
                create,
                with(source.clone(), "/payload", "path", json!(path)),
            ),
            (
                create,
                with(source.clone(), "/payload", "pick_id", json!(null)),
            ),
            (
                create,
                json!({ "kind": "retry", "payload": { "run_id": id, "key": "k" } }),
            ),
            (
                "intent_send",
                json!({ "intent_id": id, "idempotency_key": "k" }),
            ),
            ("intent_send", json!({ "intent_id": id, "payload": {} })),
            ("run_stop", json!({ "run_id": id, "idempotency_key": "k" })),
            ("pick_folder", json!({ "path": path })),
            ("pick_folder", json!({ "default_path": path })),
            (
                "pick_sources",
                json!({ "project_id": "p", "paths": [path] }),
            ),
            // Shapes and limits.
            (create, json!({})),
            (create, json!([])),
            (create, json!({ "kind": "shutdown", "payload": {} })),
            (create, json!({ "kind": "submit" })),
            (
                create,
                with(good.clone(), "/payload", "execution", json!({})),
            ),
            (create, with(good.clone(), "/payload", "goal", json!(""))),
            (
                create,
                with(good.clone(), "/payload", "goal", json!("a".repeat(8193))),
            ),
            (
                create,
                with(good.clone(), "/payload", "source_ids", json!([])),
            ),
            (
                create,
                with(
                    good.clone(),
                    "/payload",
                    "source_ids",
                    json!(["a", "b", "c"]),
                ),
            ),
            (
                create,
                with(good.clone(), "/payload", "source_ids", json!(["a", "a"])),
            ),
            (
                create,
                with(good.clone(), "/payload", "source_ids", json!(["../a"])),
            ),
            (
                create,
                with(good.clone(), "/payload", "project_id", json!("a/b")),
            ),
            (
                create,
                json!({ "kind": "retry", "payload": { "run_id": "x" } }),
            ),
            (create, with(project, "/payload", "project_id", json!(".."))),
            (create, with(source, "/payload", "source_id", json!("a?b"))),
            ("intent_send", json!({})),
            ("intent_send", json!({ "intent_id": "x" })),
            ("intent_list", json!({ "all": true })),
            ("intent_discard", json!({ "intent_id": 1 })),
            ("run_stop", json!({ "run_id": format!("{id}/retry") })),
            (
                "decision_answer",
                json!({ "run_id": id, "decision_id": id }),
            ),
            (
                "decision_answer",
                with(answer.clone(), "/response", "option_id", json!("a")),
            ),
            (
                "decision_answer",
                with(answer.clone(), "/response", "action", json!("select")),
            ),
            (
                "decision_answer",
                with(answer, "/response", "action", json!("approve")),
            ),
            ("project_revoke", json!({ "project_id": "a/b" })),
            ("source_revoke", json!({ "project_id": "p" })),
            ("pick_sources", json!({})),
        ];
        for (command, args) in cases {
            let error = page.error(command, args.clone());
            let shown = format!(
                "{command} {}",
                &args.to_string()[..60.min(args.to_string().len())]
            );
            assert_eq!(error["code"], "invalid_request", "{shown}: {error}");
            assert_eq!(error["disposition"], "rejected");
        }
        for command in ["intent_send", "intent_discard"] {
            let error = page.error(command, json!({ "intent_id": id }));
            assert_eq!(error["code"], "intent_unknown");
        }
        assert_eq!(states(&page), Vec::<String>::new());
        assert_eq!(own_dialogs().len(), 0);

        // Within the character limit and still too long for `limits.max_request_bytes`.
        let goal = with(good.clone(), "/payload", "goal", json!("ệ".repeat(8000)));
        assert_eq!(page.error(create, goal)["code"], "invalid_request");
        assert_eq!(api.take_requests(), Vec::<String>::new());
        assert_eq!(api.take_connections(), 0);

        // Creating an intent is local. The same log sees the one request of a send.
        let intent = page.ok(create, good);
        assert_eq!(api.take_connections(), 0);
        let answer = page.ok("intent_send", json!({ "intent_id": intent["intent_id"] }));
        assert_eq!(answer["error"]["code"], "not_found", "{answer}");
        assert_eq!(api.take_requests(), ["POST /v1/tasks"]);
    });
}

fn concurrent_sends(dir: &Path) {
    let (_runtime, root, api, generation) = attached_to_fixture(dir);
    let g = generation.g;
    let bridge = Bridge::new(generation);
    with_bridge(&root, bridge_context(), bridge, move |page| {
        let receipt =
            json!({ "task_id": Uuid::new_v4(), "run_id": Uuid::new_v4(), "replayed": false });
        let gate = Arc::new(Semaphore::new(0));
        let hold = |reply: Reply| {
            api.reply("/v1/tasks", Reply::Hold(gate.clone(), Box::new(reply)));
        };
        hold(Reply::Json(200, json!({ "data": receipt })));
        let args = submit("So sánh hai chính sách", json!(["old", "new"]));
        let intent = create(&page, args.clone());

        let sends: Vec<_> = (0..4)
            .map(|_| page.start_invoke("intent_send", intent.clone()))
            .collect();
        until("the first request", || api.posts().len() == 1);
        assert_eq!(states(&page), ["sending"]);
        let busy = page.error("intent_discard", intent.clone());
        assert_eq!(busy["code"], "invalid_request");
        // Other commands keep working, so no shared state waits for the request.
        page.data("projects_list", json!({}));
        create(&page, submit("Another", json!(["old"])));
        std::thread::sleep(QUIET);
        assert_eq!(api.posts().len(), 1);
        for send in &sends {
            assert!(page.eval(&format!("window.__t[{send}] ?? null")).is_null());
        }

        // The renderer reloads while the request is in flight, then asks again.
        page.reload();
        assert_eq!(states(&page), ["sending", "ready"]);
        let joined = page.start_invoke("intent_send", intent.clone());
        std::thread::sleep(QUIET);
        gate.add_permits(10);
        let expected = json!({ "g": g, "intent_id": intent["intent_id"], "state": "settled",
            "data": receipt });
        assert_eq!(page.answer(joined)["ok"], expected);
        let listed = page.ok("intent_list", json!({}));
        assert_eq!(listed[0]["result"], expected);
        // A settled intent answers from memory until the renderer discards it.
        assert_eq!(page.ok("intent_send", intent.clone()), expected);
        assert_eq!(api.posts().len(), 1);
        page.ok("intent_discard", intent.clone());
        let gone = page.error("intent_send", intent);
        assert_eq!(gone["code"], "intent_unknown");

        let sent = api.posts().remove(0);
        assert_eq!(sent.body, args["payload"]);
        let key = sent.idempotency_key.unwrap();
        assert!(Uuid::parse_str(key.strip_prefix("d1-").unwrap()).is_ok());
        page.assert_never_seen(&key);

        // Callers that joined a lost request share its uncertainty. Nobody sends again.
        api.take_requests();
        gate.forget_permits(100);
        hold(Reply::Drop);
        let intent = create(&page, args);
        let sends: Vec<_> = (0..3)
            .map(|_| page.start_invoke("intent_send", intent.clone()))
            .collect();
        until("the lost request", || api.posts().len() == 1);
        std::thread::sleep(QUIET);
        gate.add_permits(10);
        for send in sends {
            let lost = page.answer(send);
            assert_eq!(lost["ok"]["state"], "unknown", "{lost}");
        }
        assert_eq!(api.posts().len(), 1);
    });
}

fn lost_submit(dir: &Path) {
    let scope = notes(dir);
    let posts = Arc::new(AtomicUsize::new(0));
    let fault = Arc::new(MutationFaultControl::new(
        MutationFaultKind::DropAfterCommit,
    ));
    fault.disarm();
    let hooks = FixtureHooks {
        post_tasks_counter: Some(posts.clone()),
        mutation_fault: Some(fault.clone()),
        ..Default::default()
    };
    let (runtime, root, service) = real_runner(dir, hooks);
    let generation = runtime.block_on(async {
        let generation = attach(&root).await;
        register(&generation.client, &scope).await;
        generation
    });
    let bridge = Bridge::new(generation);
    with_bridge(&root, bridge_context(), bridge, move |page| {
        let sent = || posts.load(Ordering::SeqCst);
        let runs = || page.data("run_summaries_list", json!({}))["items"].take();
        let intent = create(&page, submit("Compare retention", json!(["old", "new"])));
        fault.arm();
        let lost = page.ok("intent_send", intent.clone());
        assert_eq!(lost["state"], "unknown", "{lost}");
        assert_eq!(lost["error"]["code"], "transport_interrupted");
        assert_eq!(lost["error"]["disposition"], "unknown");
        assert_eq!(lost["error"]["details"], json!({}));
        assert_eq!(sent(), 1);

        // Neither a reload nor later traffic repeats the request.
        page.reload();
        let listed = page.ok("intent_list", json!({}));
        assert_eq!(listed[0]["intent_id"], intent["intent_id"]);
        assert_eq!(listed[0]["state"], "unknown");
        assert_eq!(listed[0]["summary"]["goal"], "Compare retention");
        let admitted = runs();
        assert_eq!(admitted.as_array().unwrap().len(), 1, "it did commit");
        std::thread::sleep(QUIET);
        assert_eq!(sent(), 1);

        // Only the owner's repeat reaches the runner, and it returns the original receipt.
        let repeat = page.ok("intent_send", intent.clone());
        assert_eq!(repeat["state"], "settled", "{repeat}");
        assert_eq!(repeat["data"]["replayed"], true);
        assert_eq!(repeat["data"]["run_id"], admitted[0]["run_id"]);
        assert_eq!(repeat["data"]["task_id"], admitted[0]["task_id"]);
        assert_eq!(sent(), 2);
        assert_eq!(runs().as_array().unwrap().len(), 1);

        // The same loss, given up by the owner.
        let intent = create(&page, submit("Compare again", json!(["old", "new"])));
        fault.arm();
        assert_eq!(page.ok("intent_send", intent.clone())["state"], "unknown");
        page.ok("intent_discard", intent);
        std::thread::sleep(QUIET);
        assert_eq!(states(&page), ["settled"]);
        assert_eq!(sent(), 3);
    });
    runtime.block_on(service.shutdown()).unwrap();
}

fn profile_switch(dir: &Path) {
    let (runtime, root, first, generation) = attached_to_fixture(dir);
    let scope = notes(dir);
    let handle = runtime.handle().clone();
    let window_root = root.clone();
    let other_root = dir.join("other-data");
    let bridge = Bridge::new(generation);
    with_bridge(&window_root, bridge_context(), bridge, move |page| {
        // Start a runner fixture for `root` and attach the open window to it.
        let runner = |root: &Path| -> (ApiFixture, AttachGeneration) {
            handle.block_on(async {
                let api = ApiFixture::start(profile_id_from_root(root)).await;
                write_protected_discovery(root, &api.discovery);
                (api, attach(root).await)
            })
        };
        let switch = |generation: AttachGeneration| page.app().state::<Bridge>().attach(generation);
        let receipt =
            json!({ "task_id": Uuid::new_v4(), "run_id": Uuid::new_v4(), "replayed": true });
        let admitted = Reply::Json(200, json!({ "data": receipt }));
        let pick_folder = || page.start_invoke("pick_folder", json!({}));
        let register = |pick: &Value| {
            json!({ "kind": "register_project", "payload":
                { "project_id": "p", "pick_id": pick["pick_id"], "grant_read": true } })
        };

        first.reply("/v1/tasks", Reply::Drop);
        let lost = create(&page, submit("Compare", json!(["old"])));
        create(&page, submit("Not sent", json!(["old"])));
        assert_eq!(page.ok("intent_send", lost.clone())["state"], "unknown");
        let original = first.posts().remove(0);
        let picked = pick_folder();
        FileDialog::wait().choose(scope.to_str().unwrap());
        let pick = page.answer(picked)["ok"].take();

        // The runner restarted on the same profile: everything stays, nothing is sent.
        let (second, generation) = runner(&root);
        let g = generation.g;
        second.reply("/v1/tasks", admitted.clone());
        switch(generation);
        page.reload();
        assert_eq!(states(&page), ["unknown", "ready"]);
        std::thread::sleep(QUIET);
        assert!(second.posts().is_empty());
        let repeat = page.ok("intent_send", lost.clone());
        assert_eq!(repeat["state"], "settled", "{repeat}");
        assert_eq!(repeat["g"], g);
        assert_eq!(second.posts(), [original]);
        create(&page, register(&pick));

        // Another profile starts empty. Its runner never sees the earlier work.
        handle.block_on(prepare_profile(&other_root));
        let (other, generation) = runner(&other_root);
        let other_g = generation.g;
        switch(generation);
        assert_eq!(states(&page), Vec::<String>::new());
        let error = page.error("intent_send", lost);
        assert_eq!(error["code"], "intent_unknown");
        let error = page.error("intent_create", register(&pick));
        assert_eq!(error["code"], "pick_expired");
        assert!(other.posts().is_empty());

        // A request in flight finishes on the runner that got it and leaves nothing behind.
        let gate = Arc::new(Semaphore::new(0));
        other.reply("/v1/tasks", Reply::Hold(gate.clone(), Box::new(admitted)));
        let intent = create(&page, submit("In flight", json!(["old"])));
        let sending = page.start_invoke("intent_send", intent);
        until("the request in flight", || other.posts().len() == 1);
        let choosing = pick_folder();
        let dialog = FileDialog::wait();
        let back = handle.block_on(attach(&root));
        second.take_requests();
        switch(back);
        gate.add_permits(1);
        let finished = page.answer(sending)["ok"].take();
        assert_eq!(finished["state"], "settled", "{finished}");
        assert_eq!(finished["g"], other_g);
        assert_eq!(states(&page), Vec::<String>::new());
        // The folder was chosen for the profile that was on screen before.
        dialog.choose(scope.to_str().unwrap());
        assert_eq!(page.answer(choosing)["err"]["code"], "pick_expired");
        assert!(second.posts().is_empty());
        assert_eq!(other.posts().len(), 1);
    });
}

fn targeted_mutations(dir: &Path) {
    let scope = notes(dir);
    let (runtime, root, service) = real_runner(dir, FixtureHooks::default());
    let generation = runtime.block_on(async {
        let generation = attach(&root).await;
        register(&generation.client, &scope).await;
        generation
    });
    let bridge = Bridge::new(generation);
    with_bridge(&root, bridge_context(), bridge, move |page| {
        let send = |args: Value| page.ok("intent_send", create(&page, args));
        let run = |run_id: &Value| page.data("run_get", json!({ "run_id": run_id }));
        let waiting = || {
            let sent = send(submit("Compare", json!(["old"])));
            let run_id = sent["data"]["run_id"].clone();
            until("a decision", || {
                run(&run_id)["state"] == "waiting_for_input"
            });
            run_id
        };

        // Decision: a repeat returns the receipt, a different answer is a conflict.
        let answered = waiting();
        let decision = run(&answered)["decision"].take();
        let answer = |response: Value| {
            json!({ "run_id": answered, "decision_id": decision["decision_id"],
                "response": response })
        };
        let select = json!({ "action": "select", "option_id": "new" });
        let receipt = page.data("decision_answer", answer(select.clone()));
        assert_eq!(receipt["replayed"], false, "{receipt}");
        let repeat = page.data("decision_answer", answer(select));
        assert_eq!(repeat["replayed"], true, "{repeat}");
        let deny = json!({ "action": "deny" });
        let conflict = page.error("decision_answer", answer(deny.clone()));
        assert_eq!(conflict["code"], "decision_conflict", "{conflict}");
        assert_eq!(conflict["disposition"], "rejected");
        until("the report", || run(&answered)["state"] == "succeeded");

        // Stop: a terminal run answers with its snapshot and no new effect.
        let stopped = waiting();
        let target = json!({ "run_id": stopped });
        let snapshot = page.data("run_stop", target.clone());
        assert_eq!(snapshot["state"], "cancelled", "{snapshot}");
        let again = page.error("run_stop", target);
        assert_eq!(again["code"], "already_terminal");
        assert_eq!(again["disposition"], "rejected");
        assert_eq!(
            again["details"], snapshot,
            "already_terminal details must match the successful stop snapshot"
        );
        let late = page.error(
            "decision_answer",
            json!({ "run_id": stopped, "decision_id": Uuid::new_v4(), "response": deny }),
        );
        assert_eq!(late["disposition"], "rejected", "{late}");

        // Retry: a new attempt for the cancelled run, none for the succeeded one.
        let retried = send(retry(&stopped));
        assert_eq!(retried["state"], "settled", "{retried}");
        let attempt = run(&retried["data"]["run_id"]);
        assert_eq!(attempt["parent_run_id"], stopped);
        let refused = send(retry(&answered));
        assert_eq!(refused["state"], "rejected", "{refused}");
        assert_eq!(refused["error"]["code"], "already_terminal");
        assert_eq!(refused["error"]["details"]["run_id"], answered);

        // Revoke: repeating it changes nothing, and later work is refused.
        let source = json!({ "project_id": "policies", "source_id": "new" });
        let project = json!({ "project_id": "policies" });
        for (command, args) in [("source_revoke", source), ("project_revoke", project)] {
            for already in [false, true] {
                let revoked = page.data(command, args.clone());
                assert_eq!(revoked["already_revoked"], already, "{command}");
                assert_eq!(revoked["grant_active"], false);
            }
        }
        let refused = send(submit("Too late", json!(["old"])));
        assert_eq!(refused["state"], "rejected");
        assert_eq!(refused["error"]["code"], "grant_revoked");
        // Rejected intents are gone. The receipts wait for the renderer.
        assert!(states(&page).iter().all(|state| state == "settled"));
    });
    runtime.block_on(service.shutdown()).unwrap();
}

fn typed_failures(dir: &Path) {
    let (_runtime, root, api, generation) = attached_to_fixture(dir);
    let bridge = Bridge::new(generation);
    with_bridge(&root, bridge_context(), bridge, move |page| {
        let secret = api.discovery.clone();
        let leaky = format!("{} at 127.0.0.1:{}", secret.bearer_token, secret.port);
        let typed = |status: u16, code: &str| {
            let error = json!({ "code": code, "message": leaky, "details": { "note": leaky } });
            Reply::Json(status, json!({ "error": error }))
        };
        let id = Uuid::new_v4();
        let fresh = || create(&page, submit("Compare", json!(["old"])));
        let send = |intent: &Value, reply: Reply| {
            api.reply("/v1/tasks", reply);
            api.take_requests();
            let answer = page.ok("intent_send", intent.clone());
            assert_eq!(api.posts().len(), 1, "one request for one send");
            answer
        };

        // A definite refusal ends the intent. Its text is redacted.
        for (status, code) in [
            (403, "grant_revoked"),
            (404, "not_found"),
            (409, "idempotency_conflict"),
            (401, "invalid_credential"),
        ] {
            let intent = fresh();
            let answer = send(&intent, typed(status, code));
            assert_eq!(answer["state"], "rejected", "{answer}");
            assert_eq!(answer["error"]["code"], code);
            assert_eq!(answer["error"]["details"], json!({}));
            let error = page.error("intent_send", intent);
            assert_eq!(error["code"], "intent_unknown");
        }

        // These answers do not say whether the submit committed.
        let intent = fresh();
        for (reply, code) in [
            (Reply::Drop, "transport_interrupted"),
            (typed(500, "internal_error"), "internal_error"),
            (Reply::Text(502, leaky.clone()), "invalid_response"),
            (Reply::Text(200, "{".into()), "transport_interrupted"),
            (typed(503, "service_draining"), "transport_interrupted"),
            // Refused before admission, so the earlier send is still open.
            (typed(401, "invalid_credential"), "invalid_credential"),
        ] {
            let answer = send(&intent, reply);
            assert_eq!(answer["state"], "unknown", "{answer}");
            assert_eq!(answer["error"]["code"], code);
            assert_eq!(answer["error"]["disposition"], "unknown");
            assert_eq!(states(&page), ["unknown"]);
        }
        let answer = send(&intent, typed(403, "grant_revoked"));
        assert_eq!(answer["state"], "rejected", "the key was never admitted");
        assert_eq!(states(&page), Vec::<String>::new());

        // Mutations without an intent: one request each, and the same uncertainty.
        let deny = json!({ "action": "deny" });
        for (command, args, path) in [
            (
                "run_stop",
                json!({ "run_id": id }),
                format!("/v1/runs/{id}/stop"),
            ),
            (
                "decision_answer",
                json!({ "run_id": id, "decision_id": id, "response": deny }),
                format!("/v1/runs/{id}/decisions/{id}"),
            ),
            (
                "project_revoke",
                json!({ "project_id": "p" }),
                "/v1/projects/p/revoke".to_string(),
            ),
            (
                "source_revoke",
                json!({ "project_id": "p", "source_id": "s" }),
                "/v1/projects/p/sources/s/revoke".to_string(),
            ),
        ] {
            for (reply, disposition) in [
                (Reply::Drop, "unknown"),
                (Reply::Text(200, "{".into()), "unknown"),
                (typed(500, "internal_error"), "unknown"),
                (typed(404, "not_found"), "rejected"),
                (typed(401, "invalid_credential"), "unavailable"),
            ] {
                api.reply(&path, reply);
                api.take_requests();
                let error = page.error(command, args.clone());
                assert_eq!(error["disposition"], disposition, "{command}: {error}");
                let posts = api.posts();
                assert_eq!(posts.len(), 1, "{command}");
                assert_eq!(posts[0].target, format!("POST {path}"));
                assert_eq!(posts[0].idempotency_key, None);
            }
        }
        page.assert_no_secret(&secret);
    });
}

/// With a capability that names the second window, only the Rust check stands in the way.
fn second_window_rejected(dir: &Path) {
    let (_runtime, root, api, generation) = attached_to_fixture(dir);
    // Cargo runs the compiler from the workspace root, which is where this path starts.
    let context = tauri::generate_context!(
        "tests/bridge_page/tauri.conf.json",
        capabilities = ["apps/desktop/tests/read_bridge/any-window.json"]
    );
    let other_folder = dir.join("other-webview");
    with_bridge(&root, context, Bridge::new(generation), move |page| {
        let id = Uuid::new_v4();
        let intent = create(&page, submit("Compare", json!(["old"])));
        let other = second_window(&page, other_folder);
        let deny = json!({ "action": "deny" });
        for (command, args) in [
            ("pick_folder", json!({})),
            ("pick_sources", json!({ "project_id": "p" })),
            ("intent_create", submit("Compare", json!(["old"]))),
            ("intent_send", intent.clone()),
            ("intent_list", json!({})),
            ("intent_discard", intent.clone()),
            ("run_stop", json!({ "run_id": id })),
            (
                "decision_answer",
                json!({ "run_id": id, "decision_id": id, "response": deny }),
            ),
            ("project_revoke", json!({ "project_id": "p" })),
            (
                "source_revoke",
                json!({ "project_id": "p", "source_id": "s" }),
            ),
        ] {
            let error = other.error(command, args);
            assert_eq!(error["code"], "sender_rejected", "{command}: {error}");
        }
        assert_eq!(own_dialogs().len(), 0);
        assert_eq!(states(&page), ["ready"]);
        assert_eq!(api.take_requests(), Vec::<String>::new());
        assert_eq!(api.take_connections(), 0);
        page.ok("intent_send", intent);
        assert_eq!(api.take_requests(), ["POST /v1/tasks"]);
    });
}
