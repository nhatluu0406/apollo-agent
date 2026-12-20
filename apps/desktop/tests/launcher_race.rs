#![cfg(windows)]

//! V10 launcher portion — competing starts attach the loser to the winner (no desktop.lock).

mod common;

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use apollo_client::connect::ApiClient;
use apollo_desktop::{launch, AttachState, LaunchOptions};
use common::{apollo_exe, shutdown_root, stage_portable_bundle, wait_for_discovery, TestDir};
use uuid::Uuid;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn v10_competing_launchers_one_runner_loser_attaches() {
    let dir = TestDir::new();
    let bundle = dir.path().join("bundle");
    stage_portable_bundle(&bundle);
    let root = bundle.join("data");
    let desktop_image = bundle.join("apollo-desktop.exe");

    let opts_a = LaunchOptions {
        data_dir: None,
        launcher_exe: Some(desktop_image.clone()),
        skip_webview2_check: false,
        startup_deadline: None,
    };
    let opts_b = LaunchOptions {
        data_dir: None,
        launcher_exe: Some(desktop_image),
        skip_webview2_check: false,
        startup_deadline: None,
    };

    let (a, b) = tokio::join!(launch(opts_a), launch(opts_b));
    let a = a.expect("launcher A");
    let b = b.expect("launcher B");
    assert_eq!(
        a.observation.state,
        AttachState::Attached,
        "A: {}",
        a.observation.message
    );
    assert_eq!(
        b.observation.state,
        AttachState::Attached,
        "B: {}",
        b.observation.message
    );

    let id_a = a.observation.generation.as_ref().unwrap().instance_id;
    let id_b = b.observation.generation.as_ref().unwrap().instance_id;
    assert_eq!(id_a, id_b, "both launchers must attach to the same runner");

    wait_for_discovery(&root, Duration::from_secs(5));
    let disc = apollo_client::profile::read_discovery(&root).expect("discovery");
    assert_eq!(disc.instance_id, id_a);

    let client = ApiClient::connect(&root).await.expect("status connect");
    let status = client.status().await.expect("status");
    assert_eq!(status.data.instance_id, id_a);

    let _ = a.detach_runner();
    let _ = b.detach_runner();

    // A third spawn of apollo serve should hit profile_locked.
    let mut conflict = Command::new(apollo_exe())
        .args(["serve", "--data-dir"])
        .arg(&root)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("conflict serve");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = conflict.try_wait().unwrap() {
            assert_eq!(status.code(), Some(3));
            break;
        }
        assert!(Instant::now() < deadline, "conflict serve did not exit");
        std::thread::sleep(Duration::from_millis(50));
    }

    let _ = Uuid::nil();
    shutdown_root(&root).await;
}
