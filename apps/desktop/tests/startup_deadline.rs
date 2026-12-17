#![cfg(windows)]

//! Startup deadline regression — runner never publishes discovery within the window.

mod common;

use std::path::Path;
use std::time::Instant;

use apollo_desktop::{launch, AttachState, LaunchOptions};
use common::{copy_file, shutdown_root, stage_portable_bundle, OwnedServe};
use tempfile::TempDir;

fn stage_bundle_with_ping_runner(bundle_dir: &Path) {
    stage_portable_bundle(bundle_dir);
    let ping = Path::new(r"C:\Windows\System32\ping.exe");
    assert!(ping.is_file(), "ping.exe required for stub runner");
    copy_file(ping, &bundle_dir.join("apollo.exe"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn startup_deadline_when_runner_never_becomes_ready() {
    unsafe {
        std::env::set_var("APOLLO_DESKTOP_STARTUP_DEADLINE_MS", "800");
    }
    let dir = TempDir::new().unwrap();
    let bundle = dir.path().join("bundle");
    stage_bundle_with_ping_runner(&bundle);
    let root = bundle.join("data");

    let started = Instant::now();
    let result = launch(LaunchOptions {
        data_dir: Some(root.clone()),
        launcher_exe: Some(bundle.join("apollo-desktop.exe")),
        skip_webview2_check: true,
    })
    .await
    .expect("launch completes with observation");
    assert!(
        started.elapsed() >= std::time::Duration::from_millis(600),
        "expected startup poll to consume most of the deadline, got {:?}",
        started.elapsed()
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
    let _ = result.detach_runner();
    unsafe {
        std::env::remove_var("APOLLO_DESKTOP_STARTUP_DEADLINE_MS");
    }
    let _ = shutdown_root(&root).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn startup_deadline_profile_locked_winner_attach_within_window() {
    unsafe {
        std::env::set_var("APOLLO_DESKTOP_STARTUP_DEADLINE_MS", "15000");
    }
    let dir = TempDir::new().unwrap();
    let bundle = dir.path().join("bundle");
    stage_portable_bundle(&bundle);
    let root = bundle.join("data");
    let _winner = OwnedServe::spawn(&root);

    let loser = launch(LaunchOptions {
        data_dir: None,
        launcher_exe: Some(bundle.join("apollo-desktop.exe")),
        skip_webview2_check: true,
    })
    .await
    .expect("competing launch");
    assert_eq!(loser.observation.state, AttachState::Attached);
    let _ = loser.detach_runner();
    unsafe {
        std::env::remove_var("APOLLO_DESKTOP_STARTUP_DEADLINE_MS");
    }
    shutdown_root(&root).await;
}
