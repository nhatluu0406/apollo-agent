//! R1.0p: default profile root resolves beside the running image, never cwd or `%LOCALAPPDATA%`.

use std::path::Path;

use apollo_client::profile;

#[test]
fn portable_data_root_is_sibling_data() {
    let dir = Path::new(r"C:\Apollo\apollo-v1.0.0");
    assert_eq!(profile::portable_data_root(dir), dir.join("data"));
}

#[test]
fn default_root_is_beside_canonical_test_image() {
    let image = profile::canonical_image_path(&std::env::current_exe().unwrap()).unwrap();
    let root = profile::default_data_root().unwrap();
    assert_eq!(root, image.parent().unwrap().join("data"));
    assert!(root.is_absolute());
}

#[test]
fn default_root_ignores_cwd_and_localappdata() {
    let tmp = tempfile::tempdir().unwrap();
    let before = profile::default_data_root().unwrap();
    let previous = std::env::current_dir().unwrap();
    std::env::set_current_dir(tmp.path()).unwrap();
    let after = profile::default_data_root();
    std::env::set_current_dir(previous).unwrap();
    assert_eq!(after.unwrap(), before);
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        assert!(!before.starts_with(local));
    }
    assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
}

#[test]
fn relative_explicit_root_is_invalid_request() {
    let err = profile::resolve_data_root(Some(Path::new("relative-data"))).unwrap_err();
    assert_eq!(err.code(), "invalid_request");
}

#[test]
fn explicit_root_is_returned_unchanged() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("explicit-data");
    assert_eq!(profile::resolve_data_root(Some(&root)).unwrap(), root);
    assert!(!root.exists(), "resolution must not create the root");
}

#[test]
fn explicit_root_under_file_fails_without_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let blocker = tmp.path().join("not-a-dir");
    std::fs::write(&blocker, b"x").unwrap();
    for root in [blocker.clone(), blocker.join("data")] {
        let err = profile::resolve_data_root(Some(&root)).unwrap_err();
        assert_eq!(err.code(), "profile_acl_unsafe");
    }
    assert_eq!(std::fs::read(&blocker).unwrap(), b"x");
    assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 1);
}
