#![cfg(windows)]

//! V7: the runner outlives the native window, inside and outside a restrictive job.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use common::native::{processes_under, Desktop, Job};
use common::{stage_portable_bundle, TestDir};
use serde_json::Value;

/// Independent evidence from the CLI: the instance ID while the runner serves.
fn serving_instance(bundle: &Path) -> Option<Value> {
    let output = Command::new(bundle.join("apollo-runner.exe"))
        .arg("--data-dir")
        .arg(bundle.join("data"))
        .arg("status")
        .output()
        .unwrap();
    output.status.success().then(|| {
        let status: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(status["data"]["state"], "ready");
        status["data"]["instance_id"].clone()
    })
}

fn runner_pids(dir: &Path) -> Vec<u32> {
    processes_under(dir)
        .into_iter()
        .filter(|(_, image)| image.ends_with("apollo-runner.exe"))
        .map(|(pid, _)| pid)
        .collect()
}

#[test]
fn v7_runner_survives_window_and_job_close() {
    let dir = TestDir::new();
    let bundle = dir.path().join("bundle");
    stage_portable_bundle(&bundle);
    let mut desktop = Desktop::start(&bundle, dir.path());
    let ready = desktop.ready();
    assert_eq!(ready["attach"]["runner_owned_by_desktop"], true);
    assert_eq!(ready["attach"]["warnings"], serde_json::json!([]));
    let runner = runner_pids(dir.path());
    assert_eq!(runner.len(), 1);

    assert_eq!(desktop.close(), 0);
    drop(desktop.job.take());
    std::thread::sleep(Duration::from_millis(500));

    assert_eq!(runner_pids(dir.path()), runner);
    assert_eq!(
        serving_instance(&bundle).as_ref(),
        Some(&ready["attach"]["instance_id"])
    );
}

#[test]
fn v7_job_without_breakaway_is_reported() {
    let dir = TestDir::new();
    let bundle = dir.path().join("bundle");
    stage_portable_bundle(&bundle);
    let mut desktop = Desktop::start_with(&bundle, dir.path(), Job::kill_on_close(false), |_| {});
    let ready = desktop.ready();
    assert_eq!(
        ready["attach"]["warnings"],
        serde_json::json!(["runner_job_bound"])
    );

    // The window alone does not stop the runner. Closing the host job does, as the warning says.
    assert_eq!(desktop.close(), 0);
    assert_eq!(
        serving_instance(&bundle).as_ref(),
        Some(&ready["attach"]["instance_id"])
    );
    drop(desktop.job.take());
    let deadline = Instant::now() + Duration::from_secs(10);
    while !runner_pids(dir.path()).is_empty() {
        assert!(Instant::now() < deadline, "job-bound runner is still alive");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(serving_instance(&bundle), None);
}

#[test]
fn a_failed_assertion_leaves_no_process_behind() {
    let path: Mutex<Option<PathBuf>> = Mutex::new(None);
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let dir = TestDir::new();
        *path.lock().unwrap() = Some(dir.path().to_path_buf());
        let bundle = dir.path().join("bundle");
        stage_portable_bundle(&bundle);
        let desktop = Desktop::start(&bundle, dir.path());
        desktop.ready();
        assert_eq!(processes_under(dir.path()).len(), 2);
        panic!("deliberate");
    }))
    .unwrap_err();
    assert_eq!(failure.downcast_ref::<&str>(), Some(&"deliberate"));
    let path = path.into_inner().unwrap().unwrap();
    assert!(!path.exists(), "WebView2 or a runner still holds {path:?}");
}
