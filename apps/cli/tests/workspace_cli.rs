#![cfg(windows)]

//! FD1.2 — the CLI `workspace` journey on a fresh profile, and the `doc` commands: reads open with
//! `features.document_reads`, writes fail closed with `capability_unavailable` until the runner
//! advertises `features.documents`.

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use apollo_client::profile;
use serde_json::{json, Value};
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
async fn workspace_journey_and_gated_doc_commands() {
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
    let json =
        |out: &std::process::Output| -> Value { serde_json::from_slice(&out.stdout).unwrap() };
    let run = |args: &'static [&'static str]| cli(&root, &cwd, args);

    let caps = json(&run(&["capabilities"]).await);
    assert_eq!(caps["data"]["features"]["workspace"], true);
    assert_eq!(caps["data"]["features"]["document_reads"], true);
    assert_ne!(caps["data"]["features"]["documents"], true);

    // A fresh profile: nothing is chosen and nothing exists yet.
    let out = run(&["workspace", "status"]).await;
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let status = json(&out)["data"].take();
    assert_eq!(
        (&status["state"], &status["setup"], &status["binding_rev"]),
        (&json!("unselected"), &json!("first_use"), &json!(0)),
        "{status}"
    );
    let check = json(&run(&["workspace", "check", "--portable-default"]).await);
    assert_eq!(check["data"]["verdict"], "create", "{check}");
    assert!(
        !root.join("workspace").exists(),
        "status and check create nothing"
    );

    // Select once. The same key and payload replay the receipt.
    const SELECT: &[&str] = &[
        "workspace",
        "select",
        "--portable-default",
        "--mode",
        "create",
        "--expected-binding-rev",
        "0",
        "--key",
        "cli-select",
    ];
    let first = json(&run(SELECT).await);
    assert_eq!(
        (&first["data"]["binding_rev"], &first["data"]["replayed"]),
        (&json!(1), &json!(false)),
        "{first}"
    );
    let again = json(&run(SELECT).await);
    assert_eq!(again["data"]["replayed"], true, "{again}");
    assert_eq!(again["data"]["workspace_id"], first["data"]["workspace_id"]);
    let status = json(&run(&["workspace", "status"]).await)["data"].take();
    assert_eq!(
        (&status["state"], &status["setup"], &status["binding_rev"]),
        (&json!("ready"), &json!("complete"), &json!(1)),
        "{status}"
    );

    // A stale binding revision is a typed refusal with its support line.
    let out = run(&[
        "workspace",
        "select",
        "--portable-default",
        "--mode",
        "create",
        "--expected-binding-rev",
        "0",
        "--key",
        "cli-stale",
    ])
    .await;
    assert_eq!(out.status.code(), Some(5), "{out:?}");
    assert_eq!(json(&out)["error"]["code"], "binding_conflict");
    assert!(String::from_utf8_lossy(&out.stderr).contains("binding_conflict:"));

    // An unsuitable folder is refused before anything is written.
    let busy = dir.path().join("busy");
    std::fs::create_dir_all(&busy).unwrap();
    std::fs::write(busy.join("notes.txt"), "x").unwrap();
    let busy = busy.to_str().unwrap().to_string();
    let out = cli(&root, &cwd, &["workspace", "check", "--root", &busy]).await;
    let check = json(&out);
    assert_eq!(check["data"]["verdict"], "rejected", "{check}");

    // Reads are open with `features.document_reads`. Writes stay closed until the runner
    // advertises documents.
    let out = run(&["doc", "collections"]).await;
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(json(&out)["data"]["items"].is_array(), "{out:?}");
    let collection = "00000000-0000-0000-0000-000000000000";
    let note = dir.path().join("note.md");
    std::fs::write(&note, "# Note\n").unwrap();
    let note = note.to_str().unwrap().to_string();
    let out = cli(
        &root,
        &cwd,
        &[
            "doc",
            "create",
            "--collection",
            collection,
            "--path",
            "a.md",
            "--file",
            &note,
            "--key",
            "cli-doc",
        ],
    )
    .await;
    assert_eq!(out.status.code(), Some(5), "{out:?}");
    let body = json(&out);
    assert_eq!(body["error"]["code"], "capability_unavailable");
    assert_eq!(body["error"]["details"]["feature"], "documents");
    assert!(String::from_utf8_lossy(&out.stderr).contains("capability_unavailable:"));

    // A target is exactly one of the portable default or an external root.
    let out = run(&[
        "workspace",
        "check",
        "--portable-default",
        "--root",
        "C:\\x",
    ])
    .await;
    assert_eq!(out.status.code(), Some(2));
}
