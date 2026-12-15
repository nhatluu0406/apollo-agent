use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use apollo_client::profile;
use apollo_client::ApiClient;
use apollo_core::wire::{AdmissionEnvelope, Discovery, ErrorEnvelopeOuter, Submit};
use apollo_service::api::{FixtureHooks, MutationFaultControl, MutationFaultKind};
use apollo_service::bootstrap::{
    start_service, start_service_with_metrics, ListenerMetrics, RunningService,
};
use apollo_service::profile::ProfileDocument;
use rusqlite::Connection;
use tempfile::tempdir;
use tokio::task::JoinSet;
use uuid::Uuid;

async fn shutdown_with_deadline(service: RunningService) {
    tokio::time::timeout(Duration::from_secs(10), service.shutdown())
        .await
        .expect("service shutdown timed out")
        .expect("service shutdown failed");
}

fn db_counts(root: &Path) -> (i64, i64, i64, i64) {
    let conn = Connection::open(root.join("state.sqlite")).expect("open sqlite");
    let tasks: i64 = conn
        .query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))
        .unwrap();
    let runs: i64 = conn
        .query_row("SELECT COUNT(*) FROM runs", [], |r| r.get(0))
        .unwrap();
    let events: i64 = conn
        .query_row("SELECT COUNT(*) FROM run_events", [], |r| r.get(0))
        .unwrap();
    let receipts: i64 = conn
        .query_row("SELECT COUNT(*) FROM idempotency_receipts", [], |r| {
            r.get(0)
        })
        .unwrap();
    (tasks, runs, events, receipts)
}

fn raw_https_client(discovery: &Discovery) -> reqwest::Client {
    apollo_client::crypto::ensure_rustls_provider();
    let mut roots = rustls::RootCertStore::empty();
    let mut reader = std::io::Cursor::new(discovery.tls_ca_cert_pem.as_bytes());
    for cert in rustls_pemfile::certs(&mut reader) {
        roots.add(cert.unwrap()).unwrap();
    }
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let mut tls = rustls::ClientConfig::builder_with_provider(provider.into())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    tls.enable_early_data = false;
    tls.resumption = rustls::client::Resumption::disabled();

    reqwest::Client::builder()
        .use_preconfigured_tls(tls)
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap()
}

async fn post_raw_tasks(
    client: &reqwest::Client,
    disc: &Discovery,
    bearer: Option<&str>,
    host_override: Option<&str>,
    origin: Option<&str>,
    idempotency_key: Option<&str>,
    body: Vec<u8>,
) -> (reqwest::StatusCode, String) {
    let url = format!("https://{}:{}/v1/tasks", disc.host, disc.port);
    let host = host_override
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("{}:{}", disc.host, disc.port));
    let mut req = client
        .post(url)
        .header(reqwest::header::HOST, host)
        .header("X-Apollo-Instance-Id", disc.instance_id.to_string())
        .header("X-Apollo-Protocol-Version", "1.0")
        .header(reqwest::header::CONTENT_TYPE, "application/json");
    if let Some(token) = bearer {
        req = req.header(reqwest::header::AUTHORIZATION, format!("Bearer {token}"));
    }
    if let Some(orig) = origin {
        req = req.header("Origin", orig);
    }
    if let Some(key) = idempotency_key {
        req = req.header("Idempotency-Key", key);
    }
    let resp = req.body(body).send().await.expect("raw post");
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    (status, text)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn c1_profile_upgrades_to_v2_preserving_identity_and_data() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("c1-upgrade-profile");

    // Seed a realistic C1 profile (v1 schema, protected NTFS directories, profile.json).
    let prepared = apollo_service::profile::prepare_data_root(&root).unwrap();
    let c1_profile_id = Uuid::new_v4();
    #[cfg(windows)]
    let owner_sid = apollo_client::profile::win::current_user_sid_string().unwrap();
    #[cfg(not(windows))]
    let owner_sid = "unknown".to_string();

    let doc = ProfileDocument {
        profile_id: c1_profile_id,
        owner_sid,
        profile_schema_version: 1,
    };
    let doc_bytes = serde_json::to_vec_pretty(&doc).unwrap();
    #[cfg(windows)]
    apollo_client::profile::win::write_protected_file(&prepared.join("profile.json"), &doc_bytes)
        .unwrap();
    #[cfg(not(windows))]
    std::fs::write(prepared.join("profile.json"), &doc_bytes).unwrap();

    {
        let conn = Connection::open(prepared.join("state.sqlite")).unwrap();
        conn.execute_batch(
            "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO meta (key, value) VALUES ('db_schema_version', '1');
             INSERT INTO meta (key, value) VALUES ('c1_marker', 'preserved-c1-value');",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO meta (key, value) VALUES ('profile_id', ?1)",
            [c1_profile_id.to_string()],
        )
        .unwrap();
    }

    let service = start_service(&root).await.expect("upgrade C1 profile");
    assert_eq!(service.profile_id, c1_profile_id);

    let client = ApiClient::connect(&root).await.expect("connect");
    let status = client.status().await.expect("status");
    assert_eq!(status.data.profile_id, c1_profile_id);
    assert_eq!(status.data.schema_version, apollo_core::DB_SCHEMA_VERSION);

    let caps = client
        .capabilities(client.negotiated_version())
        .await
        .expect("capabilities");
    assert_eq!(caps.data.features.get("tasks"), Some(&true));

    // Verify existing C1 data and identity were preserved alongside the new v2 tables.
    service
        .store
        .with_connection(|conn| {
            let stored_pid: String =
                conn.query_row("SELECT value FROM meta WHERE key = 'profile_id'", [], |r| {
                    r.get(0)
                })?;
            let stored_ver: String = conn.query_row(
                "SELECT value FROM meta WHERE key = 'db_schema_version'",
                [],
                |r| r.get(0),
            )?;
            let marker: String =
                conn.query_row("SELECT value FROM meta WHERE key = 'c1_marker'", [], |r| {
                    r.get(0)
                })?;
            assert_eq!(stored_pid, c1_profile_id.to_string());
            assert_eq!(stored_ver, apollo_core::DB_SCHEMA_VERSION.to_string());
            assert_eq!(marker, "preserved-c1-value");
            Ok(())
        })
        .unwrap();
    assert_eq!(db_counts(&root), (0, 0, 0, 0));

    shutdown_with_deadline(service).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn atomic_admission_persists_records_and_survives_restart() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("admit-restart");

    let service = start_service(&root).await.expect("start service");
    service.store.register_fixture_project("policies").unwrap();
    service
        .store
        .register_fixture_source("policies", "policy-old", None)
        .unwrap();
    service
        .store
        .register_fixture_source("policies", "policy-new", None)
        .unwrap();

    let client = ApiClient::connect(&root).await.expect("connect");
    let submit = Submit {
        project_id: "policies".into(),
        goal: "Compare the policy revisions.".into(),
        source_ids: vec!["policy-old".into(), "policy-new".into()],
    };
    let first = client
        .submit_task("core.compare:001", &submit)
        .await
        .expect("initial admission");
    assert!(!first.data.replayed);

    assert_eq!(db_counts(&root), (1, 1, 1, 1));
    service
        .store
        .with_connection(|conn| {
            let (project_id, goal, source_ids_json): (String, String, String) = conn.query_row(
                "SELECT project_id, goal, source_ids_json FROM tasks WHERE task_id = ?1",
                [first.data.task_id.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            assert_eq!(project_id, "policies");
            assert_eq!(goal, "Compare the policy revisions.");
            assert_eq!(source_ids_json, r#"["policy-old","policy-new"]"#);

            let (attempt_number, parent_run_id, state, cancel_requested, cursor_seq, min_seq): (
                i64,
                Option<String>,
                String,
                i64,
                i64,
                i64,
            ) = conn.query_row(
                "SELECT attempt_number, parent_run_id, state, cancel_requested, cursor_seq, min_retained_seq
                 FROM runs WHERE run_id = ?1",
                [first.data.run_id.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )?;
            assert_eq!(attempt_number, 1);
            assert!(parent_run_id.is_none());
            assert_eq!(state, "queued");
            assert_eq!(cancel_requested, 0);
            assert_eq!(cursor_seq, 1);
            assert_eq!(min_seq, 1);

            let (seq, event_type, ev_state): (i64, String, String) = conn.query_row(
                "SELECT seq, event_type, state FROM run_events WHERE run_id = ?1",
                [first.data.run_id.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            assert_eq!(seq, 1);
            assert_eq!(event_type, "admitted");
            assert_eq!(ev_state, "queued");
            Ok(())
        })
        .unwrap();

    // Restart the service and verify the original receipt and IDs survive.
    shutdown_with_deadline(service).await;
    let restarted = start_service(&root).await.expect("restart service");
    let client2 = ApiClient::connect(&root).await.expect("reconnect");
    let replayed = client2
        .submit_task("core.compare:001", &submit)
        .await
        .expect("replay after restart");
    assert!(replayed.data.replayed);
    assert_eq!(replayed.data.task_id, first.data.task_id);
    assert_eq!(replayed.data.run_id, first.data.run_id);
    assert_eq!(db_counts(&root), (1, 1, 1, 1));

    shutdown_with_deadline(restarted).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unknown_unauthorized_and_rollback_leave_zero_records() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("reject-rollback");

    let service = start_service(&root).await.expect("start service");
    service.store.register_fixture_project("policies").unwrap();
    service.store.register_fixture_project("other").unwrap();
    service
        .store
        .register_fixture_source("policies", "policy-old", None)
        .unwrap();
    service
        .store
        .register_fixture_source("other", "other-doc", None)
        .unwrap();

    let client = ApiClient::connect(&root).await.expect("connect");

    // Unknown project -> 404 not_found, zero rows.
    let err = client
        .submit_task(
            "core.reject:001",
            &Submit {
                project_id: "unknown-project".into(),
                goal: "Compare".into(),
                source_ids: vec!["policy-old".into()],
            },
        )
        .await
        .expect_err("unknown project must fail");
    assert_eq!(err.code(), "not_found");
    assert_eq!(db_counts(&root), (0, 0, 0, 0));

    // Unknown source -> 404 not_found, zero rows.
    let err = client
        .submit_task(
            "core.reject:002",
            &Submit {
                project_id: "policies".into(),
                goal: "Compare".into(),
                source_ids: vec!["policy-old".into(), "missing-source".into()],
            },
        )
        .await
        .expect_err("unknown source must fail");
    assert_eq!(err.code(), "not_found");
    assert_eq!(db_counts(&root), (0, 0, 0, 0));

    // Source registered under a different project -> 404 not_found, zero rows.
    let err = client
        .submit_task(
            "core.reject:003",
            &Submit {
                project_id: "policies".into(),
                goal: "Compare".into(),
                source_ids: vec!["other-doc".into()],
            },
        )
        .await
        .expect_err("cross-project source must fail");
    assert_eq!(err.code(), "not_found");
    assert_eq!(db_counts(&root), (0, 0, 0, 0));

    // Inject a mid-transaction SQLite failure on the final table (`idempotency_receipts`)
    // to prove task, run, and initial event roll back together.
    service
        .store
        .with_connection(|conn| {
            conn.execute_batch(
                "CREATE TRIGGER fail_receipt_insert
                 BEFORE INSERT ON idempotency_receipts
                 BEGIN
                     SELECT RAISE(ABORT, 'injected_mid_tx_failure');
                 END;",
            )?;
            Ok(())
        })
        .unwrap();

    let valid_submit = Submit {
        project_id: "policies".into(),
        goal: "Compare after rollback".into(),
        source_ids: vec!["policy-old".into()],
    };
    let err = client
        .submit_task("core.rollback:001", &valid_submit)
        .await
        .expect_err("mid-tx abort must fail");
    assert_eq!(err.code(), "internal_error");
    assert_eq!(
        db_counts(&root),
        (0, 0, 0, 0),
        "rollback must leave zero tasks, runs, events, or receipts"
    );

    service
        .store
        .with_connection(|conn| {
            conn.execute_batch("DROP TRIGGER fail_receipt_insert;")?;
            Ok(())
        })
        .unwrap();

    // Retrying the same key after rollback now succeeds cleanly.
    let admitted = client
        .submit_task("core.rollback:001", &valid_submit)
        .await
        .expect("admission after rollback");
    assert!(!admitted.data.replayed);
    assert_eq!(db_counts(&root), (1, 1, 1, 1));

    shutdown_with_deadline(service).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_equivalent_submissions_admit_exactly_once() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("concurrent-admit");

    let service = start_service(&root).await.expect("start service");
    service.store.register_fixture_project("policies").unwrap();
    service
        .store
        .register_fixture_source("policies", "policy-old", None)
        .unwrap();
    service
        .store
        .register_fixture_source("policies", "policy-new", None)
        .unwrap();

    let client = ApiClient::connect(&root).await.expect("connect");
    let submit = Submit {
        project_id: "policies".into(),
        goal: "Concurrent compare".into(),
        source_ids: vec!["policy-old".into(), "policy-new".into()],
    };

    let mut set = JoinSet::new();
    for _ in 0..12 {
        let c = client.clone();
        let s = submit.clone();
        set.spawn(async move { c.submit_task("core.concurrent:001", &s).await });
    }

    let mut results = Vec::new();
    while let Some(joined) = set.join_next().await {
        results.push(joined.expect("task join").expect("submit ok"));
    }

    let fresh_count = results.iter().filter(|r| !r.data.replayed).count();
    let replay_count = results.iter().filter(|r| r.data.replayed).count();
    assert_eq!(fresh_count, 1, "exactly one caller must be the fresh admit");
    assert_eq!(replay_count, 11, "all other concurrent callers must replay");

    let expected_task = results[0].data.task_id;
    let expected_run = results[0].data.run_id;
    for res in &results {
        assert_eq!(res.data.task_id, expected_task);
        assert_eq!(res.data.run_id, expected_run);
    }
    assert_eq!(db_counts(&root), (1, 1, 1, 1));

    shutdown_with_deadline(service).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn strict_json_auth_ordering_semantic_equivalence_and_conflict() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("strict-semantic");

    let service = start_service(&root).await.expect("start service");
    service.store.register_fixture_project("policies").unwrap();
    service
        .store
        .register_fixture_source("policies", "policy-old", None)
        .unwrap();
    service
        .store
        .register_fixture_source("policies", "policy-new", None)
        .unwrap();

    let disc = profile::read_discovery(&root).unwrap();
    let raw = raw_https_client(&disc);

    // 1. Valid initial admission via raw JSON.
    let initial_body =
        br#"{"project_id":"policies","goal":"Compare \"A\" & B","source_ids":["policy-old","policy-new"]}"#
            .to_vec();
    let (status, text) = post_raw_tasks(
        &raw,
        &disc,
        Some(&disc.bearer_token),
        None,
        None,
        Some("core.equiv:001"),
        initial_body,
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::OK, "body: {text}");
    let first: AdmissionEnvelope = serde_json::from_str(&text).unwrap();
    assert!(!first.data.replayed);

    // 2. Auth and Host/Origin checks run BEFORE receipt lookup (no IDs disclosed).
    let (st, tx) = post_raw_tasks(
        &raw,
        &disc,
        Some("wrong-bearer"),
        None,
        None,
        Some("core.equiv:001"),
        br#"{"project_id":"policies","goal":"Compare \"A\" & B","source_ids":["policy-old","policy-new"]}"#.to_vec(),
    )
    .await;
    assert_eq!(st, reqwest::StatusCode::UNAUTHORIZED);
    let err: ErrorEnvelopeOuter = serde_json::from_str(&tx).unwrap();
    assert_eq!(err.error.code, "invalid_credential");
    assert!(!tx.contains(&first.data.task_id.to_string()));
    assert!(!tx.contains(&first.data.run_id.to_string()));

    let (st, tx) = post_raw_tasks(
        &raw,
        &disc,
        Some(&disc.bearer_token),
        Some("evil.example:443"),
        None,
        Some("core.equiv:001"),
        br#"{}"#.to_vec(),
    )
    .await;
    assert_eq!(st, reqwest::StatusCode::FORBIDDEN);
    assert_eq!(
        serde_json::from_str::<ErrorEnvelopeOuter>(&tx)
            .unwrap()
            .error
            .code,
        "invalid_host"
    );

    let (st, tx) = post_raw_tasks(
        &raw,
        &disc,
        Some(&disc.bearer_token),
        None,
        Some("https://evil.example"),
        Some("core.equiv:001"),
        br#"{}"#.to_vec(),
    )
    .await;
    assert_eq!(st, reqwest::StatusCode::FORBIDDEN);
    assert_eq!(
        serde_json::from_str::<ErrorEnvelopeOuter>(&tx)
            .unwrap()
            .error
            .code,
        "origin_not_allowed"
    );

    // 3. Equivalent payload with different JSON key order and Unicode escapes returns original receipt.
    let escaped_reordered =
        br#"{"source_ids":["\u0070olicy-old","policy-new"],"goal":"Compare \u0022A\u0022 \u0026 B","project_id":"policies"}"#
            .to_vec();
    let (status, text) = post_raw_tasks(
        &raw,
        &disc,
        Some(&disc.bearer_token),
        None,
        None,
        Some("core.equiv:001"),
        escaped_reordered,
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::OK, "body: {text}");
    let replay: AdmissionEnvelope = serde_json::from_str(&text).unwrap();
    assert!(replay.data.replayed);
    assert_eq!(replay.data.task_id, first.data.task_id);
    assert_eq!(replay.data.run_id, first.data.run_id);

    // 4. Reordered source_ids on the same key -> 409 idempotency_conflict.
    let reordered_sources =
        br#"{"project_id":"policies","goal":"Compare \"A\" & B","source_ids":["policy-new","policy-old"]}"#
            .to_vec();
    let (status, text) = post_raw_tasks(
        &raw,
        &disc,
        Some(&disc.bearer_token),
        None,
        None,
        Some("core.equiv:001"),
        reordered_sources,
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::CONFLICT);
    assert_eq!(
        serde_json::from_str::<ErrorEnvelopeOuter>(&text)
            .unwrap()
            .error
            .code,
        "idempotency_conflict"
    );

    // 5. Strict rejection of missing/invalid key, duplicate JSON keys, unknown fields, duplicate sources.
    for (label, key, body) in [
        (
            "missing key",
            None,
            br#"{"project_id":"policies","goal":"g","source_ids":["policy-old"]}"#.to_vec(),
        ),
        (
            "internal whitespace key",
            Some("core bad"),
            br#"{"project_id":"policies","goal":"g","source_ids":["policy-old"]}"#.to_vec(),
        ),
        (
            "disallowed slash key",
            Some("core/bad"),
            br#"{"project_id":"policies","goal":"g","source_ids":["policy-old"]}"#.to_vec(),
        ),
        (
            "duplicate JSON key",
            Some("core.dup:001"),
            br#"{"project_id":"policies","project_id":"policies","goal":"g","source_ids":["policy-old"]}"#.to_vec(),
        ),
        (
            "unknown field",
            Some("core.unk:001"),
            br#"{"project_id":"policies","goal":"g","source_ids":["policy-old"],"path":"C:\\outside"}"#.to_vec(),
        ),
        (
            "duplicate source_ids",
            Some("core.dupsrc:001"),
            br#"{"project_id":"policies","goal":"g","source_ids":["policy-old","policy-old"]}"#.to_vec(),
        ),
    ] {
        let (st, tx) = post_raw_tasks(
            &raw,
            &disc,
            Some(&disc.bearer_token),
            None,
            None,
            key,
            body,
        )
        .await;
        assert_eq!(st, reqwest::StatusCode::BAD_REQUEST, "{label}: {tx}");
        assert_eq!(
            serde_json::from_str::<ErrorEnvelopeOuter>(&tx)
                .unwrap()
                .error
                .code,
            "invalid_request",
            "{label}"
        );
    }

    // Client-side validation rejects leading/trailing whitespace before HTTP OWS trimming.
    let client = ApiClient::connect(&root).await.expect("connect");
    let ws_err = client
        .submit_task(
            " core.bad",
            &Submit {
                project_id: "policies".into(),
                goal: "g".into(),
                source_ids: vec!["policy-old".into()],
            },
        )
        .await
        .expect_err("leading whitespace key must be rejected");
    assert_eq!(ws_err.code(), "invalid_request");

    assert_eq!(db_counts(&root), (1, 1, 1, 1));
    shutdown_with_deadline(service).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lost_response_after_commit_and_explicit_replay() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("lost-response");

    let post_counter = Arc::new(AtomicUsize::new(0));
    let fault = Arc::new(MutationFaultControl::new(
        MutationFaultKind::DropAfterCommit,
    ));
    let service = start_service_with_metrics(
        &root,
        ListenerMetrics {
            fixture_hooks: FixtureHooks {
                post_tasks_counter: Some(Arc::clone(&post_counter)),
                mutation_fault: Some(Arc::clone(&fault)),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .await
    .expect("start service");

    service.store.register_fixture_project("policies").unwrap();
    service
        .store
        .register_fixture_source("policies", "policy-old", None)
        .unwrap();

    let client = ApiClient::connect(&root).await.expect("connect");
    let submit = Submit {
        project_id: "policies".into(),
        goal: "Lost response compare".into(),
        source_ids: vec!["policy-old".into()],
    };

    // First call commits on the server, then drops the connection before response.
    let err = client
        .submit_task("core.lost:001", &submit)
        .await
        .expect_err("lost response must return transport_interrupted");
    assert_eq!(err.code(), "transport_interrupted");
    assert_eq!(
        post_counter.load(Ordering::SeqCst),
        1,
        "client must never automatically resend POST /v1/tasks"
    );
    assert_eq!(
        db_counts(&root),
        (1, 1, 1, 1),
        "commit must already be durable in SQLite"
    );

    // Explicit caller replay returns the original committed IDs with replayed=true.
    let replayed = client
        .submit_task("core.lost:001", &submit)
        .await
        .expect("explicit replay must succeed");
    assert!(replayed.data.replayed);
    assert_eq!(post_counter.load(Ordering::SeqCst), 2);
    assert_eq!(db_counts(&root), (1, 1, 1, 1));

    shutdown_with_deadline(service).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn grant_revocation_allows_authenticated_equivalent_replay_but_denies_new_work() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("grant-revocation");

    let service = start_service(&root).await.expect("start service");
    service.store.register_fixture_project("policies").unwrap();
    service
        .store
        .register_fixture_source("policies", "policy-old", None)
        .unwrap();
    service
        .store
        .register_fixture_source("policies", "policy-new", None)
        .unwrap();

    let client = ApiClient::connect(&root).await.expect("connect");
    let submit = Submit {
        project_id: "policies".into(),
        goal: "Revocation test compare".into(),
        source_ids: vec!["policy-old".into(), "policy-new".into()],
    };

    let original = client
        .submit_task("core.revoke:001", &submit)
        .await
        .expect("initial submit");
    assert!(!original.data.replayed);
    assert_eq!(db_counts(&root), (1, 1, 1, 1));

    // Revoke one source grant.
    service
        .store
        .revoke_fixture_source("policies", "policy-new")
        .unwrap();

    // Authenticated equivalent replay returns original IDs with replayed=true and creates no work.
    let replayed = client
        .submit_task("core.revoke:001", &submit)
        .await
        .expect("replay after source revocation");
    assert!(replayed.data.replayed);
    assert_eq!(replayed.data.task_id, original.data.task_id);
    assert_eq!(replayed.data.run_id, original.data.run_id);
    assert_eq!(db_counts(&root), (1, 1, 1, 1));

    // Changed payload on the revoked key still conflicts.
    let conflict = client
        .submit_task(
            "core.revoke:001",
            &Submit {
                project_id: "policies".into(),
                goal: "Different goal".into(),
                source_ids: vec!["policy-old".into()],
            },
        )
        .await
        .expect_err("changed payload must conflict");
    assert_eq!(conflict.code(), "idempotency_conflict");

    // A new key using the revoked source is denied with 403 grant_revoked and writes nothing.
    let denied = client
        .submit_task("core.revoke:002", &submit)
        .await
        .expect_err("new work after source revocation must be denied");
    assert_eq!(denied.code(), "grant_revoked");
    assert_eq!(db_counts(&root), (1, 1, 1, 1));

    // Revoke the project itself: original replay still succeeds, new work is denied.
    service.store.revoke_fixture_project("policies").unwrap();
    let replayed_proj = client
        .submit_task("core.revoke:001", &submit)
        .await
        .expect("replay after project revocation");
    assert!(replayed_proj.data.replayed);
    assert_eq!(replayed_proj.data.task_id, original.data.task_id);
    assert_eq!(replayed_proj.data.run_id, original.data.run_id);

    let denied_proj = client
        .submit_task(
            "core.revoke:003",
            &Submit {
                project_id: "policies".into(),
                goal: "After project revoke".into(),
                source_ids: vec!["policy-old".into()],
            },
        )
        .await
        .expect_err("new work after project revocation must be denied");
    assert_eq!(denied_proj.code(), "grant_revoked");
    assert_eq!(db_counts(&root), (1, 1, 1, 1));

    shutdown_with_deadline(service).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn contended_admission_cannot_commit_after_shutdown_and_successor_replay_resolves_outcome() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("shutdown-ownership");

    let post_counter = Arc::new(AtomicUsize::new(0));
    let service = start_service_with_metrics(
        &root,
        ListenerMetrics {
            fixture_hooks: FixtureHooks {
                post_tasks_counter: Some(Arc::clone(&post_counter)),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .await
    .expect("start service");

    service.store.register_fixture_project("policies").unwrap();
    service
        .store
        .register_fixture_source("policies", "policy-old", None)
        .unwrap();

    let client = ApiClient::connect(&root).await.expect("connect");
    let submit = Submit {
        project_id: "policies".into(),
        goal: "Contended shutdown ownership check".into(),
        source_ids: vec!["policy-old".into()],
    };

    // Hold SQLite's write lock through a separate connection so the service's
    // admission transaction blocks in BEGIN IMMEDIATE.
    let blocker = Connection::open(root.join("state.sqlite")).expect("open blocker sqlite");
    blocker
        .execute_batch("BEGIN IMMEDIATE;")
        .expect("acquire external write lock");

    let submit_client = client.clone();
    let submit_payload = submit.clone();
    let inflight = tokio::spawn(async move {
        submit_client
            .submit_task("core.shutdown:001", &submit_payload)
            .await
    });

    // Wait until POST /v1/tasks has entered the handler and reached the blocking write.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while post_counter.load(Ordering::SeqCst) == 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "POST /v1/tasks did not enter handler in time"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;

    // Shut down while SQLite is still contended: shutdown must wait for the
    // blocking DB work to unwind and close SQLite before releasing owner.lock.
    shutdown_with_deadline(service).await;

    let inflight_err = inflight
        .await
        .expect("join inflight task")
        .expect_err("contended submission interrupted by shutdown must not succeed");
    assert!(
        matches!(
            inflight_err.code(),
            "transport_interrupted" | "service_draining"
        ),
        "unexpected error code: {}",
        inflight_err.code()
    );

    // Release the SQLite blocker and confirm the stopped service cannot commit late.
    blocker
        .execute_batch("ROLLBACK;")
        .expect("release external write lock");
    drop(blocker);
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(
        db_counts(&root),
        (0, 0, 0, 0),
        "original service must never commit after shutdown released profile ownership"
    );

    // A successor cleanly acquires the same profile and explicit replay resolves the outcome.
    let successor = start_service(&root).await.expect("start successor service");
    let client2 = ApiClient::connect(&root).await.expect("connect successor");
    let resolved = client2
        .submit_task("core.shutdown:001", &submit)
        .await
        .expect("explicit replay on successor must resolve outcome");
    assert!(!resolved.data.replayed);
    assert_eq!(db_counts(&root), (1, 1, 1, 1));

    let replayed = client2
        .submit_task("core.shutdown:001", &submit)
        .await
        .expect("second replay must return original receipt");
    assert!(replayed.data.replayed);
    assert_eq!(replayed.data.task_id, resolved.data.task_id);
    assert_eq!(replayed.data.run_id, resolved.data.run_id);

    shutdown_with_deadline(successor).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn oversized_request_enforces_auth_before_body_and_returns_typed_envelope() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("oversized-auth-order");

    let service = start_service(&root).await.expect("start service");
    service.store.register_fixture_project("policies").unwrap();
    service
        .store
        .register_fixture_source("policies", "policy-old", None)
        .unwrap();

    let disc = profile::read_discovery(&root).unwrap();
    let raw = raw_https_client(&disc);

    // 24 KiB JSON body (exceeds MAX_REQUEST_BYTES = 16 KiB).
    let pad = " ".repeat(24 * 1024);
    let oversized_body =
        format!(r#"{{"project_id":"policies","goal":"Compare","source_ids":["policy-old"]{pad}}}"#)
            .into_bytes();
    assert!(oversized_body.len() > apollo_core::admission::MAX_REQUEST_BYTES);

    // 1. Validly authenticated oversized request -> 400 invalid_request JSON envelope, zero rows.
    let (status, text) = post_raw_tasks(
        &raw,
        &disc,
        Some(&disc.bearer_token),
        None,
        None,
        Some("core.oversize:001"),
        oversized_body.clone(),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "body: {text}");
    let err: ErrorEnvelopeOuter = serde_json::from_str(&text)
        .expect("oversized rejection must use Apollo JSON error envelope");
    assert_eq!(err.error.code, "invalid_request");
    assert_eq!(db_counts(&root), (0, 0, 0, 0));

    // 2. Unauthenticated oversized request (wrong bearer) -> 401 invalid_credential BEFORE body read.
    let (status, text) = post_raw_tasks(
        &raw,
        &disc,
        Some("wrong-bearer-token"),
        None,
        None,
        Some("core.oversize:002"),
        oversized_body.clone(),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::UNAUTHORIZED, "body: {text}");
    let err: ErrorEnvelopeOuter = serde_json::from_str(&text)
        .expect("unauthenticated oversized rejection must use Apollo JSON error envelope");
    assert_eq!(err.error.code, "invalid_credential");

    // 3. Missing bearer on oversized request -> 401 invalid_credential BEFORE body read.
    let (status, text) = post_raw_tasks(
        &raw,
        &disc,
        None,
        None,
        None,
        Some("core.oversize:003"),
        oversized_body,
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::UNAUTHORIZED, "body: {text}");
    let err: ErrorEnvelopeOuter = serde_json::from_str(&text)
        .expect("missing-bearer oversized rejection must use Apollo JSON error envelope");
    assert_eq!(err.error.code, "invalid_credential");

    assert_eq!(db_counts(&root), (0, 0, 0, 0));
    shutdown_with_deadline(service).await;
}
