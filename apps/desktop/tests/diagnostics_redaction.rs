#![cfg(windows)]

//! Desktop attach JSONL from a profile path that itself carries the canary.

mod common;

use common::prepare_profile;

const CANARY: &str = "sk-synthetic-canary-token";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn desktop_attach_omits_profile_path_canary() {
    let dir = common::TestDir::new();
    let root = dir.path().join(format!("profile-{CANARY}"));
    prepare_profile(&root).await;
    let profile = apollo_desktop::DesktopProfile::acquire(&root).expect("acquire");
    profile.emit_diag_attach(7);
    std::thread::sleep(std::time::Duration::from_millis(500));
    drop(profile);
    let log = root.join("logs").join("desktop.0.jsonl");
    let body = std::fs::read_to_string(&log).expect("desktop jsonl");
    assert!(body.contains("\"ev\":\"attach\""), "{body}");
    assert!(body.contains("\"attach_gen\":7"), "{body}");
    assert!(!body.contains(CANARY), "{body}");
    assert!(!body.contains(&root.display().to_string()), "{body}");
}
