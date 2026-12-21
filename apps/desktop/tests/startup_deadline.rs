#![cfg(windows)]

//! Startup deadline regression — runner never publishes discovery within the window.

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use apollo_desktop::spawn::{spawn_runner, wait_for_attach_after_spawn};
use apollo_desktop::{launch, AttachState, LaunchOptions};
use common::{
    copy_file, shutdown_root, stage_portable_bundle, startup_deadline_stub_exe, OwnedServe, TestDir,
};

const NEVER_READY_DEADLINE: Duration = Duration::from_millis(800);

fn stage_bundle_with_parked_runner(bundle_dir: &Path) {
    stage_portable_bundle(bundle_dir);
    copy_file(
        &startup_deadline_stub_exe(),
        &bundle_dir.join("apollo-runner.exe"),
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn startup_deadline_poll_respects_override_without_launch() {
    let dir = TestDir::new();
    let bundle = dir.path().join("bundle");
    stage_bundle_with_parked_runner(&bundle);
    let root = bundle.join("data");
    std::fs::create_dir_all(&root).unwrap();
    let (mut child, _) = spawn_runner(&bundle.join("apollo-runner.exe"), &root).unwrap();
    let started = Instant::now();
    let observation = wait_for_attach_after_spawn(&root, &mut child, Some(NEVER_READY_DEADLINE))
        .await
        .expect("poll completes");
    let elapsed = started.elapsed();
    assert!(
        elapsed >= NEVER_READY_DEADLINE - Duration::from_millis(200),
        "poll waited too little: {elapsed:?}"
    );
    assert!(
        elapsed <= NEVER_READY_DEADLINE + Duration::from_millis(1_200),
        "poll waited too long: {elapsed:?}"
    );
    assert_eq!(observation.state, AttachState::Disconnected);
    assert!(
        observation.message.contains("has not started yet"),
        "{}",
        observation.message
    );
    child.detach();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn startup_deadline_when_runner_never_becomes_ready() {
    let dir = TestDir::new();
    let bundle = dir.path().join("bundle");
    stage_bundle_with_parked_runner(&bundle);
    let root = bundle.join("data");

    let started = Instant::now();
    let result = launch(LaunchOptions {
        data_dir: Some(root.clone()),
        launcher_exe: Some(bundle.join("apollo.exe")),
        skip_webview2_check: true,
        startup_deadline: Some(NEVER_READY_DEADLINE),
    })
    .await
    .expect("launch completes with observation");
    let elapsed = started.elapsed();
    assert!(
        elapsed >= Duration::from_millis(600),
        "expected launch to wait out the startup poll, not return as fast as a stub exit ({elapsed:?})"
    );
    assert!(
        elapsed <= NEVER_READY_DEADLINE + Duration::from_secs(5),
        "launch should not stall far beyond the configured startup poll ({elapsed:?})"
    );

    assert_eq!(
        result.observation.state,
        AttachState::Disconnected,
        "msg={}",
        result.observation.message
    );
    assert_eq!(
        result.observation.code.as_deref(),
        Some("runner_start_failed")
    );
    assert!(
        result.observation.message.contains("has not started yet"),
        "deadline exhaustion must not be reported as fast child exit: {}",
        result.observation.message
    );
    let _ = result.detach_runner();
    let _ = shutdown_root(&root).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn startup_deadline_profile_locked_winner_attach_within_window() {
    let dir = TestDir::new();
    let bundle = dir.path().join("bundle");
    stage_portable_bundle(&bundle);
    let root = bundle.join("data");
    let _winner = OwnedServe::spawn(&root);

    let loser = launch(LaunchOptions {
        data_dir: None,
        launcher_exe: Some(bundle.join("apollo.exe")),
        skip_webview2_check: true,
        startup_deadline: Some(Duration::from_secs(15)),
    })
    .await
    .expect("competing launch");
    assert_eq!(loser.observation.state, AttachState::Attached);
    let _ = loser.detach_runner();
    shutdown_root(&root).await;
}
