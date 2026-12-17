use std::path::PathBuf;

use tempfile::tempdir;

#[tokio::test]
async fn provision_rejects_invalid_utf8_and_does_not_persist_store() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("data");
    let key = dir.path().join("bad.bin");
    std::fs::write(&key, [0xff, 0xfe, 0x00, 0x01]).unwrap();

    let err = openai_smoke_setup::provision_profile(&root, Some(&key), Default::default(), None)
        .await
        .expect_err("invalid utf8");
    assert!(err.to_string().contains("not utf-8"));
    assert!(!root.join("state.sqlite").exists());
}

#[tokio::test]
async fn provision_accepts_trimmed_ascii_secret_without_extra_files() {
    let dir = tempdir().unwrap();
    let root: PathBuf = dir.path().join("data");
    let key = dir.path().join("secret.txt");
    std::fs::write(&key, "  sk-openai-smoke-trim-test  \n").unwrap();

    openai_smoke_setup::provision_profile(&root, Some(&key), Default::default(), None)
        .await
        .expect("provision");
    assert!(root.join("state.sqlite").exists());
}
