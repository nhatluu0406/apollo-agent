#![cfg(windows)]

use std::time::Duration;

use apollo_service::bootstrap::start_service;
use tempfile::tempdir;
use tokio::process::Command;

#[tokio::test]
async fn status_cli_round_trip() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("cli-profile");
    std::fs::create_dir_all(&root).unwrap();
    let service = start_service(&root).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let apollo = env!("CARGO_BIN_EXE_apollo");
    let out = Command::new(apollo)
        .args(["status", "--data-dir"])
        .arg(&root)
        .output()
        .await
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "exit={:?} stderr={stderr} stdout={stdout}",
        out.status.code()
    );
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["data"]["profile_id"], service.profile_id.to_string());
    service.shutdown().await.unwrap();
}

#[tokio::test]
async fn status_cli_from_other_working_directory() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("cwd-profile");
    std::fs::create_dir_all(&root).unwrap();
    let service = start_service(&root).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let apollo = env!("CARGO_BIN_EXE_apollo");
    let out = Command::new(apollo)
        .current_dir(std::env::temp_dir())
        .args(["status", "--data-dir"])
        .arg(root.canonicalize().unwrap())
        .output()
        .await
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "exit={:?} stderr={stderr} stdout={stdout}",
        out.status.code()
    );
    service.shutdown().await.unwrap();
}
