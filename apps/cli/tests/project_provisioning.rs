#![cfg(windows)]

//! C6.1 — Windows integration qualification for project & source provisioning
//! through normal `apollo serve`, the authenticated loopback API, and the Apollo CLI.

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use apollo_client::connect::ApiClient;
use apollo_client::profile;
use apollo_core::sources::sha256_hex;
use apollo_core::wire::{RegisterProject, RegisterSource};
use apollo_service::bootstrap::start_service;
use base64::Engine as _;
use tempfile::tempdir;
use tokio::process::Command as AsyncCommand;
use uuid::Uuid;

fn apollo_exe() -> &'static str {
    env!("CARGO_BIN_EXE_apollo-runner")
}

fn wait_for_discovery(root: &Path, timeout: Duration) {
    let path = root.join("runtime").join("endpoint.json");
    let start = Instant::now();
    while start.elapsed() < timeout {
        if path.exists() && profile::read_discovery(root).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("discovery not published within {:?}", timeout);
}

struct ForegroundServe {
    child: Child,
}

impl ForegroundServe {
    fn spawn_from(root: &Path, cwd: &Path) -> Self {
        let child = Command::new(apollo_exe())
            .current_dir(cwd)
            .args(["serve", "--data-dir"])
            .arg(root)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn apollo serve");
        let serve = Self { child };
        wait_for_discovery(root, Duration::from_secs(30));
        serve
    }

    fn stop(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for ForegroundServe {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

async fn apollo_cli(root: &Path, cwd: &Path, args: &[&str]) -> std::process::Output {
    let mut cmd = AsyncCommand::new(apollo_exe());
    cmd.current_dir(cwd)
        .arg("--data-dir")
        .arg(root)
        .args(args)
        .kill_on_drop(true);
    tokio::time::timeout(Duration::from_secs(60), cmd.output())
        .await
        .expect("apollo CLI timed out")
        .expect("apollo CLI")
}

async fn wait_status_ready(root: &Path, cwd: &Path, expected_profile: Option<Uuid>) -> Uuid {
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        let out = apollo_cli(root, cwd, &["status"]).await;
        if out.status.code() == Some(0) {
            let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
            let pid: Uuid = json["data"]["profile_id"]
                .as_str()
                .unwrap()
                .parse()
                .unwrap();
            if expected_profile.is_none() || expected_profile == Some(pid) {
                return pid;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("service did not become ready");
}

#[tokio::test]
async fn c61_fresh_profile_provisioning_comparison_restart_and_revocation() {
    let dir = tempdir().unwrap();
    let unrelated_cwd = dir.path().join("unrelated-cwd");
    let root = dir.path().join("fresh-data");
    let scope_a = dir.path().join("project-a");
    let scope_b = dir.path().join("project-b");
    let outside_dir = dir.path().join("outside");
    std::fs::create_dir_all(&unrelated_cwd).unwrap();
    std::fs::create_dir_all(&scope_a).unwrap();
    std::fs::create_dir_all(&scope_b).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();

    let old_bytes = b"# Policy v1\n\nRetention: 30 days\nTransport: TLS 1.2\n".to_vec();
    let new_bytes = b"# Policy v2\n\nRetention: 90 days\nTransport: TLS 1.3\n".to_vec();
    std::fs::write(scope_a.join("old.md"), &old_bytes).unwrap();
    std::fs::write(scope_a.join("new.md"), &new_bytes).unwrap();
    std::fs::write(scope_b.join("other.md"), b"# Other\n\nSeparate project.\n").unwrap();
    let outside_file = outside_dir.join("secret.md");
    std::fs::write(&outside_file, b"# Secret\n\nOutside scope.\n").unwrap();

    // Start normal foreground `apollo serve` from an unrelated working directory on a fresh root.
    let serve = ForegroundServe::spawn_from(&root, &unrelated_cwd);
    let profile_id = wait_status_ready(&root, &unrelated_cwd, None).await;

    // 1. Capabilities advertise additive `projects: true` while negotiating the highest common 1.1 protocol.
    let caps_out = apollo_cli(&root, &unrelated_cwd, &["capabilities"]).await;
    assert_eq!(caps_out.status.code(), Some(0));
    let caps_json: serde_json::Value = serde_json::from_slice(&caps_out.stdout).unwrap();
    assert_eq!(caps_json["data"]["protocol_version"]["major"], 1);
    assert_eq!(caps_json["data"]["protocol_version"]["minor"], 1);
    assert_eq!(caps_json["data"]["features"]["projects"], true);

    let scope_a_str = scope_a.to_str().unwrap();
    let scope_b_str = scope_b.to_str().unwrap();

    // 2. Explicit read authority required: omitting `--grant-read` fails with invalid_request (exit 2).
    let no_grant_proj = apollo_cli(
        &root,
        &unrelated_cwd,
        &[
            "project",
            "register",
            "--project",
            "proj-a",
            "--scope-root",
            scope_a_str,
            "--key",
            "c61.proj-a.nogrant:001",
        ],
    )
    .await;
    assert_eq!(no_grant_proj.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&no_grant_proj.stderr).contains("invalid_request"));

    // 2b. Dot / dot-dot URL segment IDs and unsupported/remote scope namespaces fail closed
    //     without persisting any registration; normal dotted IDs remain valid.
    for bad_id in [".", ".."] {
        let bad_proj = apollo_cli(
            &root,
            &unrelated_cwd,
            &[
                "project",
                "register",
                "--project",
                bad_id,
                "--scope-root",
                scope_a_str,
                "--grant-read",
                "--key",
                "c61.bad-id:001",
            ],
        )
        .await;
        assert_eq!(bad_proj.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&bad_proj.stderr).contains("invalid_request"));
    }

    for bad_scope in [
        r"\\server\share\proj",
        r"\\?\C:\Workspace\proj",
        r"\\.\C:\Workspace\proj",
        scope_a.join("old.md").join("child").to_str().unwrap(),
    ] {
        let bad_scope_res = apollo_cli(
            &root,
            &unrelated_cwd,
            &[
                "project",
                "register",
                "--project",
                "bad-scope-proj",
                "--scope-root",
                bad_scope,
                "--grant-read",
                "--key",
                "c61.bad-scope:001",
            ],
        )
        .await;
        assert_eq!(
            bad_scope_res.status.code(),
            Some(4),
            "bad_scope={bad_scope} stderr={}",
            String::from_utf8_lossy(&bad_scope_res.stderr)
        );
        assert!(String::from_utf8_lossy(&bad_scope_res.stderr).contains("scope_escape"));
    }

    let list_before_valid = apollo_cli(&root, &unrelated_cwd, &["project", "list"]).await;
    assert_eq!(list_before_valid.status.code(), Some(0));
    let list_before_json: serde_json::Value =
        serde_json::from_slice(&list_before_valid.stdout).unwrap();
    assert!(list_before_json["data"]["projects"]
        .as_array()
        .unwrap()
        .is_empty());

    // 3. Register proj-a, replay idempotently, reject changed payload (exit 5), reject duplicate key (exit 5).
    let reg_a = apollo_cli(
        &root,
        &unrelated_cwd,
        &[
            "project",
            "register",
            "--project",
            "proj-a",
            "--scope-root",
            scope_a_str,
            "--grant-read",
            "--key",
            "c61.proj-a:001",
        ],
    )
    .await;
    assert_eq!(
        reg_a.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&reg_a.stderr)
    );
    let reg_a_json: serde_json::Value = serde_json::from_slice(&reg_a.stdout).unwrap();
    assert_eq!(reg_a_json["data"]["project_id"], "proj-a");
    assert_eq!(reg_a_json["data"]["replayed"], false);

    let reg_a_replay = apollo_cli(
        &root,
        &unrelated_cwd,
        &[
            "project",
            "register",
            "--project",
            "proj-a",
            "--scope-root",
            scope_a_str,
            "--grant-read",
            "--key",
            "c61.proj-a:001",
        ],
    )
    .await;
    assert_eq!(reg_a_replay.status.code(), Some(0));
    let reg_a_replay_json: serde_json::Value =
        serde_json::from_slice(&reg_a_replay.stdout).unwrap();
    assert_eq!(reg_a_replay_json["data"]["replayed"], true);

    let reg_a_conflict = apollo_cli(
        &root,
        &unrelated_cwd,
        &[
            "project",
            "register",
            "--project",
            "proj-a",
            "--scope-root",
            scope_b_str,
            "--grant-read",
            "--key",
            "c61.proj-a:001",
        ],
    )
    .await;
    assert_eq!(reg_a_conflict.status.code(), Some(5));
    assert!(String::from_utf8_lossy(&reg_a_conflict.stderr).contains("idempotency_conflict"));

    let reg_a_dup = apollo_cli(
        &root,
        &unrelated_cwd,
        &[
            "project",
            "register",
            "--project",
            "proj-a",
            "--scope-root",
            scope_a_str,
            "--grant-read",
            "--key",
            "c61.proj-a:002",
        ],
    )
    .await;
    assert_eq!(reg_a_dup.status.code(), Some(5));
    assert!(String::from_utf8_lossy(&reg_a_dup.stderr).contains("already_exists"));

    // Register second project proj-b for cross-project isolation checks.
    let reg_b = apollo_cli(
        &root,
        &unrelated_cwd,
        &[
            "project",
            "register",
            "--project",
            "proj-b",
            "--scope-root",
            scope_b_str,
            "--grant-read",
            "--key",
            "c61.proj-b:001",
        ],
    )
    .await;
    assert_eq!(reg_b.status.code(), Some(0));

    // Read scoped project metadata.
    let list_proj = apollo_cli(&root, &unrelated_cwd, &["project", "list"]).await;
    assert_eq!(list_proj.status.code(), Some(0));
    let list_proj_json: serde_json::Value = serde_json::from_slice(&list_proj.stdout).unwrap();
    assert_eq!(
        list_proj_json["data"]["projects"].as_array().unwrap().len(),
        2
    );

    let show_proj = apollo_cli(&root, &unrelated_cwd, &["project", "show", "proj-a"]).await;
    assert_eq!(show_proj.status.code(), Some(0));
    let show_proj_json: serde_json::Value = serde_json::from_slice(&show_proj.stdout).unwrap();
    assert_eq!(show_proj_json["data"]["grant_active"], true);

    // 4. Source registration checks: require --grant-read, reject '.'/'..' IDs, reject out-of-root paths.
    for bad_src_id in [".", ".."] {
        let bad_src = apollo_cli(
            &root,
            &unrelated_cwd,
            &[
                "source",
                "register",
                "--project",
                "proj-a",
                "--source",
                bad_src_id,
                "--path",
                "old.md",
                "--grant-read",
                "--key",
                "c61.bad-src-id:001",
            ],
        )
        .await;
        assert_eq!(bad_src.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&bad_src.stderr).contains("invalid_request"));
    }

    let no_grant_src = apollo_cli(
        &root,
        &unrelated_cwd,
        &[
            "source",
            "register",
            "--project",
            "proj-a",
            "--source",
            "src-old",
            "--path",
            "old.md",
            "--key",
            "c61.src.nogrant:001",
        ],
    )
    .await;
    assert_eq!(no_grant_src.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&no_grant_src.stderr).contains("invalid_request"));

    let out_of_root_abs = apollo_cli(
        &root,
        &unrelated_cwd,
        &[
            "source",
            "register",
            "--project",
            "proj-a",
            "--source",
            "escape-abs",
            "--path",
            outside_file.to_str().unwrap(),
            "--grant-read",
            "--key",
            "c61.src.escape-abs:001",
        ],
    )
    .await;
    assert_eq!(out_of_root_abs.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&out_of_root_abs.stderr).contains("scope_escape"));

    let out_of_root_rel = apollo_cli(
        &root,
        &unrelated_cwd,
        &[
            "source",
            "register",
            "--project",
            "proj-a",
            "--source",
            "escape-rel",
            "--path",
            "..\\outside\\secret.md",
            "--grant-read",
            "--key",
            "c61.src.escape-rel:001",
        ],
    )
    .await;
    assert_eq!(out_of_root_rel.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&out_of_root_rel.stderr).contains("scope_escape"));

    // Confirm rejected sources were never persisted or exposed.
    let list_empty = apollo_cli(
        &root,
        &unrelated_cwd,
        &["source", "list", "--project", "proj-a"],
    )
    .await;
    assert_eq!(list_empty.status.code(), Some(0));
    let list_empty_json: serde_json::Value = serde_json::from_slice(&list_empty.stdout).unwrap();
    assert!(list_empty_json["data"]["sources"]
        .as_array()
        .unwrap()
        .is_empty());

    // 5. Register two Markdown sources under proj-a and one under proj-b.
    let reg_old = apollo_cli(
        &root,
        &unrelated_cwd,
        &[
            "source",
            "register",
            "--project",
            "proj-a",
            "--source",
            "src-old",
            "--path",
            "old.md",
            "--grant-read",
            "--key",
            "c61.src-old:001",
        ],
    )
    .await;
    assert_eq!(
        reg_old.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&reg_old.stderr)
    );
    let reg_old_json: serde_json::Value = serde_json::from_slice(&reg_old.stdout).unwrap();
    assert_eq!(reg_old_json["data"]["replayed"], false);
    assert_eq!(reg_old_json["data"]["path"], "old.md");

    // Equivalent replay + changed-payload conflict on source registration.
    let reg_old_replay = apollo_cli(
        &root,
        &unrelated_cwd,
        &[
            "source",
            "register",
            "--project",
            "proj-a",
            "--source",
            "src-old",
            "--path",
            "old.md",
            "--grant-read",
            "--key",
            "c61.src-old:001",
        ],
    )
    .await;
    assert_eq!(reg_old_replay.status.code(), Some(0));
    let reg_old_replay_json: serde_json::Value =
        serde_json::from_slice(&reg_old_replay.stdout).unwrap();
    assert_eq!(reg_old_replay_json["data"]["replayed"], true);

    let reg_old_conflict = apollo_cli(
        &root,
        &unrelated_cwd,
        &[
            "source",
            "register",
            "--project",
            "proj-a",
            "--source",
            "src-old",
            "--path",
            "new.md",
            "--grant-read",
            "--key",
            "c61.src-old:001",
        ],
    )
    .await;
    assert_eq!(reg_old_conflict.status.code(), Some(5));
    assert!(String::from_utf8_lossy(&reg_old_conflict.stderr).contains("idempotency_conflict"));

    let reg_new = apollo_cli(
        &root,
        &unrelated_cwd,
        &[
            "source",
            "register",
            "--project",
            "proj-a",
            "--source",
            "src-new",
            "--path",
            scope_a.join("new.md").to_str().unwrap(),
            "--grant-read",
            "--key",
            "c61.src-new:001",
        ],
    )
    .await;
    assert_eq!(reg_new.status.code(), Some(0));

    let reg_b_src = apollo_cli(
        &root,
        &unrelated_cwd,
        &[
            "source",
            "register",
            "--project",
            "proj-b",
            "--source",
            "src-b",
            "--path",
            "other.md",
            "--grant-read",
            "--key",
            "c61.src-b:001",
        ],
    )
    .await;
    assert_eq!(reg_b_src.status.code(), Some(0));

    // 6. Cross-project source ID denial on show, revoke, and submit.
    let cross_show = apollo_cli(
        &root,
        &unrelated_cwd,
        &["source", "show", "--project", "proj-a", "src-b"],
    )
    .await;
    assert_eq!(cross_show.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&cross_show.stderr).contains("grant_revoked"));

    let cross_revoke = apollo_cli(
        &root,
        &unrelated_cwd,
        &["source", "revoke", "--project", "proj-a", "src-b"],
    )
    .await;
    assert_eq!(cross_revoke.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&cross_revoke.stderr).contains("grant_revoked"));

    let cross_submit = apollo_cli(
        &root,
        &unrelated_cwd,
        &[
            "submit",
            "--project",
            "proj-a",
            "--goal",
            "Cross-project source attempt",
            "--source",
            "src-old",
            "--source",
            "src-b",
            "--key",
            "c61.cross.submit:001",
        ],
    )
    .await;
    assert_eq!(cross_submit.status.code(), Some(5));
    assert!(String::from_utf8_lossy(&cross_submit.stderr).contains("not_found"));

    // 7. Submit and wait for the existing independently verified deterministic comparison.
    let submit = apollo_cli(
        &root,
        &unrelated_cwd,
        &[
            "submit",
            "--project",
            "proj-a",
            "--goal",
            "C6.1 fresh-profile provisioned comparison",
            "--source",
            "src-old",
            "--source",
            "src-new",
            "--key",
            "c61.compare:001",
        ],
    )
    .await;
    assert_eq!(
        submit.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&submit.stderr)
    );
    let submit_json: serde_json::Value = serde_json::from_slice(&submit.stdout).unwrap();
    let run_id: Uuid = submit_json["data"]["run_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();

    let wait = apollo_cli(&root, &unrelated_cwd, &["wait", &run_id.to_string()]).await;
    assert_eq!(
        wait.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&wait.stderr)
    );
    let wait_json: serde_json::Value = serde_json::from_slice(&wait.stdout).unwrap();
    assert_eq!(wait_json["data"]["state"], "succeeded");
    assert!(wait_json["data"]["decision"].is_null());

    let report_ref: Uuid = wait_json["data"]["outcome"]["report"]["ref_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let report_sha = wait_json["data"]["outcome"]["report"]["sha256"]
        .as_str()
        .unwrap()
        .to_string();
    let ev_refs: Vec<Uuid> = wait_json["data"]["outcome"]["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["ref_id"].as_str().unwrap().parse().unwrap())
        .collect();
    assert_eq!(ev_refs.len(), 2);

    let art_before = apollo_cli(
        &root,
        &unrelated_cwd,
        &["artifact", &run_id.to_string(), &report_ref.to_string()],
    )
    .await;
    assert_eq!(art_before.status.code(), Some(0));
    let art_before_json: serde_json::Value = serde_json::from_slice(&art_before.stdout).unwrap();
    let report_bytes_before = base64::engine::general_purpose::STANDARD
        .decode(art_before_json["data"]["bytes"].as_str().unwrap())
        .unwrap();
    assert_eq!(sha256_hex(&report_bytes_before), report_sha);

    // 8. Restart `apollo serve` from unrelated working directory and reopen exact verified result.
    serve.stop();
    let serve2 = ForegroundServe::spawn_from(&root, &unrelated_cwd);
    wait_status_ready(&root, &unrelated_cwd, Some(profile_id)).await;

    let show_after = apollo_cli(&root, &unrelated_cwd, &["show", &run_id.to_string()]).await;
    assert_eq!(show_after.status.code(), Some(0));
    let show_after_json: serde_json::Value = serde_json::from_slice(&show_after.stdout).unwrap();
    assert_eq!(show_after_json["data"]["state"], "succeeded");
    assert_eq!(
        show_after_json["data"]["outcome"]["report"]["sha256"],
        report_sha
    );

    let art_after = apollo_cli(
        &root,
        &unrelated_cwd,
        &["artifact", &run_id.to_string(), &report_ref.to_string()],
    )
    .await;
    assert_eq!(art_after.status.code(), Some(0));
    let art_after_json: serde_json::Value = serde_json::from_slice(&art_after.stdout).unwrap();
    let report_bytes_after = base64::engine::general_purpose::STANDARD
        .decode(art_after_json["data"]["bytes"].as_str().unwrap())
        .unwrap();
    assert_eq!(report_bytes_after, report_bytes_before);

    let ev0_after = apollo_cli(
        &root,
        &unrelated_cwd,
        &["evidence", &run_id.to_string(), &ev_refs[0].to_string()],
    )
    .await;
    assert_eq!(ev0_after.status.code(), Some(0));
    let ev0_json: serde_json::Value = serde_json::from_slice(&ev0_after.stdout).unwrap();
    let ev0_bytes = base64::engine::general_purpose::STANDARD
        .decode(ev0_json["data"]["bytes"].as_str().unwrap())
        .unwrap();
    assert_eq!(ev0_bytes, old_bytes);

    // 9. Typed API error parity checks via shared ApiClient.
    let client = ApiClient::connect(&root).await.expect("connect ApiClient");
    let api_no_grant = client
        .register_project(
            "c61.api.nogrant:001",
            &RegisterProject {
                project_id: "proj-c".into(),
                scope_root: scope_a_str.into(),
                grant_read: false,
            },
        )
        .await
        .expect_err("grant_read=false must fail");
    assert_eq!(api_no_grant.code(), "invalid_request");

    let api_not_found = client
        .get_project("missing-proj")
        .await
        .expect_err("missing project must fail");
    assert_eq!(api_not_found.code(), "not_found");

    let api_escape = client
        .register_source(
            "proj-a",
            "c61.api.escape:001",
            &RegisterSource {
                source_id: "escape-api".into(),
                path: outside_file.to_str().unwrap().into(),
                grant_read: true,
            },
        )
        .await
        .expect_err("out-of-root source must fail");
    assert_eq!(api_escape.code(), "scope_escape");

    // 10. Source revocation, repeated revocation, and registration replay after revocation.
    let rev_src1 = apollo_cli(
        &root,
        &unrelated_cwd,
        &["source", "revoke", "--project", "proj-a", "src-old"],
    )
    .await;
    assert_eq!(rev_src1.status.code(), Some(0));
    let rev_src1_json: serde_json::Value = serde_json::from_slice(&rev_src1.stdout).unwrap();
    assert_eq!(rev_src1_json["data"]["grant_active"], false);
    assert_eq!(rev_src1_json["data"]["already_revoked"], false);

    let rev_src2 = apollo_cli(
        &root,
        &unrelated_cwd,
        &["source", "revoke", "--project", "proj-a", "src-old"],
    )
    .await;
    assert_eq!(rev_src2.status.code(), Some(0));
    let rev_src2_json: serde_json::Value = serde_json::from_slice(&rev_src2.stdout).unwrap();
    assert_eq!(rev_src2_json["data"]["already_revoked"], true);

    // Replay original registration after revocation returns receipt WITHOUT restoring authority.
    let replay_after_rev = apollo_cli(
        &root,
        &unrelated_cwd,
        &[
            "source",
            "register",
            "--project",
            "proj-a",
            "--source",
            "src-old",
            "--path",
            "old.md",
            "--grant-read",
            "--key",
            "c61.src-old:001",
        ],
    )
    .await;
    assert_eq!(replay_after_rev.status.code(), Some(0));
    let replay_after_rev_json: serde_json::Value =
        serde_json::from_slice(&replay_after_rev.stdout).unwrap();
    assert_eq!(replay_after_rev_json["data"]["replayed"], true);

    // Authority remains revoked for source metadata (list & show), new work, and historical evidence.
    // While proj-a is still active, `source list` omits revoked `src-old` and only exposes active `src-new`.
    let list_active_srcs = apollo_cli(
        &root,
        &unrelated_cwd,
        &["source", "list", "--project", "proj-a"],
    )
    .await;
    assert_eq!(list_active_srcs.status.code(), Some(0));
    let list_active_srcs_json: serde_json::Value =
        serde_json::from_slice(&list_active_srcs.stdout).unwrap();
    let active_srcs = list_active_srcs_json["data"]["sources"].as_array().unwrap();
    assert_eq!(active_srcs.len(), 1);
    assert_eq!(active_srcs[0]["source_id"], "src-new");

    let show_rev_src = apollo_cli(
        &root,
        &unrelated_cwd,
        &["source", "show", "--project", "proj-a", "src-old"],
    )
    .await;
    assert_eq!(show_rev_src.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&show_rev_src.stderr).contains("grant_revoked"));

    let submit_after_rev = apollo_cli(
        &root,
        &unrelated_cwd,
        &[
            "submit",
            "--project",
            "proj-a",
            "--goal",
            "Should be denied after revocation",
            "--source",
            "src-old",
            "--source",
            "src-new",
            "--key",
            "c61.compare.denied:001",
        ],
    )
    .await;
    assert_eq!(submit_after_rev.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&submit_after_rev.stderr).contains("grant_revoked"));

    let ev_after_rev = apollo_cli(
        &root,
        &unrelated_cwd,
        &["evidence", &run_id.to_string(), &ev_refs[0].to_string()],
    )
    .await;
    assert_eq!(ev_after_rev.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&ev_after_rev.stderr).contains("grant_revoked"));

    // Historical run snapshot remains readable by the authenticated profile.
    let snap_after_rev = apollo_cli(&root, &unrelated_cwd, &["show", &run_id.to_string()]).await;
    assert_eq!(snap_after_rev.status.code(), Some(0));

    // 11. Project revocation, repeated revocation, replay after revocation, and denial.
    let rev_proj1 = apollo_cli(&root, &unrelated_cwd, &["project", "revoke", "proj-a"]).await;
    assert_eq!(rev_proj1.status.code(), Some(0));
    let rev_proj1_json: serde_json::Value = serde_json::from_slice(&rev_proj1.stdout).unwrap();
    assert_eq!(rev_proj1_json["data"]["already_revoked"], false);

    let rev_proj2 = apollo_cli(&root, &unrelated_cwd, &["project", "revoke", "proj-a"]).await;
    assert_eq!(rev_proj2.status.code(), Some(0));
    let rev_proj2_json: serde_json::Value = serde_json::from_slice(&rev_proj2.stdout).unwrap();
    assert_eq!(rev_proj2_json["data"]["already_revoked"], true);

    let replay_proj_after_rev = apollo_cli(
        &root,
        &unrelated_cwd,
        &[
            "project",
            "register",
            "--project",
            "proj-a",
            "--scope-root",
            scope_a_str,
            "--grant-read",
            "--key",
            "c61.proj-a:001",
        ],
    )
    .await;
    assert_eq!(replay_proj_after_rev.status.code(), Some(0));
    let replay_proj_json: serde_json::Value =
        serde_json::from_slice(&replay_proj_after_rev.stdout).unwrap();
    assert_eq!(replay_proj_json["data"]["replayed"], true);

    // After project revocation, `project list` omits revoked `proj-a` (only active `proj-b` remains)
    // and `project show proj-a` returns `403 grant_revoked` (exit 4) without exposing its scope_root.
    let list_after_proj_rev = apollo_cli(&root, &unrelated_cwd, &["project", "list"]).await;
    assert_eq!(list_after_proj_rev.status.code(), Some(0));
    let list_after_proj_rev_json: serde_json::Value =
        serde_json::from_slice(&list_after_proj_rev.stdout).unwrap();
    let remaining_projects = list_after_proj_rev_json["data"]["projects"]
        .as_array()
        .unwrap();
    assert_eq!(remaining_projects.len(), 1);
    assert_eq!(remaining_projects[0]["project_id"], "proj-b");

    let show_rev_proj = apollo_cli(&root, &unrelated_cwd, &["project", "show", "proj-a"]).await;
    assert_eq!(show_rev_proj.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&show_rev_proj.stderr).contains("grant_revoked"));
    assert!(show_rev_proj.stdout.is_empty());

    let api_rev_proj = client
        .get_project("proj-a")
        .await
        .expect_err("revoked project show must fail via ApiClient");
    assert_eq!(api_rev_proj.code(), "grant_revoked");
    let api_dot_id = client
        .get_project("..")
        .await
        .expect_err("dot-dot project_id must fail client-side");
    assert_eq!(api_dot_id.code(), "invalid_request");

    let list_rev_sources = apollo_cli(
        &root,
        &unrelated_cwd,
        &["source", "list", "--project", "proj-a"],
    )
    .await;
    assert_eq!(list_rev_sources.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&list_rev_sources.stderr).contains("grant_revoked"));

    let art_after_rev = apollo_cli(
        &root,
        &unrelated_cwd,
        &["artifact", &run_id.to_string(), &report_ref.to_string()],
    )
    .await;
    assert_eq!(art_after_rev.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&art_after_rev.stderr).contains("grant_revoked"));

    serve2.stop();
}

#[tokio::test]
async fn c61_junction_escape_rejected_before_persisting_or_exposing() {
    let dir = tempdir().unwrap();
    let unrelated_cwd = dir.path().join("unrelated-cwd");
    let root = dir.path().join("fresh-data");
    let scope = dir.path().join("scope");
    let outside = dir.path().join("outside");
    let outside_nested = outside.join("nested");
    std::fs::create_dir_all(&unrelated_cwd).unwrap();
    std::fs::create_dir_all(&scope).unwrap();
    std::fs::create_dir_all(&outside_nested).unwrap();
    std::fs::write(outside.join("secret.md"), b"# Secret\n\nVia junction.\n").unwrap();

    let junction = scope.join("linked");
    let mklink = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&junction)
        .arg(&outside)
        .output()
        .expect("run mklink /J");
    assert!(
        mklink.status.success(),
        "mklink /J failed: stdout={} stderr={}",
        String::from_utf8_lossy(&mklink.stdout),
        String::from_utf8_lossy(&mklink.stderr)
    );

    let serve = ForegroundServe::spawn_from(&root, &unrelated_cwd);
    wait_status_ready(&root, &unrelated_cwd, None).await;

    // 1a. Registering a junction directly as scope_root fails with scope_escape (exit 4).
    let reg_junc_proj = apollo_cli(
        &root,
        &unrelated_cwd,
        &[
            "project",
            "register",
            "--project",
            "junc-proj",
            "--scope-root",
            junction.to_str().unwrap(),
            "--grant-read",
            "--key",
            "c61.junc.proj:001",
        ],
    )
    .await;
    assert_eq!(reg_junc_proj.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&reg_junc_proj.stderr).contains("scope_escape"));

    // 1b. Registering a regular child directory beneath a junction ancestor also fails with scope_escape (exit 4).
    let reg_anc_junc_proj = apollo_cli(
        &root,
        &unrelated_cwd,
        &[
            "project",
            "register",
            "--project",
            "anc-junc-proj",
            "--scope-root",
            junction.join("nested").to_str().unwrap(),
            "--grant-read",
            "--key",
            "c61.anc-junc.proj:001",
        ],
    )
    .await;
    assert_eq!(reg_anc_junc_proj.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&reg_anc_junc_proj.stderr).contains("scope_escape"));

    // 2. Register valid project scope, then attempt to register source through the junction.
    let reg_ok = apollo_cli(
        &root,
        &unrelated_cwd,
        &[
            "project",
            "register",
            "--project",
            "real-proj",
            "--scope-root",
            scope.to_str().unwrap(),
            "--grant-read",
            "--key",
            "c61.real.proj:001",
        ],
    )
    .await;
    assert_eq!(reg_ok.status.code(), Some(0));

    let reg_junc_src = apollo_cli(
        &root,
        &unrelated_cwd,
        &[
            "source",
            "register",
            "--project",
            "real-proj",
            "--source",
            "junc-src",
            "--path",
            "linked\\secret.md",
            "--grant-read",
            "--key",
            "c61.junc.src:001",
        ],
    )
    .await;
    assert_eq!(reg_junc_src.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&reg_junc_src.stderr).contains("scope_escape"));

    // Confirm nothing was persisted or exposed.
    let list_src = apollo_cli(
        &root,
        &unrelated_cwd,
        &["source", "list", "--project", "real-proj"],
    )
    .await;
    assert_eq!(list_src.status.code(), Some(0));
    let list_json: serde_json::Value = serde_json::from_slice(&list_src.stdout).unwrap();
    assert!(list_json["data"]["sources"].as_array().unwrap().is_empty());

    serve.stop();
}

#[tokio::test]
async fn c61_v5_c4_c5_profile_upgrade_preserves_grants_runs_and_evidence() {
    let dir = tempdir().unwrap();
    let unrelated_cwd = dir.path().join("unrelated-cwd");
    let root = dir.path().join("legacy-v5-data");
    let scope = dir.path().join("legacy-scope");
    std::fs::create_dir_all(&unrelated_cwd).unwrap();
    std::fs::create_dir_all(&scope).unwrap();

    let old_bytes = b"# Legacy Policy v1\n\nRetention: 14 days\n".to_vec();
    let new_bytes = b"# Legacy Policy v2\n\nRetention: 60 days\n".to_vec();
    std::fs::write(scope.join("old.md"), &old_bytes).unwrap();
    std::fs::write(scope.join("new.md"), &new_bytes).unwrap();
    std::fs::write(scope.join("extra.md"), b"# Revoked Extra\n").unwrap();

    // Establish a C4/C5-representative baseline profile with active & already-revoked
    // fixture project/source records plus a verified run.
    let (
        profile_id,
        run_id,
        report_ref,
        report_sha,
        report_bytes_baseline,
        ev_refs,
        ev_baseline_bytes,
    ) = {
        let svc = start_service(&root).await.expect("start baseline service");
        let profile_id = svc.profile_id;
        svc.store
            .register_fixture_project_with_scope("legacy-proj", &scope)
            .unwrap();
        svc.store
            .register_fixture_source("legacy-proj", "legacy-old", Some("old.md"))
            .unwrap();
        svc.store
            .register_fixture_source("legacy-proj", "legacy-new", Some("new.md"))
            .unwrap();
        // Already-revoked legacy source & project records in the v5 baseline.
        svc.store
            .register_fixture_source("legacy-proj", "legacy-revoked-src", Some("extra.md"))
            .unwrap();
        svc.store
            .revoke_fixture_source("legacy-proj", "legacy-revoked-src")
            .unwrap();
        svc.store
            .register_fixture_project_with_scope("legacy-revoked-proj", &scope)
            .unwrap();
        svc.store
            .revoke_fixture_project("legacy-revoked-proj")
            .unwrap();

        let client = ApiClient::connect(&root).await.unwrap();
        let adm = client
            .submit_task(
                "c45.legacy.submit:001",
                &apollo_core::wire::Submit {
                    project_id: "legacy-proj".into(),
                    goal: "C4/C5 baseline verified comparison".into(),
                    source_ids: vec!["legacy-old".into(), "legacy-new".into()],
                },
            )
            .await
            .unwrap();
        let run_id = adm.data.run_id;
        let snap = client.wait_for_run(run_id).await.unwrap();
        assert_eq!(snap.state, apollo_core::wire::RunState::Succeeded);
        let outcome = snap.outcome.as_ref().unwrap();
        let report_ref = outcome.report.as_ref().unwrap().ref_id;
        let report_sha = outcome.report.as_ref().unwrap().sha256.clone().unwrap();
        let ev_refs: Vec<Uuid> = outcome.evidence.iter().map(|e| e.ref_id).collect();
        assert_eq!(ev_refs.len(), 2);
        let art = client.get_artifact(run_id, report_ref).await.unwrap();
        let report_bytes = base64::engine::general_purpose::STANDARD
            .decode(&art.data.bytes)
            .unwrap();
        assert_eq!(sha256_hex(&report_bytes), report_sha);

        let mut ev_baseline_bytes = Vec::with_capacity(ev_refs.len());
        for ev_ref in &ev_refs {
            let ev = client.get_evidence(run_id, *ev_ref).await.unwrap();
            let raw = base64::engine::general_purpose::STANDARD
                .decode(&ev.data.bytes)
                .unwrap();
            assert_eq!(sha256_hex(&raw), ev.data.sha256);
            ev_baseline_bytes.push((raw, ev.data.sha256));
        }

        svc.shutdown().await.unwrap();
        (
            profile_id,
            run_id,
            report_ref,
            report_sha,
            report_bytes,
            ev_refs,
            ev_baseline_bytes,
        )
    };

    // Convert SQLite state to the exact C4/C5 v5 schema (no provisioning_receipts, db_schema_version = 5).
    {
        let conn = rusqlite::Connection::open(root.join("state.sqlite")).unwrap();
        conn.execute_batch(
            "DROP TABLE IF EXISTS provisioning_receipts;
             UPDATE meta SET value = '5' WHERE key = 'db_schema_version';",
        )
        .unwrap();
        let ver: String = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'db_schema_version'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(ver, "5");
    }

    // Start normal `apollo serve` from unrelated working directory to trigger v5 -> v6 upgrade.
    let serve = ForegroundServe::spawn_from(&root, &unrelated_cwd);
    wait_status_ready(&root, &unrelated_cwd, Some(profile_id)).await;

    let status_out = apollo_cli(&root, &unrelated_cwd, &["status"]).await;
    assert_eq!(status_out.status.code(), Some(0));
    let status_json: serde_json::Value = serde_json::from_slice(&status_out.stdout).unwrap();
    assert_eq!(
        status_json["data"]["schema_version"],
        apollo_core::DB_SCHEMA_VERSION
    );
    assert_eq!(status_json["data"]["profile_id"], profile_id.to_string());

    // Persisted C4/C5 project & source grants and IDs are preserved, and already-revoked
    // legacy records stay hidden from lists and denied on show.
    let proj_list = apollo_cli(&root, &unrelated_cwd, &["project", "list"]).await;
    assert_eq!(proj_list.status.code(), Some(0));
    let proj_list_json: serde_json::Value = serde_json::from_slice(&proj_list.stdout).unwrap();
    let active_projects = proj_list_json["data"]["projects"].as_array().unwrap();
    assert_eq!(active_projects.len(), 1);
    assert_eq!(active_projects[0]["project_id"], "legacy-proj");

    let rev_proj_show = apollo_cli(
        &root,
        &unrelated_cwd,
        &["project", "show", "legacy-revoked-proj"],
    )
    .await;
    assert_eq!(rev_proj_show.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&rev_proj_show.stderr).contains("grant_revoked"));

    let proj_show = apollo_cli(&root, &unrelated_cwd, &["project", "show", "legacy-proj"]).await;
    assert_eq!(proj_show.status.code(), Some(0));
    let proj_json: serde_json::Value = serde_json::from_slice(&proj_show.stdout).unwrap();
    assert_eq!(proj_json["data"]["grant_active"], true);

    let src_list = apollo_cli(
        &root,
        &unrelated_cwd,
        &["source", "list", "--project", "legacy-proj"],
    )
    .await;
    assert_eq!(src_list.status.code(), Some(0));
    let src_list_json: serde_json::Value = serde_json::from_slice(&src_list.stdout).unwrap();
    let active_srcs = src_list_json["data"]["sources"].as_array().unwrap();
    assert_eq!(active_srcs.len(), 2);
    assert!(active_srcs
        .iter()
        .all(|s| s["source_id"] != "legacy-revoked-src"));

    let rev_src_show = apollo_cli(
        &root,
        &unrelated_cwd,
        &[
            "source",
            "show",
            "--project",
            "legacy-proj",
            "legacy-revoked-src",
        ],
    )
    .await;
    assert_eq!(rev_src_show.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&rev_src_show.stderr).contains("grant_revoked"));

    // Exact baseline run, report, and BOTH evidence refs & bytes reopen unchanged after upgrade.
    let show_run = apollo_cli(&root, &unrelated_cwd, &["show", &run_id.to_string()]).await;
    assert_eq!(show_run.status.code(), Some(0));
    let show_json: serde_json::Value = serde_json::from_slice(&show_run.stdout).unwrap();
    assert_eq!(show_json["data"]["state"], "succeeded");
    assert_eq!(show_json["data"]["outcome"]["report"]["sha256"], report_sha);

    let art_after = apollo_cli(
        &root,
        &unrelated_cwd,
        &["artifact", &run_id.to_string(), &report_ref.to_string()],
    )
    .await;
    assert_eq!(art_after.status.code(), Some(0));
    let art_json: serde_json::Value = serde_json::from_slice(&art_after.stdout).unwrap();
    let report_bytes_after = base64::engine::general_purpose::STANDARD
        .decode(art_json["data"]["bytes"].as_str().unwrap())
        .unwrap();
    assert_eq!(report_bytes_after, report_bytes_baseline);

    for (idx, (ev_ref, (expected_bytes, expected_sha))) in
        ev_refs.iter().zip(ev_baseline_bytes.iter()).enumerate()
    {
        let ev_after = apollo_cli(
            &root,
            &unrelated_cwd,
            &["evidence", &run_id.to_string(), &ev_ref.to_string()],
        )
        .await;
        assert_eq!(ev_after.status.code(), Some(0), "evidence[{idx}] failed");
        let ev_json: serde_json::Value = serde_json::from_slice(&ev_after.stdout).unwrap();
        assert_eq!(ev_json["data"]["sha256"], *expected_sha);
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(ev_json["data"]["bytes"].as_str().unwrap())
            .unwrap();
        assert_eq!(&decoded, expected_bytes);
    }

    // Existing authority limits remain enforced on upgraded records after revocation.
    let rev = apollo_cli(&root, &unrelated_cwd, &["project", "revoke", "legacy-proj"]).await;
    assert_eq!(rev.status.code(), Some(0));

    let art_denied = apollo_cli(
        &root,
        &unrelated_cwd,
        &["artifact", &run_id.to_string(), &report_ref.to_string()],
    )
    .await;
    assert_eq!(art_denied.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&art_denied.stderr).contains("grant_revoked"));

    serve.stop();
}
