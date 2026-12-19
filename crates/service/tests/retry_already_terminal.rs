//! Retry `already_terminal` details must match protocol-versioned run snapshots.

mod exec_support;

use apollo_core::execution::AdapterKind;
use apollo_core::protocol::Version;
use apollo_core::wire::{RunState, Snapshot};
use apollo_service::execution::FakeOutput;
use exec_support::{Rig, OLD, PROJECT};
use reqwest::Method;
use serde_json::Value;
use uuid::Uuid;

const OPENAI: AdapterKind = AdapterKind::CloudOpenai;
const V10: Version = Version { major: 1, minor: 0 };
const V11: Version = Version { major: 1, minor: 1 };

async fn retry_raw(rig: &Rig, v: Version, run: Uuid, key: &str) -> (u16, Value) {
    rig.client
        .raw_at_version(
            Method::POST,
            &format!("/v1/runs/{run}/retry"),
            v,
            Some(key),
            None,
        )
        .await
        .expect("raw retry")
}

async fn show_data(rig: &Rig, v: Version, run: Uuid) -> Value {
    let (status, body) = rig
        .client
        .raw_at_version(Method::GET, &format!("/v1/runs/{run}"), v, None, None)
        .await
        .expect("raw show");
    assert_eq!(status, 200);
    body["data"].clone()
}

/// Every row a new attempt would add or move.
fn admission_rows(rig: &Rig) -> [i64; 6] {
    rig.store()
        .with_connection(|c| {
            let count = |sql: &str| -> rusqlite::Result<i64> { c.query_row(sql, [], |r| r.get(0)) };
            Ok([
                count("SELECT COUNT(*) FROM runs")?,
                count("SELECT COUNT(*) FROM run_events")?,
                count("SELECT SUM(cursor_seq) FROM runs")?,
                count("SELECT COUNT(*) FROM idempotency_receipts")?,
                count("SELECT COUNT(*) FROM run_executions")?,
                count("SELECT COUNT(*) FROM exec_usage_reservations")?,
            ])
        })
        .unwrap()
}

/// Retries a succeeded run and asserts the error carries exactly what `GET` returns at the same
/// version, with no new work. Returns the details.
async fn assert_terminal_retry(rig: &Rig, v: Version, run: Uuid, key: &str) -> Value {
    let shown = show_data(rig, v, run).await;
    let before = admission_rows(rig);
    let (status, body) = retry_raw(rig, v, run, key).await;
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["error"]["code"], "already_terminal");
    let details = body["error"]["details"].clone();
    assert_eq!(details, shown);
    assert_eq!(admission_rows(rig), before, "terminal retry created work");
    details
}

#[tokio::test]
async fn retry_already_terminal_null_execution_on_deterministic_run() {
    let rig = Rig::start(&[]).await;
    let adm = rig.submit("retry.at.det", None).await.expect("admit");
    let snap = rig.client.wait_for_run(adm.run_id).await.expect("terminal");
    assert_eq!(snap.state, RunState::Succeeded);

    let v10 = assert_terminal_retry(&rig, V10, snap.run_id, "retry.at.det.v10").await;
    assert!(v10.get("execution").is_none());

    let v11 = assert_terminal_retry(&rig, V11, snap.run_id, "retry.at.det.v11").await;
    assert_eq!(v11.get("execution"), Some(&Value::Null));
    rig.shutdown().await;
}

#[tokio::test]
async fn retry_already_terminal_receipt_follows_the_attempt_and_replay_stands() {
    let rig = Rig::start(&[OPENAI]).await;
    rig.ready_cloud("cloud", OPENAI, "conn-1").await;

    rig.adapter(OPENAI)
        .configure(|b| b.output = FakeOutput::Malformed);
    let first = rig.run_to_terminal("retry.at.submit", "cloud").await;
    assert_eq!(first.state, RunState::Failed);
    rig.adapter(OPENAI)
        .configure(|b| b.output = FakeOutput::Valid);

    let (status, admitted) = retry_raw(&rig, V11, first.run_id, "retry.at.key").await;
    assert_eq!(status, 200, "{admitted}");
    assert_eq!(admitted["data"]["replayed"], false);
    let second: Uuid = serde_json::from_value(admitted["data"]["run_id"].clone()).unwrap();
    let snap: Snapshot = rig.client.wait_for_run(second).await.expect("terminal");
    assert_eq!(snap.state, RunState::Succeeded);

    let v10 = assert_terminal_retry(&rig, V10, second, "retry.at.fresh.v10").await;
    assert!(v10.get("execution").is_none());
    let v11 = assert_terminal_retry(&rig, V11, second, "retry.at.fresh.v11").await;
    assert_eq!(v11["run_id"], second.to_string());
    assert_eq!(v11["execution"]["profile_id"], "cloud");

    // The original key still replays its receipt although its attempt has since succeeded.
    let before = admission_rows(&rig);
    for version in [V10, V11] {
        let (status, body) = retry_raw(&rig, version, first.run_id, "retry.at.key").await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["data"]["replayed"], true);
        assert_eq!(body["data"]["run_id"], second.to_string());
    }
    assert_eq!(admission_rows(&rig), before);

    // Eligibility order is unchanged: an earlier attempt is stale, not terminal.
    let (status, body) = retry_raw(&rig, V11, first.run_id, "retry.at.stale").await;
    assert_eq!(status, 409);
    assert_eq!(body["error"]["code"], "stale_attempt");
    assert_eq!(body["error"]["details"], serde_json::json!({}));

    // Revocation changes the projection of the error exactly as it changes `GET`.
    rig.store().revoke_fixture_source(PROJECT, OLD).unwrap();
    assert_terminal_retry(&rig, V10, second, "retry.at.revoked.v10").await;
    assert_terminal_retry(&rig, V11, second, "retry.at.revoked.v11").await;
    rig.shutdown().await;
}
