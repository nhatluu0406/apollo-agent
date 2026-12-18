#![cfg(windows)]

//! Desktop attach JSONL from a profile path that itself carries the canary.

mod common;

use std::time::{Duration, Instant};

use apollo_service::bootstrap::start_service;
use common::shutdown_service;

const CANARY: &str = "sk-synthetic-canary-token";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn desktop_attach_omits_profile_path_canary() {
    let dir = common::TestDir::new();
    let root = dir.path().join(format!("profile-{CANARY}"));
    let service = start_service(&root).await.expect("runner");
    let logs = root.join("logs");
    let started = Instant::now();
    while !logs.is_dir() {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "runner did not create logs while live"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    shutdown_service(service).await;
    assert!(logs.is_dir(), "logs disappeared after runner exit");
    let profile = apollo_desktop::DesktopProfile::acquire(&root).expect("acquire");
    profile.emit_diag_attach(7);
    std::thread::sleep(Duration::from_millis(500));
    drop(profile);
    let log = logs.join("desktop.0.jsonl");
    let body = std::fs::read_to_string(&log).expect("desktop jsonl");
    assert!(body.contains("\"ev\":\"attach\""), "{body}");
    assert!(body.contains("\"attach_gen\":7"), "{body}");
    assert!(!body.contains(CANARY), "{body}");
    assert!(!body.contains(&root.display().to_string()), "{body}");
}
