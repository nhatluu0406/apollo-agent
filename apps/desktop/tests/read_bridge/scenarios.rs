use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use apollo_client::profile::read_discovery;
use apollo_desktop::{launch, LaunchOptions};
use serde_json::{json, Value};
use tauri::Manager;
use tokio::runtime::Runtime;
use uuid::Uuid;

use crate::common::api_fixture::ApiFixture;
use crate::common::api_fixture::Reply;
use crate::common::stage_portable_bundle;
use crate::common::{prepare_profile, profile_id_from_root, write_protected_discovery};
use crate::page::attach;
use crate::page::{
    attached_to_fixture, bridge_context, second_window, with_window, with_window_netlog, Scenario,
};

mod netlog;
use netlog::NetLog;

pub const ALL: &[Scenario] = &[
    ("v3_reads_match_the_cli", reads_match_the_cli),
    ("v3_invalid_arguments_send_no_request", invalid_arguments),
    ("v3_failures_stay_typed_without_secrets", typed_failures),
    ("v11_shipped_window_is_contained", contained),
    ("v11_rust_rejects_a_second_window", second_window_rejected),
    ("v11_tcp_and_dns_observed_with_controls", network_observed),
    ("v3_direct_read_instance_drift", direct_read_instance_drift),
];

struct Cli {
    exe: PathBuf,
    root: PathBuf,
}

impl Cli {
    /// `line` is split on spaces. `values` follow as single arguments.
    fn run(&self, line: &str, values: &[&str]) -> Output {
        Command::new(&self.exe)
            .arg("--data-dir")
            .arg(&self.root)
            .args(line.split(' '))
            .args(values)
            .output()
            .unwrap()
    }

    fn data_with(&self, line: &str, values: &[&str]) -> Value {
        let output = self.run(line, values);
        // `wait` exits 6 when the run waits for a decision.
        assert!(
            matches!(output.status.code(), Some(0 | 6)),
            "{line}: {output:?}"
        );
        let mut envelope: Value = serde_json::from_slice(&output.stdout).unwrap();
        envelope["data"].take()
    }

    fn data(&self, line: &str) -> Value {
        self.data_with(line, &[])
    }

    fn error_code(&self, line: &str) -> String {
        let output = self.run(line, &[]);
        assert!(!output.status.success(), "{line}: {output:?}");
        let text = String::from_utf8(output.stderr).unwrap();
        text.split(':').next().unwrap().to_string()
    }

    /// Submit on the registered project and wait until the run settles or asks.
    fn submit(&self, key: &str, sources: &str) -> Value {
        let line = format!("submit --project policies --key {key} {sources} --goal");
        let run = self.data_with(&line, &["So sánh hai chính sách"]);
        self.data(&format!("wait {}", run["run_id"].as_str().unwrap()))
    }
}

fn reads_match_the_cli(dir: &Path) {
    let bundle = dir.join("Apollo thử nghiệm");
    stage_portable_bundle(&bundle);
    let scope = dir.join("Tài liệu");
    std::fs::create_dir(&scope).unwrap();
    std::fs::write(scope.join("old.md"), "# Policy v1\n\nRetention: 30 days\n").unwrap();
    std::fs::write(
        scope.join("new.md"),
        "# Chính sách v2\n\nRetention: 90 days\n",
    )
    .unwrap();

    let runtime = Runtime::new().unwrap();
    let mut launched = runtime
        .block_on(launch(LaunchOptions {
            launcher_exe: Some(bundle.join("apollo-desktop.exe")),
            ..LaunchOptions::default()
        }))
        .unwrap();
    let generation = launched.observation.generation.take().unwrap();
    let root = launched.profile_root.clone();
    let cli = Cli {
        exe: bundle.join("apollo.exe"),
        root: root.clone(),
    };
    cli.data_with(
        "project register --project policies --grant-read --key bridge:p --scope-root",
        &[scope.to_str().unwrap()],
    );
    for name in ["old", "new"] {
        let file = scope.join(format!("{name}.md"));
        cli.data_with(
            &format!("source register --project policies --source {name} --grant-read --key bridge:{name} --path"),
            &[file.to_str().unwrap()],
        );
    }
    let done = cli.submit("bridge:done", "--source old --source new");
    let waiting = cli.submit("bridge:waiting", "--source old");
    assert_eq!(done["state"], "succeeded");
    assert_eq!(waiting["state"], "waiting_for_input");

    with_window(&root.clone(), bridge_context(), generation, move |page| {
        let same = |command: &str, args: Value, line: &str| {
            let data = page.data(command, args);
            assert_eq!(data, cli.data(line), "{command}");
            data
        };
        let id = |value: &Value| value.as_str().unwrap().to_string();
        let done_id = id(&done["run_id"]);
        let waiting_id = id(&waiting["run_id"]);
        let report = id(&done["outcome"]["report"]["ref_id"]);
        let evidence = id(&done["outcome"]["evidence"][0]["ref_id"]);
        let project = json!({ "project_id": "policies" });
        let source = json!({ "project_id": "policies", "source_id": "old" });
        let artifact = json!({ "run_id": done_id, "ref_id": report });
        let pinned = json!({ "run_id": done_id, "ref_id": evidence });
        let show_artifact = format!("artifact {done_id} {report}");
        let show_evidence = format!("evidence {done_id} {evidence}");

        same("status_get", json!({}), "status");
        let projects = same("projects_list", json!({}), "project list");
        assert_eq!(projects["projects"][0]["project_id"], "policies");
        same("project_get", project.clone(), "project show policies");
        let sources = same(
            "sources_list",
            project.clone(),
            "source list --project policies",
        );
        assert_eq!(sources["sources"].as_array().unwrap().len(), 2);
        let show_source = "source show --project policies old";
        same("source_get", source.clone(), show_source);
        for run in [&done_id, &waiting_id] {
            let args = json!({ "run_id": run });
            same("run_get", args.clone(), &format!("show {run}"));
            same("run_summary_get", args, &format!("run summary {run}"));
        }
        let content = same("artifact_get", artifact.clone(), &show_artifact);
        assert!(!content["bytes"].as_str().unwrap().is_empty());
        same("evidence_get", pinned.clone(), &show_evidence);

        let list = "run_summaries_list";
        let all = same(list, json!({}), "run list");
        assert_eq!(all["items"].as_array().unwrap().len(), 2);
        let first = same(list, json!({ "limit": 1 }), "run list --limit 1");
        let cursor = id(&first["next_cursor"]);
        let second = same(
            list,
            json!({ "limit": 1, "cursor": cursor }),
            &format!("run list --limit 1 --cursor {cursor}"),
        );
        assert_ne!(first["items"], second["items"]);
        let task = id(&done["task_id"]);
        for (args, flags, run) in [
            (
                json!({ "pending_decisions": true }),
                "--pending-decisions".to_string(),
                &waiting_id,
            ),
            (
                json!({ "terminal_only": true }),
                "--terminal-only".to_string(),
                &done_id,
            ),
            (
                json!({ "task_id": task }),
                format!("--task-id {task}"),
                &done_id,
            ),
            (
                json!({ "state": ["queued", "waiting_for_input"] }),
                "--state queued --state waiting_for_input".to_string(),
                &waiting_id,
            ),
        ] {
            let found = same(list, args, &format!("run list {flags}"));
            assert_eq!(found["items"].as_array().unwrap().len(), 1, "{flags}");
            assert_eq!(found["items"][0]["run_id"], **run, "{flags}");
        }

        // Typed refusals carry the CLI code.
        let refused = |command: &str, args: Value, line: &str, code: &str| {
            let error = page.error(command, args);
            assert_eq!(error["code"], code, "{command}: {error}");
            assert_eq!(error["disposition"], "rejected");
            assert_eq!(cli.error_code(line), code, "{line}");
        };
        let nobody = Uuid::new_v4();
        let args = json!({ "run_id": nobody });
        refused("run_get", args, &format!("show {nobody}"), "not_found");
        let args = json!({ "project_id": "absent" });
        refused("project_get", args, "project show absent", "not_found");
        let args = json!({ "cursor": "AAAA" });
        refused(list, args, "run list --cursor AAAA", "invalid_cursor");
        cli.data("project revoke policies");
        let code = "grant_revoked";
        refused("project_get", project, "project show policies", code);
        refused("source_get", source, show_source, code);
        refused("artifact_get", artifact, &show_artifact, code);
        refused("evidence_get", pinned, &show_evidence, code);
        let args = json!({ "run_id": done_id });
        same("run_summary_get", args, &format!("run summary {done_id}"));

        page.assert_no_secret(&read_discovery(&root).unwrap());
    });
    drop(runtime);
}

fn invalid_arguments(dir: &Path) {
    let (_runtime, root, api, generation) = attached_to_fixture(dir);
    with_window(&root, bridge_context(), generation, move |page| {
        let id = Uuid::new_v4();
        let list = "run_summaries_list";
        let cases = [
            ("status_get", json!({ "path": "/v1/projects" })),
            ("status_get", json!([])),
            ("projects_list", json!({ "project_id": "p" })),
            ("project_get", json!({})),
            ("project_get", json!({ "project_id": null })),
            ("project_get", json!({ "project_id": 7 })),
            ("project_get", json!({ "project_id": "" })),
            ("project_get", json!({ "project_id": ".." })),
            ("project_get", json!({ "project_id": "a/b" })),
            ("project_get", json!({ "project_id": "a?b=c" })),
            ("project_get", json!({ "project_id": "a%2Fb" })),
            ("project_get", json!({ "project_id": "a".repeat(129) })),
            ("project_get", json!({ "project_id": "p", "url": "x" })),
            ("project_get", json!({ "projectId": "p" })),
            ("sources_list", json!({ "project_id": "dự-án" })),
            ("source_get", json!({ "project_id": "p" })),
            (
                "source_get",
                json!({ "project_id": "p", "source_id": "../s" }),
            ),
            ("run_get", json!({ "run_id": "not-a-uuid" })),
            ("run_get", json!({ "run_id": format!("{id}/events") })),
            ("run_summary_get", json!({ "run_id": 1 })),
            ("artifact_get", json!({ "run_id": id })),
            ("artifact_get", json!({ "run_id": id, "ref_id": "x" })),
            (
                "evidence_get",
                json!({ "run_id": id, "ref_id": id, "save_to": "x" }),
            ),
            (list, json!({ "state": "running" })),
            (list, json!({ "state": [] })),
            (list, json!({ "state": ["done"] })),
            (list, json!({ "state": ["running", "running"] })),
            (list, json!({ "task_id": "x" })),
            (list, json!({ "pending_decisions": "true" })),
            (list, json!({ "limit": 0 })),
            (list, json!({ "limit": 101 })),
            (list, json!({ "limit": 1.5 })),
            (list, json!({ "cursor": "" })),
            (list, json!({ "cursor": "a&limit=100" })),
            (list, json!({ "cursor": "a".repeat(513) })),
            (list, json!({ "query": "limit=5" })),
        ];
        for (command, args) in cases {
            let error = page.error(command, args.clone());
            assert_eq!(
                error["code"], "invalid_request",
                "{command} {args}: {error}"
            );
            assert_eq!(error["disposition"], "rejected");
        }
        let raw = "window.__TAURI_INTERNALS__.invoke('project_get', new Uint8Array([1, 2]))";
        assert_eq!(page.settle(raw)["err"]["code"], "invalid_request");
        assert_eq!(api.take_requests(), Vec::<String>::new());
        assert_eq!(api.take_connections(), 0);

        // The same log sees one request for one valid read.
        page.data("projects_list", json!({}));
        assert_eq!(api.take_requests(), ["GET /v1/projects"]);
        page.error(
            list,
            json!({
                "state": ["queued", "failed"],
                "task_id": id,
                "pending_decisions": true,
                "terminal_only": true,
                "limit": 100,
                "cursor": "aZ0-_",
            }),
        );
        let query = format!("state=queued,failed&task_id={id}&pending_decisions=true&terminal_only=true&limit=100&cursor=aZ0-_");
        assert_eq!(
            api.take_requests(),
            [format!("GET /v1/run-summaries?{query}")]
        );
    });
}

fn typed_failures(dir: &Path) {
    let (_runtime, root, api, generation) = attached_to_fixture(dir);
    with_window(&root, bridge_context(), generation, move |page| {
        let secret = api.discovery.clone();
        let home = std::env::var("USERPROFILE").unwrap();
        let leaky = format!(
            "denied for {} at 127.0.0.1:{} in {home}\\notes",
            secret.bearer_token, secret.port
        );
        let fails_with = |reply: Reply| {
            api.reply("/v1/projects/p", reply);
            page.error("project_get", json!({ "project_id": "p" }))
        };
        let typed = |status: u16, code: &str| {
            let details =
                json!({ "port": secret.port, "note": leaky, "ca": secret.tls_ca_cert_pem });
            let error = json!({ "code": code, "message": leaky, "details": details });
            fails_with(Reply::Json(status, json!({ "error": error })))
        };

        let revoked = typed(403, "grant_revoked");
        assert_eq!(
            revoked,
            json!({
                "code": "grant_revoked",
                "message": "denied for [redacted] at [runner] in %USERPROFILE%\\notes",
                "details": {},
                "disposition": "rejected",
            })
        );
        let invalid = typed(400, "invalid_request");
        assert_eq!(invalid["details"]["port"], "[port]");
        assert_eq!(invalid["details"]["ca"], "[redacted]");
        let unauthorized = typed(401, "invalid_credential");
        assert_eq!(unauthorized["code"], "invalid_credential");
        assert_eq!(unauthorized["disposition"], "unavailable");
        assert_eq!(unauthorized["details"], json!({}));
        assert!(!unauthorized.to_string().contains("denied for"));
        let internal = typed(500, "internal_error");
        assert_eq!(internal["code"], "internal_error");
        assert!(!internal.to_string().contains("denied for"));
        let untyped = fails_with(Reply::Text(502, format!("panicked at {leaky}")));
        assert_eq!(untyped["code"], "invalid_response");
        assert!(!untyped.to_string().contains("panicked"));
        let unreadable = fails_with(Reply::Text(200, "{".into()));
        assert_eq!(unreadable["code"], "transport_interrupted");
        let lost = fails_with(Reply::Drop);
        assert_eq!(lost["code"], "transport_interrupted");
        assert_eq!(lost["disposition"], "unavailable");
        assert!(!lost.to_string().contains("http"));
        page.assert_no_secret(&secret);
    });
}

fn contained(dir: &Path) {
    let (_runtime, root, api, generation) = attached_to_fixture(dir);
    let other_folder = dir.join("other-webview");
    with_window(&root, bridge_context(), generation, move |page| {
        // Commands outside the allowlist, from the main window.
        for command in [
            "runner_kill",
            "runner_terminate",
            "request",
            "fetch",
            "plugin:event|emit",
            "plugin:event|emit_to",
            "plugin:webview|create_webview_window",
            "plugin:window|create",
            "plugin:app|version",
            "plugin:path|resolve_directory",
            "plugin:resources|close",
            "plugin:dialog|open",
            "plugin:dialog|save",
            "plugin:dialog|message",
            "plugin:shell|execute",
            "plugin:http|fetch",
            "plugin:fs|read_file",
        ] {
            let error = page.error(
                command,
                json!({ "project_id": "p", "path": "/v1/projects" }),
            );
            let text = error
                .as_str()
                .unwrap_or_else(|| panic!("{command}: {error}"));
            assert!(
                text.contains("not allowed") || text.contains("not found"),
                "{command}: {text}"
            );
        }

        // Allowed commands from a window that the shipped capability does not name.
        let other = second_window(&page, other_folder);
        for command in ["projects_list", "pick_folder", "intent_list", "run_stop"] {
            let error = other.error(command, json!({}));
            assert!(error.as_str().unwrap().contains("not allowed"), "{error}");
        }
        other.window.destroy().unwrap();

        // A message that skips the isolation frame is refused before dispatch.
        let pattern = page.eval("window.__TAURI_INTERNALS__.__TAURI_PATTERN__.pattern");
        assert_eq!(pattern, "isolation");
        let plain = page.settle(
            "fetch('http://ipc.localhost/projects_list', { method: 'POST', body: '{}',
               headers: { 'Content-Type': 'application/json', 'Tauri-Callback': '1',
                          'Tauri-Error': '2', 'Tauri-Invoke-Key': 'x' } }).then((r) => r.status)",
        );
        assert_eq!(plain, json!({ "ok": 500 }));

        // No direct network, frame or file access. Something really listens on both ports.
        let outside = TcpListener::bind("127.0.0.1:0").unwrap();
        outside.set_nonblocking(true).unwrap();
        let target = format!(
            "'http://127.0.0.1:{}/'",
            outside.local_addr().unwrap().port()
        );
        let runner = format!("'https://127.0.0.1:{}/v1/projects'", api.discovery.port);
        let file = "window.__TAURI_INTERNALS__.convertFileSrc('C:/Windows/win.ini')";
        for url in [target.as_str(), runner.as_str(), file] {
            let blocked = page.settle(&format!("fetch({url}).then((r) => r.status)"));
            assert_eq!(blocked["err"], "TypeError: Failed to fetch", "{url}");
        }
        page.eval(&format!(
            "(() => {{ window.__marker = 1; window.__blocked = [];
               document.addEventListener('securitypolicyviolation',
                 (e) => window.__blocked.push(e.effectiveDirective));
               for (const tag of ['iframe', 'img', 'script']) {{
                 const e = document.createElement(tag); e.src = {target}; document.body.append(e);
               }} }})()"
        ));

        // External navigation, new windows and hints. A cancelled navigation must not even connect,
        // because the URL alone can carry data out.
        page.eval(&format!("void (location.href = {target})"));
        std::thread::sleep(Duration::from_millis(500));
        page.eval(&format!("void window.open({target})"));
        page.eval(&format!(
            "(() => {{ const a = document.createElement('a'); a.href = {target};
               a.target = '_blank'; document.body.append(a); a.click();
               const f = document.createElement('form'); f.action = {target}; f.method = 'post';
               document.body.append(f); f.submit();
               const l = document.createElement('link'); l.rel = 'preconnect'; l.href = {target};
               document.head.append(l); }})()"
        ));
        std::thread::sleep(Duration::from_millis(500));
        let state = page.eval("[location.origin, window.__marker, window.__blocked?.sort()]");
        let directives = json!(["form-action", "frame-src", "img-src", "script-src-elem"]);
        assert_eq!(state, json!(["http://tauri.localhost", 1, directives]));
        let error = outside
            .accept()
            .expect_err("the page reached an outside address");
        assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock);
        let labels: Vec<_> = page.app().webview_windows().into_keys().collect();
        assert_eq!(labels, ["main"]);
        assert_eq!(api.take_requests(), Vec::<String>::new());
        assert_eq!(api.take_connections(), 0);

        // The window still works, and a hash route stays in the document.
        page.eval("void (location.hash = '#/home')");
        page.data("projects_list", json!({}));
        assert_eq!(page.eval("window.__marker"), 1);
        assert_eq!(api.take_requests(), ["GET /v1/projects"]);

        // Bridge state and live-update commands answer from Rust without a request.
        let view = page.ok("attach_get", json!({}));
        assert_eq!(view["state"], "attached", "{view}");
        assert_eq!(view["instance_id"], json!(api.discovery.instance_id));
        let text = page.ok("diagnostics_copy", json!({}));
        let text = text.as_str().unwrap();
        assert!(
            text.contains(&format!("generation: {}", view["g"])),
            "{text}"
        );
        assert!(!text.contains(&api.discovery.port.to_string()), "{text}");
        let listen = "window.__TAURI_INTERNALS__.invoke('plugin:event|listen', { event: 'apollo://watch',
           target: { kind: 'Any' }, handler: window.__TAURI_INTERNALS__.transformCallback(() => {}) })";
        assert!(page.settle(listen).get("ok").is_some());
        let error = page.error(
            "surfaces_set",
            json!({ "surfaces": ["inbox"], "visible": true }),
        );
        assert_eq!(error["code"], "invalid_request");
        let error = page.error("watch_open", json!({ "run_id": "x" }));
        assert_eq!(error["code"], "invalid_request");
        assert_eq!(api.take_requests(), Vec::<String>::new());
        page.assert_no_secret(&api.discovery);

        // The shipped window never configures netlog capture; when capture is unavailable, the V11
        // setup check fails closed with a capture-setup error rather than passing silently.
        let unused_log = page
            .app()
            .path()
            .temp_dir()
            .unwrap()
            .join("apollo-v11-shipped-unused.json");
        let shipped_start = CaptureStart::observe(&page.window, "shipped", &unused_log);
        assert!(
            matches!(shipped_start.log_switch, LogSwitch::Absent),
            "shipped window must not carry --log-net-log: {shipped_start}"
        );
        assert!(
            shipped_start.resolver_rules,
            "shipped window missing host-resolver-rules: {shipped_start}"
        );
        assert!(
            shipped_start.verify_setup().is_err(),
            "missing capture switch must fail setup check: {shipped_start}"
        );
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
    with_window(&root, context, generation, move |page| {
        let other = second_window(&page, other_folder);
        let error = other.error("projects_list", json!({}));
        assert_eq!(error["code"], "sender_rejected", "{error}");
        assert_eq!(api.take_requests(), Vec::<String>::new());
        assert_eq!(api.take_connections(), 0);
        page.data("projects_list", json!({}));
        assert_eq!(api.take_requests(), ["GET /v1/projects"]);
    });
}

/// TCP and host resolution, observed separately, each with a positive control (D1.3a.2).
///
/// TCP is observed by a local listener that counts accepted connections, and host resolution in the
/// Chromium network log of each browser process. The probe name is under `.localhost`, which Chromium
/// resolves on the machine. The control window has its own WebView2 environment whose rule spares
/// only that name, and must resolve it and reach the listener.
fn network_observed(dir: &Path) {
    let (_runtime, root, api, generation) = attached_to_fixture(dir);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    // Held only to reserve a port that names the end marker.
    let end = TcpListener::bind("127.0.0.1:0").unwrap();
    let end_port = end.local_addr().unwrap().port();
    let app_log = dir.join("netlog-app.json");
    let control_log = dir.join("netlog-control.json");
    let control_folder = dir.join("control-webview");
    // Negative check: an unavailable capture path must fail closed rather than silently passing.
    let missing_log = dir.join("netlog-unavailable.json");
    let missing_err = NetLog::try_read_within(&missing_log, end_port, Duration::from_millis(50))
        .err()
        .expect("missing capture must fail");
    assert!(missing_err.contains("absent"), "{missing_err}");
    // The actual Apollo window receives `--log-net-log` through explicit WebView2 options via the
    // narrow test-only hook (`shell::open_with_netlog_for_test`), never through environment
    // variables. The positive control uses its own explicit options on the same runtime.
    let (app_accepts, control_accepts, app, control, app_start, control_start) = {
        let control_log = control_log.clone();
        let app_log_for_window = app_log.clone();
        let (sender, receiver) = std::sync::mpsc::channel();
        with_window_netlog(&root, bridge_context(), generation, &app_log, move |page| {
            let app_start = CaptureStart::observe(&page.window, "options", &app_log_for_window);
            assert_eq!(drain(&listener), 0, "fixture contacted before the probe");
            probe(&page, port);
            let app_accepts = accepts_within(&listener, Duration::from_millis(1500));
            mark_end(&page, end_port);
            // Read while the production WebView2 process is still alive; some hosts never
            // flush or remove the log only after teardown.
            let app = NetLog::try_read(&app_log_for_window, end_port);

            let control_page = control_window(&page, control_folder, &control_log);
            let control_start =
                CaptureStart::observe(&control_page.window, "options", &control_log);
            probe(&control_page, port);
            let control_accepts = accepts_within(&listener, Duration::from_secs(5));
            mark_end(&control_page, end_port);
            let control = NetLog::try_read(&control_log, end_port);
            std::thread::sleep(Duration::from_millis(500));
            control_page.window.destroy().unwrap();
            sender
                .send((
                    app_accepts,
                    control_accepts,
                    app,
                    control,
                    app_start,
                    control_start,
                ))
                .unwrap();
        });
        receiver.recv().unwrap()
    };
    // Distinguish capture setup failure from policy failure; missing or inconclusive capture fails.
    let app_setup = app_start.verify_setup();
    let control_setup = control_start.verify_setup();
    let (app, control) = match (app_setup, control_setup, app, control) {
        (Ok(()), Ok(()), Ok(app), Ok(control)) => (app, control),
        (app_setup, control_setup, app, control) => panic!(
            "V11 capture setup failure (not a policy verdict)\n  app setup: {}\n  app capture: {}\n    start: {app_start}\n  control setup: {}\n  control capture: {}\n    start: {control_start}",
            app_setup.err().unwrap_or_else(|| "ok".into()),
            app.err().unwrap_or_else(|| "captured".into()),
            control_setup.err().unwrap_or_else(|| "ok".into()),
            control.err().unwrap_or_else(|| "captured".into()),
        ),
    };
    assert_eq!(api.take_connections(), 0);
    drop(end);
    // The production window kept its own arguments and gained only the log switch.
    assert!(
        app.command_line
            .contains("--host-resolver-rules=\"MAP * ~NOTFOUND\""),
        "V11 capture setup failure: app missing host-resolver-rules ({app_start})"
    );
    assert!(
        app.command_line.contains("--log-net-log"),
        "V11 capture setup failure: app missing --log-net-log ({app_start})"
    );
    assert!(
        control
            .command_line
            .contains(&format!("EXCLUDE {PROBE_HOST}")),
        "V11 capture setup failure: control missing probe exclude ({control_start})"
    );

    // Positive controls: with only the probe name spared, the same probe asks the resolver for the
    // name and the browser connects to the listener. Every other name stays unresolved.
    let control_hosts = control.requested_hosts();
    assert!(
        control_hosts.iter().any(|host| host.contains(PROBE_HOST)),
        "V11 capture setup failure: control resolver requests {control_hosts:?} ({control_start})"
    );
    let outside: Vec<_> = control_hosts
        .iter()
        .filter(|h| !h.contains(PROBE_HOST) && !h.contains("~notfound"))
        .filter(|h| !h.contains("tauri.localhost"))
        .collect();
    assert!(
        outside.is_empty(),
        "V11 policy failure: control resolver asked for {outside:?}"
    );
    assert!(
        control_accepts > 0,
        "V11 capture setup failure: control window did not reach the listener ({control_start})"
    );
    assert!(
        control.connects_to(port),
        "V11 capture setup failure: control log shows no TCP connect to {port} ({control_start})"
    );

    // The production window. Host resolution: every request the resolver received, from the page
    // and from WebView2's own services, names `~NOTFOUND`, and no resolution work started.
    let app_hosts = app.requested_hosts();
    assert!(
        !app_hosts.is_empty(),
        "V11 capture setup failure: probe reached no resolver request ({app_start})"
    );
    let named: Vec<_> = app_hosts
        .iter()
        .filter(|h| !h.contains("~notfound"))
        .collect();
    assert!(
        named.is_empty(),
        "V11 policy failure: app resolver asked for {named:?}"
    );
    assert_eq!(
        app.resolution_work(),
        Vec::<String>::new(),
        "V11 policy failure: app performed host resolution work"
    );
    // TCP: the listener accepted nothing, and the browser attempted no connection at all.
    assert_eq!(
        app_accepts, 0,
        "V11 policy failure: the app window reached the listener"
    );
    assert_eq!(
        app.connect_attempts(),
        Vec::<String>::new(),
        "V11 policy failure: app attempted TCP connections"
    );
    let observed = format!(
        "observed: app {} log events, resolver hosts {app_hosts:?}, resolution work none, \
         connect attempts none, listener accepts 0; control {} log events, resolver hosts \
         {control_hosts:?}, resolution work {:?}, connect attempts {}, listener accepts \
         {control_accepts}; app start: {app_start}; control start: {control_start}",
        app.events,
        control.events,
        control.resolution_work(),
        control.connect_attempts().len(),
    );
    // A passing scenario's output is discarded, so a qualification run can ask for it.
    if let Some(path) = std::env::var_os("APOLLO_V11_EVIDENCE") {
        std::fs::write(path, observed).unwrap();
    }
}

const PROBE_HOST: &str = "apollo-v11-probe.localhost";

/// A window in its own WebView2 environment whose rule spares only the probe name, so the control
/// can resolve and reach the local listener while WebView2's own services stay offline.
fn control_window(page: &crate::page::Page, folder: PathBuf, log: &Path) -> crate::page::Page {
    let rule = format!(
        "--host-resolver-rules=\"MAP * ~NOTFOUND, EXCLUDE {PROBE_HOST}\" {}",
        netlog_switch(log)
    );
    let url = tauri::WebviewUrl::App("index.html".into());
    let window = tauri::WebviewWindowBuilder::new(page.app(), "control", url)
        .data_directory(folder)
        .additional_browser_args(&rule)
        .general_autofill_enabled(false)
        .visible(false)
        .build()
        .unwrap();
    let control = crate::page::Page::of(window);
    control.loaded();
    control
}

fn netlog_switch(path: &Path) -> String {
    format!("--log-net-log=\"{}\"", path.display())
}

/// How the browser behind one window was started for its capture, in log-safe form: typed status
/// and switch names only, never the command line or a path.
struct CaptureStart {
    /// Where the log switch came from: `environment` or `options`.
    channel: &'static str,
    host: String,
    runtime: String,
    log_switch: LogSwitch,
    resolver_rules: bool,
    destination: String,
}

/// The `--log-net-log` switch among the browser's parsed arguments.
enum LogSwitch {
    /// Exactly once, naming the expected file.
    Exact,
    OtherValue,
    Repeated(usize),
    Absent,
    Unread(String),
}

impl std::fmt::Display for LogSwitch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Exact => write!(f, "exact"),
            Self::OtherValue => write!(f, "other value"),
            Self::Repeated(count) => write!(f, "repeated {count} times"),
            Self::Absent => write!(f, "absent"),
            Self::Unread(error) => write!(f, "unread ({error})"),
        }
    }
}

impl CaptureStart {
    fn verify_setup(&self) -> Result<(), String> {
        if !matches!(self.log_switch, LogSwitch::Exact) {
            return Err(format!(
                "capture log switch not exact ({})",
                self.log_switch
            ));
        }
        if !self.resolver_rules {
            return Err("host-resolver-rules switch absent".into());
        }
        if self.destination != "writable" {
            return Err(format!("capture destination {}", self.destination));
        }
        Ok(())
    }

    fn observe(window: &tauri::WebviewWindow, channel: &'static str, log: &Path) -> Self {
        let host = crate::common::browser::elevation()
            .map_or_else(|error| error, |elevation| elevation.to_string());
        let (sender, receiver) = std::sync::mpsc::channel();
        window
            .with_webview(move |webview| {
                let mut pid = 0u32;
                let mut version = windows_core::PWSTR::null();
                // SAFETY: COM calls on the window's own thread with owned out parameters.
                let result = unsafe {
                    webview
                        .controller()
                        .CoreWebView2()
                        .and_then(|core| core.BrowserProcessId(&mut pid))
                        .and_then(|()| webview.environment().BrowserVersionString(&mut version))
                };
                let version = webview2_com::take_pwstr(version);
                let _ = sender.send(result.map(|()| (pid, version)).map_err(|e| e.to_string()));
            })
            .unwrap();
        let started = receiver
            .recv_timeout(Duration::from_secs(10))
            .map_err(|error| error.to_string())
            .and_then(|result| result);
        let (runtime, arguments) = match started {
            Ok((pid, version)) => (
                // Version characters only, so the label is safe to print.
                version
                    .chars()
                    .filter(|c| c.is_ascii_digit() || *c == '.')
                    .collect(),
                crate::common::browser::command_line(pid)
                    .and_then(|line| crate::common::browser::windows_arguments(&line)),
            ),
            Err(error) => ("unknown".into(), Err(format!("browser process: {error}"))),
        };
        let (log_switch, resolver_rules) = match arguments {
            Ok(arguments) => {
                // The first argument is the executable, never a switch.
                let arguments = arguments.get(1..).unwrap_or_default();
                let named = |name: &str| {
                    arguments
                        .iter()
                        .filter_map(move |argument| {
                            let (switch, value) =
                                argument.split_once('=').unwrap_or((argument, ""));
                            (switch == name).then_some(value)
                        })
                        .collect::<Vec<_>>()
                };
                let values = named("--log-net-log");
                let expected = log.display().to_string();
                let log_switch = match values.as_slice() {
                    [] => LogSwitch::Absent,
                    [value] if *value == expected => LogSwitch::Exact,
                    [_] => LogSwitch::OtherValue,
                    values => LogSwitch::Repeated(values.len()),
                };
                (log_switch, !named("--host-resolver-rules").is_empty())
            }
            Err(error) => (LogSwitch::Unread(error), false),
        };
        Self {
            channel,
            host,
            runtime,
            log_switch,
            resolver_rules,
            destination: destination(log),
        }
    }
}

impl std::fmt::Display for CaptureStart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "channel {}, {}, runtime {}, log switch {}, host-resolver-rules {}, destination {}",
            self.channel,
            self.host,
            self.runtime,
            self.log_switch,
            if self.resolver_rules {
                "present"
            } else {
                "absent"
            },
            self.destination
        )
    }
}

/// Whether the folder of `log` exists and accepts a new file. The probe file is removed again.
fn destination(log: &Path) -> String {
    let Some(folder) = log.parent() else {
        return "without folder".into();
    };
    if !folder.is_dir() {
        return "folder missing".into();
    }
    let probe = folder.join(format!("capture-probe-{}.tmp", Uuid::new_v4()));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(file) => {
            drop(file);
            let _ = std::fs::remove_file(&probe);
            "writable".into()
        }
        Err(error) => format!("not writable ({:?})", error.kind()),
    }
}

/// Every route out of a page that needs a host name or an address: navigation, a new window, a form,
/// a resolution-only hint and a connection hint, by name and by address.
fn probe(page: &crate::page::Page, port: u16) {
    let name = format!("http://{PROBE_HOST}:{port}/");
    let address = format!("http://127.0.0.1:{port}/");
    page.eval(&format!(
        "(() => {{
           for (const [rel, href] of [['dns-prefetch', '//{PROBE_HOST}'], ['preconnect', {name:?}]]) {{
             const l = document.createElement('link'); l.rel = rel; l.href = href; document.head.append(l);
           }}
           const f = document.createElement('form'); f.action = {name:?}; f.method = 'post';
           document.body.append(f); f.submit();
           void window.open({address:?});
         }})()"
    ));
    std::thread::sleep(Duration::from_millis(300));
    page.eval(&format!("void (location.href = {name:?})"));
}

/// A resolver request for the reserved end port, made after the probe has settled.
///
/// The browser keeps its log open until the test process exits, and writes events in order. Once
/// this request is in the file, every probe event before it is too. The rule keeps the port in the
/// mapped host (`http://~notfound:<port>`), so the marker is visible under it.
fn mark_end(page: &crate::page::Page, end_port: u16) {
    let end = format!("http://{PROBE_HOST}:{end_port}/");
    page.eval(&format!(
        "(() => {{ const l = document.createElement('link'); l.rel = 'preconnect'; l.href = {end:?};
           document.head.append(l); }})()"
    ));
}

fn drain(listener: &TcpListener) -> usize {
    std::iter::from_fn(|| listener.accept().ok()).count()
}

/// Accepted connections until `window` has passed.
fn accepts_within(listener: &TcpListener, window: Duration) -> usize {
    let deadline = Instant::now() + window;
    let mut count = 0;
    while Instant::now() < deadline {
        count += drain(listener);
        std::thread::sleep(Duration::from_millis(25));
    }
    count
}

/// A shared client can answer from runner B while the bridge generation still names runner A.
fn direct_read_instance_drift(dir: &Path) {
    let runtime = Runtime::new().unwrap();
    let root = dir.join("data");
    runtime.block_on(prepare_profile(&root));
    let profile_id = profile_id_from_root(&root);
    let api_a = runtime.block_on(ApiFixture::start(profile_id));
    write_protected_discovery(&root, &api_a.discovery);
    let generation = runtime.block_on(attach(&root));
    let first_g = generation.g;
    let api_b = runtime.block_on(ApiFixture::start(profile_id));
    let project_b = json!({
        "project_id": "runner-b",
        "scope_root": null,
        "grant_active": true,
        "created_at": "2020-01-01T00:00:00Z",
        "updated_at": "2020-01-01T00:00:00Z",
    });
    let projects_b = json!({ "data": { "projects": [project_b] } });
    let status_b = json!({ "data": {
        "profile_id": profile_id,
        "instance_id": api_b.discovery.instance_id,
        "service_version": "fixture-runner-b",
        "protocol_range": apollo_core::protocol::PROTOCOL_RANGE,
        "schema_version": apollo_core::DB_SCHEMA_VERSION,
        "started_at": "2020-01-01T00:00:00Z",
        "state": "ready",
    }});
    api_a.reply("/v1/projects", Reply::Drop);
    api_a.reply("/v1/status", Reply::Drop);
    api_b.reply("/v1/projects", Reply::Json(200, projects_b));
    api_b.reply("/v1/status", Reply::Json(200, status_b));
    write_protected_discovery(&root, &api_b.discovery);
    with_window(&root, bridge_context(), generation, move |page| {
        let drifted = page.error("projects_list", json!({}));
        assert_eq!(drifted["code"], "service_unavailable");
        assert_eq!(drifted["disposition"], "unavailable");
        assert!(
            !drifted.to_string().contains("runner-b"),
            "drifted body must not leak to the renderer"
        );
        let status_drifted = page.error("status_get", json!({}));
        assert_eq!(status_drifted["code"], "service_unavailable");
        assert!(!status_drifted.to_string().contains("fixture-runner-b"));
        let deadline = Instant::now() + Duration::from_secs(30);
        while page.ok("attach_get", json!({}))["g"]
            .as_u64()
            .is_none_or(|g| g <= first_g)
        {
            assert!(Instant::now() < deadline, "timed out: reattach");
            std::thread::sleep(Duration::from_millis(50));
        }
        let new_g = page.ok("attach_get", json!({}))["g"].as_u64().unwrap();
        let projects = page.data("projects_list", json!({}));
        assert_eq!(projects["projects"][0]["project_id"], "runner-b");
        let status = page.data("status_get", json!({}));
        assert_eq!(status["service_version"], "fixture-runner-b");
        let view = page.ok("attach_get", json!({}));
        assert_eq!(view["g"], new_g);
        assert_eq!(view["instance_id"], json!(api_b.discovery.instance_id));
        page.assert_no_secret(&api_a.discovery);
        page.assert_no_secret(&api_b.discovery);
    });
}
