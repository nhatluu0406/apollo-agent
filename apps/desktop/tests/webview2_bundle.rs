#![cfg(windows)]

//! WebView2 probe uses bundle-local loader only (external cwd cannot satisfy L2).

mod common;

use apollo_desktop::{launch, LaunchOptions};
use common::{find_webview2_loader, shutdown_root, stage_portable_bundle};
use std::fs;
use tempfile::TempDir;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn webview2_ignores_cwd_loader_uses_bundle_only() {
    let _ = find_webview2_loader().expect("host WebView2Loader for fixture");
    let dir = TempDir::new().unwrap();
    let bundle = dir.path().join("bundle");
    stage_portable_bundle(&bundle);
    let root = bundle.join("data");
    let cwd = dir.path().join("external-cwd");
    fs::create_dir_all(&cwd).unwrap();

    // Cwd contains only a decoy loader (invalid export). Production must not load it.
    fs::write(cwd.join("WebView2Loader.dll"), b"not-a-dll").unwrap();
    assert!(bundle.join("WebView2Loader.dll").is_file());

    let prev_cwd = std::env::current_dir().expect("cwd");
    std::env::set_current_dir(&cwd).expect("set external cwd");
    let result = launch(LaunchOptions {
        data_dir: None,
        launcher_exe: Some(bundle.join("apollo-desktop.exe")),
        skip_webview2_check: false,
    })
    .await
    .expect("launch from external cwd");
    std::env::set_current_dir(prev_cwd).expect("restore cwd");
    let view = result.detach_runner();
    assert_eq!(view.state, "attached");

    shutdown_root(&root).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn webview2_missing_when_bundle_loader_absent_even_if_cwd_has_one() {
    let real_loader = find_webview2_loader().expect("host WebView2Loader for fixture");
    let dir = TempDir::new().unwrap();
    let bundle = dir.path().join("bundle");
    stage_portable_bundle(&bundle);
    let _ = fs::remove_file(bundle.join("WebView2Loader.dll"));
    let cwd = dir.path().join("trap-cwd");
    fs::create_dir_all(&cwd).unwrap();
    common::copy_file(&real_loader, &cwd.join("WebView2Loader.dll"));

    let err = match launch(LaunchOptions {
        data_dir: Some(bundle.join("data")),
        launcher_exe: Some(bundle.join("apollo-desktop.exe")),
        skip_webview2_check: false,
    })
    .await
    {
        Err(err) => err,
        Ok(_) => panic!("must fail L2 without bundle loader"),
    };
    assert_eq!(err.code(), "webview2_missing");
}
