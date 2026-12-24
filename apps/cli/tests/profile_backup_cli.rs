#![cfg(windows)]

//! R1.0a — `apollo-runner profile backup …` through a runner and `apollo-runner profile restore`
//! offline, on disposable profiles (`contracts/v1/profile-backup.md`).

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use apollo_client::profile;
use serde_json::Value;
use tempfile::tempdir;
use tokio::process::Command as AsyncCommand;

fn apollo_exe() -> &'static str {
    env!("CARGO_BIN_EXE_apollo-runner")
}

struct Serve(Child);

impl Drop for Serve {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn serve(root: &Path, cwd: &Path) -> Serve {
    let child = Command::new(apollo_exe())
        .current_dir(cwd)
        .args(["serve", "--data-dir"])
        .arg(root)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn apollo serve");
    let serve = Serve(child);
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(30) {
        if profile::read_discovery(root).is_ok() {
            return serve;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("discovery not published");
}

async fn cli(root: &Path, cwd: &Path, args: &[&str]) -> std::process::Output {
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

fn json(out: &std::process::Output) -> Value {
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stdout)))
}

async fn ready(root: &Path, cwd: &Path) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while cli(root, cwd, &["status"]).await.status.code() != Some(0) {
        assert!(Instant::now() < deadline, "service did not become ready");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

#[tokio::test]
async fn backup_through_the_runner_and_restore_offline() {
    let dir = tempdir().unwrap();
    let cwd = dir.path().join("cwd");
    let root = dir.path().join("data");
    let dest = dir.path().join("backups");
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::create_dir_all(&dest).unwrap();
    let serve_a = serve(&root, &cwd);
    ready(&root, &cwd).await;
    let caps = json(&cli(&root, &cwd, &["capabilities"]).await);
    assert_eq!(caps["data"]["features"]["profile_backup"], true);
    let out = cli(
        &root,
        &cwd,
        &[
            "workspace",
            "select",
            "--portable-default",
            "--mode",
            "create",
            "--expected-binding-rev",
            "0",
            "--key",
            "sel",
        ],
    )
    .await;
    assert_eq!(out.status.code(), Some(0), "{out:?}");

    let plan = json(
        &cli(
            &root,
            &cwd,
            &["profile", "backup", "plan", "--destination", &s(&dest)],
        )
        .await,
    );
    assert_eq!(plan["data"]["workspace"]["state"], "included", "{plan}");
    let plan_id = plan["data"]["plan_id"].as_str().unwrap().to_string();
    let out = cli(
        &root,
        &cwd,
        &[
            "profile", "backup", "create", "--plan", &plan_id, "--key", "pb",
        ],
    )
    .await;
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let op_id = json(&out)["data"]["operation_id"]
        .as_str()
        .unwrap()
        .to_string();
    let deadline = Instant::now() + Duration::from_secs(30);
    let done = loop {
        let v = json(&cli(&root, &cwd, &["profile", "backup", "status", &op_id]).await);
        if v["data"]["state"] != "running" {
            break v["data"].clone();
        }
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(done["state"], "committed", "{done}");
    let folder: PathBuf = dest.join(done["backup_name"].as_str().unwrap());

    // Restore offline. The live profile root is not a fresh destination.
    let restored = dir.path().join("restored");
    let out = cli(
        &root,
        &cwd,
        &["profile", "restore", "--backup", &s(&folder)],
    )
    .await;
    assert_eq!(out.status.code(), Some(5), "{out:?}");
    assert_eq!(
        json(&out)["error"]["details"]["reason"],
        "destination_not_empty"
    );
    let out = cli(
        &restored,
        &cwd,
        &["profile", "restore", "--backup", &s(&folder), "--json"],
    )
    .await;
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let report = json(&out);
    let live = json(&cli(&root, &cwd, &["status"]).await);
    assert_eq!(report["profile_id"], live["data"]["profile_id"]);
    assert_eq!(report["workspace"]["state"], "restored");
    assert_eq!(report["schedules"], "paused");
    let out = cli(
        &restored,
        &cwd,
        &["profile", "restore", "--backup", &s(&folder)],
    )
    .await;
    assert_eq!(out.status.code(), Some(5));
    assert_eq!(json(&out)["error"]["code"], "profile_restore_refused");
    assert_eq!(
        json(&out)["error"]["details"]["reason"],
        "destination_not_empty"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !stderr.contains(&s(dir.path())),
        "the support line names a path: {stderr}"
    );

    // A newer-schema backup is refused before anything is written.
    let newer = dir.path().join("newer");
    std::fs::create_dir_all(&newer).unwrap();
    for e in walk(&folder) {
        let rel = e.strip_prefix(&folder).unwrap();
        let to = newer.join(rel);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::copy(&e, &to).unwrap();
    }
    let mpath = newer.join("profile-manifest.json");
    let mut m: Value = serde_json::from_slice(&std::fs::read(&mpath).unwrap()).unwrap();
    m["schema_version"] = Value::from(apollo_core::DB_SCHEMA_VERSION + 1);
    std::fs::write(&mpath, serde_json::to_vec(&m).unwrap()).unwrap();
    let never = dir.path().join("never");
    let out = cli(
        &never,
        &cwd,
        &["profile", "restore", "--backup", &s(&newer)],
    )
    .await;
    assert_eq!(out.status.code(), Some(5));
    assert_eq!(json(&out)["error"]["details"]["reason"], "newer_schema");
    assert!(!never.exists());

    // The restored profile starts and keeps its identity and workspace.
    drop(serve_a);
    let _serve_b = serve(&restored, &cwd);
    ready(&restored, &cwd).await;
    let status = json(&cli(&restored, &cwd, &["status"]).await);
    assert_eq!(status["data"]["profile_id"], report["profile_id"]);
    let ws = json(&cli(&restored, &cwd, &["workspace", "status"]).await);
    assert_eq!(ws["data"]["state"], "ready", "{ws}");
}

fn walk(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            if e.file_type().unwrap().is_dir() {
                stack.push(e.path());
            } else {
                out.push(e.path());
            }
        }
    }
    out
}
