#![cfg(windows)]

//! V4 through `launch()` — compatible attach and typed incompatible results without respawn.

mod common;
mod mock_status;

use std::sync::atomic::Ordering;
use std::time::Duration;

use apollo_desktop::attach::try_attach;
use apollo_desktop::{launch, AttachState, LaunchOptions};
use common::{
    profile_id_from_root, shutdown_root, shutdown_service, stage_portable_bundle,
    write_protected_discovery,
};
use mock_status::{MockStatusKind, MockTlsStatus};
use tempfile::TempDir;

fn launch_opts(bundle: &std::path::Path) -> LaunchOptions {
    LaunchOptions {
        data_dir: None,
        launcher_exe: Some(bundle.join("apollo-desktop.exe")),
        skip_webview2_check: false,
    }
}

async fn seed_mock_profile(bundle: &std::path::Path, kind: MockStatusKind) -> MockTlsStatus {
    let root = bundle.join("data");
    let service = apollo_service::bootstrap::start_service(&root)
        .await
        .expect("seed profile layout");
    shutdown_service(service).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let profile_id = profile_id_from_root(&root);
    let mock = MockTlsStatus::start(profile_id, kind).await;
    write_protected_discovery(&root, &mock.discovery(profile_id));
    let disc = apollo_client::profile::read_discovery(&root).expect("discovery");
    assert_eq!(disc.port, mock.port, "discovery must aim at mock");
    let obs = try_attach(&root).await;
    assert_eq!(
        obs.state,
        AttachState::Incompatible,
        "code={:?} msg={}",
        obs.code,
        obs.message
    );
    mock
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn v4_launch_compatible_real_runner() {
    let dir = TempDir::new().unwrap();
    let bundle = dir.path().join("bundle");
    stage_portable_bundle(&bundle);
    let root = bundle.join("data");

    let result = launch(launch_opts(&bundle)).await.expect("launch");
    assert_eq!(result.observation.state, AttachState::Attached);
    assert!(result.observation.generation.is_some());
    assert!(result.runner.is_some() || result.runner_owned_by_desktop);
    let _ = result.detach_runner();
    shutdown_root(&root).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn v4_launch_major_incompatible_no_respawn() {
    let dir = TempDir::new().unwrap();
    let bundle = dir.path().join("bundle");
    stage_portable_bundle(&bundle);
    let mock = seed_mock_profile(&bundle, MockStatusKind::MajorIncompatible).await;

    let result = launch(launch_opts(&bundle)).await.expect("launch");
    assert_eq!(result.observation.state, AttachState::Incompatible);
    assert_eq!(
        result.observation.code.as_deref(),
        Some("protocol_major_incompatible")
    );
    assert!(result.runner.is_none());
    assert!(!result.runner_owned_by_desktop);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(mock.post_hits.load(Ordering::SeqCst), 0);
    mock.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn v4_launch_minor_disjoint_no_respawn() {
    let dir = TempDir::new().unwrap();
    let bundle = dir.path().join("bundle");
    stage_portable_bundle(&bundle);
    let mock = seed_mock_profile(&bundle, MockStatusKind::MinorDisjoint).await;

    let result = launch(launch_opts(&bundle)).await.expect("launch");
    assert_eq!(result.observation.state, AttachState::Incompatible);
    assert_eq!(
        result.observation.code.as_deref(),
        Some("protocol_minor_unsupported")
    );
    assert!(result.runner.is_none());
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(mock.post_hits.load(Ordering::SeqCst), 0);
    mock.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn v4_launch_newer_schema_no_respawn() {
    let dir = TempDir::new().unwrap();
    let bundle = dir.path().join("bundle");
    stage_portable_bundle(&bundle);
    let mock = seed_mock_profile(&bundle, MockStatusKind::SchemaNewer).await;

    let result = launch(launch_opts(&bundle)).await.expect("launch");
    assert_eq!(result.observation.state, AttachState::Incompatible);
    assert_eq!(
        result.observation.code.as_deref(),
        Some("schema_version_unsupported")
    );
    assert!(result.runner.is_none());
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(mock.post_hits.load(Ordering::SeqCst), 0);
    mock.shutdown().await;
}
