//! Stop `already_terminal` details must match protocol-versioned run snapshots.

mod exec_support;

use apollo_core::execution::{execution_from_snapshot, AdapterKind};
use apollo_core::protocol::Version;
use apollo_core::wire::{RunState, Snapshot};
use exec_support::{receipt, Rig};

const CODEX: AdapterKind = AdapterKind::CliCodex;
const OPENAI: AdapterKind = AdapterKind::CloudOpenai;
use reqwest::Method;
use serde_json::Value;

const V10: Version = Version { major: 1, minor: 0 };
const V11: Version = Version { major: 1, minor: 1 };

fn error_code(body: &Value) -> &str {
    body["error"]["code"].as_str().unwrap_or("")
}

async fn stop_raw(rig: &Rig, v: Version, run: uuid::Uuid) -> (u16, Value) {
    rig.client
        .raw_at_version(Method::POST, &format!("/v1/runs/{run}/stop"), v, None, None)
        .await
        .expect("raw stop")
}

async fn show_raw(rig: &Rig, v: Version, run: uuid::Uuid) -> (u16, Value) {
    rig.client
        .raw_at_version(Method::GET, &format!("/v1/runs/{run}"), v, None, None)
        .await
        .expect("raw show")
}

#[tokio::test]
async fn stop_already_terminal_v10_projection_omits_execution() {
    let rig = Rig::start(&[CODEX]).await;
    rig.ready_cli("p1", CODEX).await;
    let snap = rig.run_to_terminal("stop.at.v10", "p1").await;
    assert_eq!(snap.state, RunState::Succeeded);
    let run_id = snap.run_id;

    let (show_status, show_body) = show_raw(&rig, V10, run_id).await;
    assert_eq!(show_status, 200);
    assert!(show_body["data"].get("execution").is_none());

    let (stop_status, stop_body) = stop_raw(&rig, V10, run_id).await;
    assert_eq!(stop_status, 409);
    assert_eq!(error_code(&stop_body), "already_terminal");
    let details = &stop_body["error"]["details"];
    assert!(details.get("execution").is_none());
    assert_eq!(details, &show_body["data"]);

    let (stop2_status, _) = stop_raw(&rig, V10, run_id).await;
    assert_eq!(stop2_status, 409);
    rig.shutdown().await;
}

#[tokio::test]
async fn stop_already_terminal_v11_null_execution_on_deterministic_run() {
    let rig = Rig::start(&[]).await;
    let adm = rig
        .submit("stop.at.v11.det", None)
        .await
        .expect("deterministic admit");
    let snap = rig.client.wait_for_run(adm.run_id).await.expect("terminal");
    let run_id = snap.run_id;

    let (_, show_body) = show_raw(&rig, V11, run_id).await;
    assert!(show_body["data"].get("execution").is_some());
    assert_eq!(show_body["data"]["execution"], Value::Null);

    let (stop_status, stop_body) = stop_raw(&rig, V11, run_id).await;
    assert_eq!(stop_status, 409);
    assert_eq!(error_code(&stop_body), "already_terminal");
    assert_eq!(&stop_body["error"]["details"], &show_body["data"]);

    let client_snap: Snapshot = serde_json::from_value(stop_body["error"]["details"].clone())
        .expect("details decode as snapshot wire");
    assert!(execution_from_snapshot(&client_snap).unwrap().is_none());
    rig.shutdown().await;
}

#[tokio::test]
async fn stop_already_terminal_v11_includes_execution_receipt() {
    let rig = Rig::start(&[OPENAI]).await;
    rig.ready_cloud("cloud", OPENAI, "conn-1").await;
    let snap = rig.run_to_terminal("stop.at.v11.exec", "cloud").await;
    assert_eq!(snap.state, RunState::Succeeded);
    let run_id = snap.run_id;
    let show_receipt = receipt(&snap).expect("selected run carries receipt");

    let (_, show_body) = show_raw(&rig, V11, run_id).await;
    let (stop_status, stop_body) = stop_raw(&rig, V11, run_id).await;
    assert_eq!(stop_status, 409);
    assert_eq!(&stop_body["error"]["details"], &show_body["data"]);
    assert_eq!(
        stop_body["error"]["details"]["execution"]["profile_id"],
        show_receipt.profile_id
    );
    rig.shutdown().await;
}
