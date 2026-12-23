#![cfg(windows)]

//! FD1.2a — CLI gating for `workspace` and `doc` commands. Until the runner advertises
//! `features.workspace` and `features.documents`, each command fails closed with
//! `capability_unavailable` before any workspace route is called.

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use apollo_client::profile;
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

#[tokio::test]
async fn workspace_and_doc_commands_fail_closed_until_advertised() {
    let dir = tempdir().unwrap();
    let cwd = dir.path().join("cwd");
    let root = dir.path().join("data");
    std::fs::create_dir_all(&cwd).unwrap();
    let _serve = serve(&root, &cwd);

    let deadline = Instant::now() + Duration::from_secs(15);
    while cli(&root, &cwd, &["status"]).await.status.code() != Some(0) {
        assert!(Instant::now() < deadline, "service did not become ready");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let caps = cli(&root, &cwd, &["capabilities"]).await;
    let caps: serde_json::Value = serde_json::from_slice(&caps.stdout).unwrap();
    assert_ne!(caps["data"]["features"]["workspace"], true);
    assert_ne!(caps["data"]["features"]["documents"], true);

    let commands: [(&[&str], &str); 4] = [
        (&["workspace", "status"], "workspace"),
        (&["workspace", "check", "--portable-default"], "workspace"),
        (
            &[
                "workspace",
                "select",
                "--portable-default",
                "--mode",
                "create",
                "--expected-binding-rev",
                "0",
                "--key",
                "k1",
            ],
            "workspace",
        ),
        (&["doc", "collections"], "documents"),
    ];
    for (args, feature) in commands {
        let out = cli(&root, &cwd, args).await;
        assert_eq!(out.status.code(), Some(5), "{args:?}");
        let body: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(body["error"]["code"], "capability_unavailable", "{args:?}");
        assert_eq!(body["error"]["details"]["feature"], feature, "{args:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("capability_unavailable:"), "{stderr}");
    }
    // A gated select never created or bound the portable default.
    assert!(!root.join("workspace").exists());

    // A target is exactly one of the portable default or an external root.
    let out = cli(
        &root,
        &cwd,
        &[
            "workspace",
            "check",
            "--portable-default",
            "--root",
            "C:\\x",
        ],
    )
    .await;
    assert_eq!(out.status.code(), Some(2));
}
