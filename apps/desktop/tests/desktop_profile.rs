#![cfg(windows)]

//! Validation of `desktop.lock` and `webview/` without opening a window.

mod common;

use std::fs;
use std::path::Path;
use std::process::Command;

use apollo_desktop::DesktopProfile;
use common::{prepare_profile_root, TestDir};

fn refusal(root: &Path) -> String {
    match DesktopProfile::acquire(root) {
        Ok(_) => panic!("{} must be refused", root.display()),
        Err(err) => err.code().to_string(),
    }
}

fn junction(link: &Path, target: &Path) {
    let made = Command::new("cmd")
        .args(["/d", "/c", "mklink", "/J"])
        .args([link, target])
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
}

#[test]
fn missing_root_is_not_created() {
    let dir = TestDir::new();
    let root = dir.path().join("data");
    assert_eq!(refusal(&root), "profile_path_missing");
    assert!(!root.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_holder_pins_the_validated_folder() {
    let (_dir, root) = prepare_profile_root("data").await;
    let held = DesktopProfile::acquire(&root).unwrap();
    assert!(held.user_data_folder().ends_with(r"data\webview"));
    assert_eq!(refusal(&root), "desktop_already_open");

    // WebView2 opens the folder by path, so neither it nor the root may be swapped meanwhile.
    assert!(fs::rename(root.join("webview"), root.join("moved")).is_err());
    assert!(fs::rename(&root, root.with_extension("moved")).is_err());
    fs::create_dir(root.join("webview").join("EBWebView")).unwrap();

    drop(held);
    DesktopProfile::acquire(&root).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn redirected_or_unsafe_entries_are_refused() {
    let (dir, root) = prepare_profile_root("data").await;
    let outside = dir.path().join("outside");
    fs::create_dir(&outside).unwrap();
    let webview = root.join("webview");

    junction(&webview, &outside);
    assert_eq!(refusal(&root), "profile_path_reparse_point");
    fs::remove_dir(&webview).unwrap();

    fs::write(&webview, b"file").unwrap();
    assert_eq!(refusal(&root), "profile_acl_unsafe");
    fs::remove_file(&webview).unwrap();

    drop(DesktopProfile::acquire(&root).unwrap());
    let browser_data = webview.join("EBWebView");
    junction(&browser_data, &outside);
    assert_eq!(refusal(&root), "profile_path_reparse_point");
    fs::remove_dir(&browser_data).unwrap();

    for entry in ["webview", "desktop.lock"] {
        let target = root.join(entry);
        let change = |args: [&str; 2]| {
            let done = Command::new("icacls").arg(&target).args(args).output();
            assert!(done.unwrap().status.success());
        };
        change(["/grant", "*S-1-1-0:(R)"]);
        assert_eq!(refusal(&root), "profile_acl_unsafe", "{entry}");
        change(["/remove:g", "*S-1-1-0"]);
    }
    DesktopProfile::acquire(&root).unwrap();
    assert!(fs::read_dir(&outside).unwrap().next().is_none());
}
