#![cfg(windows)]

//! Portable path resolution from an external cwd with spaces and Vietnamese characters.

mod common;

use std::fs;
use std::time::Duration;

use apollo_client::connect::ApiClient;
use apollo_desktop::{launch, AttachState, BundlePaths, LaunchOptions};
use common::{
    shutdown_root, stage_portable_bundle, vietnamese_bundle_parent, wait_for_discovery, TestDir,
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn portable_sibling_data_from_external_cwd_vietnamese() {
    let dir = TestDir::new();
    let bundle = vietnamese_bundle_parent(&dir);
    stage_portable_bundle(&bundle);
    let desktop = bundle.join("apollo-desktop.exe");

    let external_cwd = dir.path().join("other cwd with spaces");
    fs::create_dir_all(&external_cwd).unwrap();

    // Prove resolution ignores cwd: change process cwd, resolve from the launcher image.
    let previous = std::env::current_dir().unwrap();
    std::env::set_current_dir(&external_cwd).unwrap();
    let paths = BundlePaths::resolve_from_exe(&desktop).expect("resolve bundle");
    // `data` may be a short 8.3 path while the launcher returns the final long path.
    assert!(
        paths.default_data_root.ends_with("data")
            && paths
                .default_data_root
                .parent()
                .is_some_and(|p| p.ends_with("apollo-v1.0.0")),
        "unexpected default root {}",
        paths.default_data_root.display()
    );
    assert!(
        paths.bundle_dir.ends_with("apollo-v1.0.0"),
        "bundle dir {}",
        paths.bundle_dir.display()
    );

    let result = launch(LaunchOptions {
        data_dir: None,
        launcher_exe: Some(desktop),
        skip_webview2_check: false,
        startup_deadline: None,
    })
    .await
    .expect("launch");
    std::env::set_current_dir(&previous).unwrap();

    assert_eq!(result.observation.state, AttachState::Attached);
    assert_eq!(result.profile_root, paths.default_data_root);
    let data = result.profile_root.clone();
    wait_for_discovery(&data, Duration::from_secs(10));
    let client = ApiClient::connect(&data)
        .await
        .expect("attach after launch");
    let status = client.status().await.expect("status");
    assert_eq!(status.data.state, apollo_core::wire::ServiceState::Ready);

    let _ = result.detach_runner();
    shutdown_root(&data).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn explicit_data_dir_absolute_vietnamese() {
    let dir = TestDir::new();
    let bundle = dir.path().join("bundle");
    stage_portable_bundle(&bundle);
    let root_parent = dir.path().join("Dữ liệu thử nghiệm");
    fs::create_dir_all(&root_parent).unwrap();
    let root = root_parent.join("data");

    let result = launch(LaunchOptions {
        data_dir: Some(root.clone()),
        launcher_exe: Some(bundle.join("apollo-desktop.exe")),
        skip_webview2_check: false,
        startup_deadline: None,
    })
    .await
    .expect("launch with --data-dir");

    assert_eq!(result.observation.state, AttachState::Attached);
    assert_eq!(result.profile_root, root);
    wait_for_discovery(&root, Duration::from_secs(5));
    let _ = result.detach_runner();
    shutdown_root(&root).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn relative_data_dir_is_invalid_request() {
    let dir = TestDir::new();
    let bundle = dir.path().join("bundle");
    stage_portable_bundle(&bundle);

    let err = match launch(LaunchOptions {
        data_dir: Some(std::path::PathBuf::from("relative-data")),
        launcher_exe: Some(bundle.join("apollo-desktop.exe")),
        skip_webview2_check: true,
        startup_deadline: None,
    })
    .await
    {
        Err(err) => err,
        Ok(_) => panic!("relative data-dir should fail"),
    };
    assert_eq!(err.code(), "invalid_request");
}
