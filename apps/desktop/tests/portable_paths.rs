#![cfg(windows)]

//! Portable path resolution from an external cwd with spaces and Vietnamese characters.

mod common;

use std::fs;
use std::time::Duration;

use apollo_client::connect::ApiClient;
use apollo_desktop::{launch, AttachState, BundlePaths, LaunchOptions};
use common::{
    prepare_profile, profile_id_from_root, shutdown_root, stage_portable_bundle,
    vietnamese_bundle_parent, wait_for_discovery, TestDir,
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn portable_sibling_data_from_external_cwd_vietnamese() {
    let dir = TestDir::new();
    let bundle = vietnamese_bundle_parent(&dir);
    stage_portable_bundle(&bundle);
    let desktop = bundle.join("apollo.exe");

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
    assert_eq!(
        paths.default_data_root,
        apollo_client::profile::portable_data_root(&paths.bundle_dir)
    );

    // Raw runner CLI without --data-dir, invoked through PATH from another cwd, sees the same profile.
    let mut search = vec![bundle.clone()];
    search.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let out = std::process::Command::new("apollo-runner")
        .arg("status")
        .current_dir(&external_cwd)
        .env("PATH", std::env::join_paths(search).unwrap())
        .output()
        .expect("runner status via PATH");
    assert!(
        out.status.success(),
        "runner status stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let cli: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        cli["data"]["profile_id"],
        status.data.profile_id.to_string()
    );
    assert_eq!(fs::read_dir(&external_cwd).unwrap().count(), 0);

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
        launcher_exe: Some(bundle.join("apollo.exe")),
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

/// R1.0n replacement: sibling `data/` created under the legacy layout is preserved when only
/// `apollo.exe` and `apollo-runner.exe` are present; `apollo-desktop.exe` does not return.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn portable_binary_replacement_preserves_sibling_profile() {
    let dir = TestDir::new();
    let bundle = dir.path().join("apollo-v1.0.0");
    fs::create_dir_all(&bundle).unwrap();
    let data = apollo_client::profile::portable_data_root(&bundle);
    prepare_profile(&data).await;
    let profile_id = profile_id_from_root(&data);

    stage_portable_bundle(&bundle);
    assert!(
        !bundle.join("apollo-desktop.exe").exists(),
        "retired desktop filename must not appear in the portable bundle"
    );

    let result = launch(LaunchOptions {
        data_dir: None,
        launcher_exe: Some(bundle.join("apollo.exe")),
        skip_webview2_check: false,
        startup_deadline: None,
    })
    .await
    .expect("launch after binary replacement");
    assert_eq!(result.observation.state, AttachState::Attached);
    assert_eq!(profile_id_from_root(&result.profile_root), profile_id);
    wait_for_discovery(&result.profile_root, Duration::from_secs(10));
    let client = ApiClient::connect(&result.profile_root)
        .await
        .expect("attach after replacement");
    let status = client.status().await.expect("status");
    assert_eq!(status.data.profile_id, profile_id);

    let profile_root = result.profile_root.clone();
    let _ = result.detach_runner();
    shutdown_root(&profile_root).await;
}

/// Desktop `apollo.exe` has no runner commands, so a runner invocation aimed at it fails at once.
#[test]
fn desktop_refuses_serve_without_window_or_profile_writes() {
    let dir = TestDir::new();
    let bundle = dir.path().join("bundle");
    stage_portable_bundle(&bundle);
    let root = dir.path().join("Dữ liệu thử nghiệm").join("data");

    let started = std::time::Instant::now();
    let mut child = std::process::Command::new(bundle.join("apollo.exe"))
        .arg("--data-dir")
        .arg(&root)
        .arg("serve")
        .current_dir(dir.path())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn apollo.exe");
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if started.elapsed() > Duration::from_secs(10) {
            let _ = child.kill();
            panic!("apollo.exe serve did not exit");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let output = child.wait_with_output().unwrap();

    assert_eq!(status.code(), Some(2), "clap usage failure");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("'serve'"),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stdout.is_empty(), "no window or launch record");
    assert!(!root.exists() && !root.parent().unwrap().exists());
    let mut entries: Vec<_> = fs::read_dir(&bundle)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    entries.sort();
    assert_eq!(entries, ["apollo-runner.exe", "apollo.exe"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn relative_data_dir_is_invalid_request() {
    let dir = TestDir::new();
    let bundle = dir.path().join("bundle");
    stage_portable_bundle(&bundle);

    let err = match launch(LaunchOptions {
        data_dir: Some(std::path::PathBuf::from("relative-data")),
        launcher_exe: Some(bundle.join("apollo.exe")),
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
