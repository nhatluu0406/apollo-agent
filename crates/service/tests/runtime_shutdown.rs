//! V1 — authenticated runner shutdown (G-S / D1.1a).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;

use apollo_client::connect::ApiClient;
use apollo_core::runs::EventKind;
use apollo_core::wire::{Discovery, RunState, ServiceState, Submit};
use apollo_service::api::{FixtureHooks, MutationFaultControl, MutationFaultKind};
use apollo_service::bootstrap::{
    start_service, start_service_with_metrics, ListenerMetrics, RunningService,
};
use reqwest::header::{AUTHORIZATION, HOST};
use serde_json::Value;
use tempfile::TempDir;
use uuid::Uuid;

async fn shutdown_with_deadline(service: RunningService) {
    tokio::time::timeout(Duration::from_secs(15), service.shutdown())
        .await
        .expect("service shutdown timed out")
        .expect("service shutdown failed");
}

fn test_profile_dir(name: &str) -> (TempDir, std::path::PathBuf) {
    let dir = tempfile::Builder::new()
        .prefix(&format!("apollo-d11a-{name}-"))
        .tempdir()
        .expect("create temp parent");
    let root = dir.path().join("data");
    (dir, root)
}

fn register_default_grants(svc: &RunningService) {
    svc.store.register_fixture_project("policies").unwrap();
    svc.store
        .register_fixture_source("policies", "policy-old", None)
        .unwrap();
    svc.store
        .register_fixture_source("policies", "policy-new", None)
        .unwrap();
}

async fn raw_shutdown_post(
    disc: &Discovery,
    build: impl FnOnce(reqwest::RequestBuilder) -> reqwest::RequestBuilder,
) -> (u16, Value) {
    apollo_client::crypto::ensure_rustls_provider();
    let mut roots = rustls::RootCertStore::empty();
    let mut reader = std::io::Cursor::new(disc.tls_ca_cert_pem.as_bytes());
    for cert in rustls_pemfile::certs(&mut reader) {
        roots.add(cert.unwrap()).unwrap();
    }
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let mut config = rustls::ClientConfig::builder_with_provider(provider.into())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.enable_early_data = false;
    config.resumption = rustls::client::Resumption::disabled();
    let client = reqwest::Client::builder()
        .use_preconfigured_tls(config)
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let url = format!("https://{}:{}/v1/service/shutdown", disc.host, disc.port);
    let host = format!("{}:{}", disc.host, disc.port);
    let req = build(client.post(&url).header(HOST, &host));
    let resp = req.send().await.unwrap();
    let status = resp.status().as_u16();
    let body = resp.json().await.unwrap_or(Value::Null);
    (status, body)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shutdown_ack_auth_idempotency_drain_restart_and_recovery() {
    let (_tmp, root) = test_profile_dir("shutdown-core");
    let post_shutdown = Arc::new(AtomicUsize::new(0));
    let hold = Arc::new(Notify::new());
    let entered = Arc::new(Notify::new());
    let svc = start_service_with_metrics(
        &root,
        ListenerMetrics {
            fixture_hooks: FixtureHooks {
                post_shutdown_counter: Some(Arc::clone(&post_shutdown)),
                shutdown_hold_before_signal: Some(Arc::clone(&hold)),
                shutdown_hold_entered: Some(Arc::clone(&entered)),
                ..FixtureHooks::default()
            },
            ..ListenerMetrics::default()
        },
    )
    .await
    .expect("start service");
    register_default_grants(&svc);
    let profile_id = svc.profile_id;
    let instance_id = svc.instance_id;
    let client = ApiClient::connect(&root).await.expect("connect");

    let caps = client
        .capabilities(client.negotiated_version())
        .await
        .expect("capabilities");
    assert_eq!(caps.data.features.get("shutdown"), Some(&true));

    let status = client.status().await.expect("status");
    assert_eq!(status.data.state, ServiceState::Ready);

    let discovery = client.discovery();
    let bearer = discovery.bearer_token.clone();

    let (code, body) = raw_shutdown_post(&discovery, |r| {
        r.header("X-Apollo-Instance-Id", instance_id.to_string())
            .header("X-Apollo-Protocol-Version", "1.0")
    })
    .await;
    assert_eq!(code, 401);
    assert_eq!(body["error"]["code"], "invalid_credential");

    let (code, body) = raw_shutdown_post(&discovery, |r| {
        r.header(HOST, "127.0.0.1:1")
            .header(AUTHORIZATION, format!("Bearer {bearer}"))
            .header("X-Apollo-Instance-Id", instance_id.to_string())
            .header("X-Apollo-Protocol-Version", "1.0")
    })
    .await;
    assert_eq!(code, 403);
    assert_eq!(body["error"]["code"], "invalid_host");

    let (code, body) = raw_shutdown_post(&discovery, |r| {
        r.header(AUTHORIZATION, format!("Bearer {bearer}"))
            .header("X-Apollo-Instance-Id", instance_id.to_string())
            .header("X-Apollo-Protocol-Version", "1.0")
            .header("Origin", "https://evil.example")
    })
    .await;
    assert_eq!(code, 403);
    assert_eq!(body["error"]["code"], "origin_not_allowed");

    let (code, body) = raw_shutdown_post(&discovery, |r| {
        r.header(AUTHORIZATION, format!("Bearer {bearer}"))
            .header("X-Apollo-Instance-Id", Uuid::new_v4().to_string())
            .header("X-Apollo-Protocol-Version", "1.0")
    })
    .await;
    assert_eq!(code, 401);
    assert_eq!(body["error"]["code"], "instance_mismatch");

    let still = client.status().await.expect("status after rejections");
    assert_eq!(still.data.instance_id, instance_id);
    assert_eq!(still.data.state, ServiceState::Ready);

    let c1 = client.clone();
    let c2 = client.clone();
    let entered_wait = entered.notified();
    tokio::pin!(entered_wait);
    let first_task = tokio::spawn(async move { c1.shutdown().await });
    tokio::time::timeout(Duration::from_secs(5), &mut entered_wait)
        .await
        .expect("first shutdown never entered hold");
    let second = c2.shutdown().await.expect("overlap shutdown");
    hold.notify_waiters();
    let first = first_task
        .await
        .expect("join first")
        .expect("first shutdown");
    assert_eq!(first.data.profile_id, profile_id);
    assert_eq!(first.data.instance_id, instance_id);
    assert_eq!(first.data.pid, std::process::id());
    assert_eq!(first.data.state, ServiceState::Draining);
    assert!(!first.data.already_draining);
    assert_eq!(second.data.state, ServiceState::Draining);
    assert!(second.data.already_draining);
    assert!(post_shutdown.load(Ordering::SeqCst) >= 2);

    let mut saw_draining = false;
    for _ in 0..20 {
        match client
            .submit_task(
                "d11a.drain.sub:001",
                &Submit {
                    project_id: "policies".into(),
                    goal: "should drain".into(),
                    source_ids: vec!["policy-old".into(), "policy-new".into()],
                },
            )
            .await
        {
            Err(err) if err.code() == "service_draining" => {
                saw_draining = true;
                break;
            }
            Err(err)
                if matches!(
                    err.code(),
                    "transport_interrupted" | "service_unavailable" | "instance_mismatch"
                ) =>
            {
                saw_draining = true;
                break;
            }
            Ok(_) => break,
            Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
        }
    }
    assert!(
        saw_draining,
        "expected service_draining or closed listener during drain"
    );

    let endpoint = root.join("runtime").join("endpoint.json");
    shutdown_with_deadline(svc).await;
    assert!(
        !endpoint.exists(),
        "discovery must be removed before lock release"
    );

    let svc2 = start_service(&root).await.expect("restart service");
    assert_eq!(svc2.profile_id, profile_id);
    assert_ne!(svc2.instance_id, instance_id);
    let client2 = ApiClient::connect(&root).await.expect("reconnect");
    let status2 = client2.status().await.expect("status after restart");
    assert_eq!(status2.data.profile_id, profile_id);
    assert_eq!(status2.data.instance_id, svc2.instance_id);
    assert_eq!(status2.data.state, ServiceState::Ready);
    shutdown_with_deadline(svc2).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shutdown_disabled_feature_and_running_recovery() {
    let (_tmp, root) = test_profile_dir("shutdown-disabled");
    let svc = start_service_with_metrics(
        &root,
        ListenerMetrics {
            shutdown_enabled: Some(false),
            ..ListenerMetrics::default()
        },
    )
    .await
    .expect("start");
    register_default_grants(&svc);
    let client = ApiClient::connect(&root).await.expect("connect");
    let caps = client
        .capabilities(client.negotiated_version())
        .await
        .expect("caps");
    assert_ne!(caps.data.features.get("shutdown"), Some(&true));
    let err = client.shutdown().await.expect_err("shutdown disabled");
    assert_eq!(err.code(), "capability_unavailable");
    shutdown_with_deadline(svc).await;

    let (_tmp2, root2) = test_profile_dir("shutdown-recovery");
    let svc1 = start_service(&root2).await.expect("start1");
    register_default_grants(&svc1);
    let client1 = ApiClient::connect(&root2).await.expect("connect1");
    let run_id = client1
        .submit_task(
            "d11a.rec.running:001",
            &Submit {
                project_id: "policies".into(),
                goal: "running without publication".into(),
                source_ids: vec!["policy-old".into(), "policy-new".into()],
            },
        )
        .await
        .unwrap()
        .data
        .run_id;
    svc1.store
        .transition_run(
            run_id,
            RunState::Running,
            EventKind::StateChanged,
            None,
            None,
        )
        .unwrap();
    let ack = client1.shutdown().await.expect("shutdown ack");
    assert!(!ack.data.already_draining);
    assert_eq!(ack.data.state, ServiceState::Draining);
    shutdown_with_deadline(svc1).await;

    let svc2 = start_service(&root2).await.expect("start2");
    let client2 = ApiClient::connect(&root2).await.expect("connect2");
    let snap = client2.get_run(run_id).await.expect("recovered run").data;
    assert_eq!(snap.state, RunState::Interrupted);
    let outcome = snap.outcome.as_ref().expect("outcome");
    assert_eq!(outcome.reason.as_deref(), Some("service_restarted"));
    assert!(!outcome.reconciliation_required);
    shutdown_with_deadline(svc2).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shutdown_drop_after_commit_does_not_resend() {
    let (_tmp, root) = test_profile_dir("shutdown-drop");
    let counter = Arc::new(AtomicUsize::new(0));
    let fault = Arc::new(MutationFaultControl::new(
        MutationFaultKind::DropAfterCommit,
    ));
    let svc = start_service_with_metrics(
        &root,
        ListenerMetrics {
            fixture_hooks: FixtureHooks {
                post_shutdown_counter: Some(Arc::clone(&counter)),
                mutation_fault: Some(Arc::clone(&fault)),
                ..FixtureHooks::default()
            },
            ..ListenerMetrics::default()
        },
    )
    .await
    .expect("start");
    let client = ApiClient::connect(&root).await.expect("connect");
    let err = client.shutdown().await.expect_err("dropped response");
    assert_eq!(err.code(), "transport_interrupted");
    assert_eq!(counter.load(Ordering::SeqCst), 1, "no automatic resend");
    let _ = err;
    shutdown_with_deadline(svc).await;
}

#[tokio::test]
async fn shutdown_foreground_latch_survives_accept_before_wait() {
    let (_tmp, root) = test_profile_dir("shutdown-latch");
    let svc = start_service(&root).await.expect("start");
    let mut fg = svc.shutdown_foreground();
    let client = ApiClient::connect(&root).await.expect("connect");
    let ack = client.shutdown().await.expect("shutdown ack").data;
    assert!(!ack.already_draining);
    assert!(svc.shutdown_accepted());
    assert!(*fg.borrow_and_update());
    shutdown_with_deadline(svc).await;
}

#[tokio::test]
async fn shutdown_timeout_zero_with_delayed_drain_returns_unconfirmed() {
    let (_tmp, root) = test_profile_dir("shutdown-delay");
    let svc = start_service_with_metrics(
        &root,
        ListenerMetrics {
            shutdown_drain_delay: Some(Duration::from_secs(5)),
            ..ListenerMetrics::default()
        },
    )
    .await
    .expect("start");
    let client = ApiClient::connect(&root).await.expect("connect");
    let err = apollo_client::process::shutdown_runner_with_wait(
        &client,
        apollo_client::process::shutdown_wait_duration(0),
    )
    .await
    .expect_err("immediate wait on slow drain");
    assert_eq!(err.code(), "shutdown_unconfirmed");
    shutdown_with_deadline(svc).await;
}

#[tokio::test]
async fn shutdown_pinned_transport_rejects_rediscovery_zero_posts_to_replacement() {
    let (_tmp, root) = test_profile_dir("shutdown-attach-pin");
    let counter_b = Arc::new(AtomicUsize::new(0));
    let svc_a = start_service_with_metrics(&root, ListenerMetrics::default())
        .await
        .expect("start A");
    register_default_grants(&svc_a);
    let client = ApiClient::connect(&root).await.expect("connect");

    let pin = client.pin_shutdown_transport();
    let _handle =
        apollo_client::process::open_process_for_shutdown(pin.pid).expect("open A pid handle");

    shutdown_with_deadline(svc_a).await;
    let svc_b = start_service_with_metrics(
        &root,
        ListenerMetrics {
            fixture_hooks: FixtureHooks {
                post_shutdown_counter: Some(Arc::clone(&counter_b)),
                ..FixtureHooks::default()
            },
            ..ListenerMetrics::default()
        },
    )
    .await
    .expect("start B");
    client.status().await.expect("rediscover B");
    assert_ne!(client.discovery().instance_id, pin.instance_id);

    let err = client
        .shutdown_on_pinned_transport(&pin)
        .await
        .expect_err("stale attachment must fail before POST");
    assert_eq!(err.code(), "instance_mismatch");
    assert_eq!(
        counter_b.load(Ordering::SeqCst),
        0,
        "replacement runner must observe zero shutdown POSTs"
    );

    shutdown_with_deadline(svc_b).await;
}
