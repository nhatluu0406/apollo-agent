use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use apollo_client::profile;
use apollo_client::ApiClient;
use apollo_core::wire::{Discovery, Submit};
use apollo_service::api::{FixtureHooks, MutationFaultControl, MutationFaultKind};
use apollo_service::bootstrap::{start_service_with_metrics, ListenerMetrics, RunningService};
use rusqlite::Connection;
use tempfile::tempdir;

async fn shutdown_with_deadline(service: RunningService) {
    tokio::time::timeout(Duration::from_secs(10), service.shutdown())
        .await
        .expect("service shutdown timed out")
        .expect("service shutdown failed");
}

async fn stable_counter(counter: &AtomicUsize) -> usize {
    let mut prev = counter.load(Ordering::SeqCst);
    for _ in 0..10 {
        tokio::time::sleep(Duration::from_millis(25)).await;
        let cur = counter.load(Ordering::SeqCst);
        if cur == prev {
            return cur;
        }
        prev = cur;
    }
    prev
}

fn write_discovery(root: &Path, disc: &Discovery) {
    let bytes = serde_json::to_vec_pretty(disc).unwrap();
    let path = root.join("runtime").join("endpoint.json");
    #[cfg(windows)]
    apollo_client::profile::win::write_protected_file(&path, &bytes).unwrap();
    #[cfg(not(windows))]
    std::fs::write(&path, &bytes).unwrap();
}

fn task_count(root: &Path) -> i64 {
    let conn = Connection::open(root.join("state.sqlite")).expect("open sqlite");
    conn.query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))
        .unwrap()
}

fn sample_submit() -> Submit {
    Submit {
        project_id: "policies".into(),
        goal: "Matrix row 10 mutation compare".into(),
        source_ids: vec!["policy-old".into()],
    }
}

/// Matrix 10 (C2.1c) — In-flight mutation transport loss + failed rediscovery:
/// reports `transport_interrupted`, performs at most one rediscovery attempt,
/// and never automatically resends the mutation.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn in_flight_mutation_loss_failed_rediscovery_zero_resends() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("m10-failed-redisc");

    let post_counter = Arc::new(AtomicUsize::new(0));
    let fault = Arc::new(MutationFaultControl::new(
        MutationFaultKind::DropBeforeAdmit,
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
    client.status().await.expect("warm status");

    // Remove discovery so the bounded rediscovery attempt fails.
    apollo_service::discovery::remove(&root).expect("remove discovery");

    let err = client
        .submit_task("core.m10.fail:001", &sample_submit())
        .await
        .expect_err("in-flight drop must return transport_interrupted");
    assert_eq!(err.code(), "transport_interrupted");
    assert_eq!(
        client.rediscovery_attempts(),
        1,
        "exactly one rediscovery attempt allowed"
    );
    assert_eq!(
        post_counter.load(Ordering::SeqCst),
        1,
        "service must see only the original in-flight mutation, zero automatic resends"
    );
    assert_eq!(task_count(&root), 0);

    // A second attempt after failed rediscovery must not trigger another rediscovery.
    fault.arm();
    let err2 = client
        .submit_task("core.m10.fail:001", &sample_submit())
        .await
        .expect_err("second call must remain interrupted");
    assert_eq!(err2.code(), "transport_interrupted");
    assert_eq!(
        client.rediscovery_attempts(),
        1,
        "must not attempt rediscovery more than once"
    );

    shutdown_with_deadline(service).await;
}

/// Matrix 10 (C2.1c) — In-flight mutation transport loss + discovery pointing at a different profile:
/// reports `transport_interrupted`, performs at most one rediscovery attempt,
/// zero automatic resends, and zero TCP/HTTP requests to the different profile.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn in_flight_mutation_loss_other_profile_zero_requests_to_b() {
    let dir = tempdir().unwrap();
    let root_a = dir.path().join("m10-profile-a");
    let root_b = dir.path().join("m10-profile-b");

    let b_accepts = Arc::new(AtomicUsize::new(0));
    let b_status = Arc::new(AtomicUsize::new(0));
    let b_posts = Arc::new(AtomicUsize::new(0));
    let svc_b = start_service_with_metrics(
        &root_b,
        ListenerMetrics {
            tcp_accept_counter: Some(Arc::clone(&b_accepts)),
            fixture_hooks: FixtureHooks {
                status_request_counter: Some(Arc::clone(&b_status)),
                post_tasks_counter: Some(Arc::clone(&b_posts)),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .await
    .expect("start service B");
    let disc_b = profile::read_discovery(&root_b).expect("disc B");
    let b_baseline_accepts = stable_counter(&b_accepts).await;

    let a_posts = Arc::new(AtomicUsize::new(0));
    let a_fault = Arc::new(MutationFaultControl::new(
        MutationFaultKind::DropBeforeAdmit,
    ));
    let svc_a = start_service_with_metrics(
        &root_a,
        ListenerMetrics {
            fixture_hooks: FixtureHooks {
                post_tasks_counter: Some(Arc::clone(&a_posts)),
                mutation_fault: Some(Arc::clone(&a_fault)),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .await
    .expect("start service A");
    svc_a.store.register_fixture_project("policies").unwrap();
    svc_a
        .store
        .register_fixture_source("policies", "policy-old", None)
        .unwrap();

    let client_a = ApiClient::connect(&root_a).await.expect("connect A");
    assert_ne!(client_a.discovery().profile_id, disc_b.profile_id);
    client_a.status().await.expect("warm status A");

    // Substitute profile B's live discovery record into profile A's runtime directory.
    write_discovery(&root_a, &disc_b);

    let err = client_a
        .submit_task("core.m10.other:001", &sample_submit())
        .await
        .expect_err(
            "in-flight drop with foreign profile discovery must return transport_interrupted",
        );
    assert_eq!(err.code(), "transport_interrupted");
    assert_eq!(client_a.rediscovery_attempts(), 1);
    assert_eq!(
        a_posts.load(Ordering::SeqCst),
        1,
        "profile A must see zero automatic resends"
    );
    assert_eq!(
        stable_counter(&b_accepts).await,
        b_baseline_accepts,
        "profile B listener must receive zero TCP accepts"
    );
    assert_eq!(
        b_status.load(Ordering::SeqCst),
        0,
        "profile B must receive zero status requests"
    );
    assert_eq!(
        b_posts.load(Ordering::SeqCst),
        0,
        "profile B must receive zero mutation requests"
    );

    // Profile B remains healthy for its own client.
    let status_b = ApiClient::connect(&root_b)
        .await
        .expect("connect B")
        .status()
        .await
        .expect("status B");
    assert_eq!(status_b.data.profile_id, disc_b.profile_id);

    shutdown_with_deadline(svc_a).await;
    shutdown_with_deadline(svc_b).await;
}

/// Matrix 10 (C2.1c) — In-flight mutation transport loss + valid same-profile rediscovery:
/// even when same-profile rediscovery succeeds, the original operation reports
/// `transport_interrupted` and is never automatically resent.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn in_flight_mutation_loss_valid_same_profile_rediscovery_never_resends() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("m10-same-profile");

    // Subcase A: in-flight drop after commit while same-profile service remains discoverable.
    let status_counter = Arc::new(AtomicUsize::new(0));
    let post_counter = Arc::new(AtomicUsize::new(0));
    let fault = Arc::new(MutationFaultControl::new(
        MutationFaultKind::DropAfterCommit,
    ));
    let svc1 = start_service_with_metrics(
        &root,
        ListenerMetrics {
            fixture_hooks: FixtureHooks {
                status_request_counter: Some(Arc::clone(&status_counter)),
                post_tasks_counter: Some(Arc::clone(&post_counter)),
                mutation_fault: Some(Arc::clone(&fault)),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .await
    .expect("start svc1");

    svc1.store.register_fixture_project("policies").unwrap();
    svc1.store
        .register_fixture_source("policies", "policy-old", None)
        .unwrap();

    let client = ApiClient::connect(&root).await.expect("connect svc1");
    assert_eq!(status_counter.load(Ordering::SeqCst), 1);

    let err = client
        .submit_task("core.m10.same:001", &sample_submit())
        .await
        .expect_err("must still report transport_interrupted after valid rediscovery");
    assert_eq!(err.code(), "transport_interrupted");
    assert_eq!(client.rediscovery_attempts(), 1);
    assert_eq!(
        status_counter.load(Ordering::SeqCst),
        2,
        "same-profile rediscovery must have completed bootstrap status"
    );
    assert_eq!(
        post_counter.load(Ordering::SeqCst),
        1,
        "original mutation must never be automatically resent after rediscovery"
    );

    // Explicit caller replay now succeeds and returns the original committed admission.
    let replay = client
        .submit_task("core.m10.same:001", &sample_submit())
        .await
        .expect("explicit replay");
    assert!(replay.data.replayed);
    assert_eq!(post_counter.load(Ordering::SeqCst), 2);
    assert_eq!(task_count(&root), 1);

    // Subcase B: service restarts with a new instance_id on the same profile.
    // Client's next mutation hits the dead port, rediscovers svc2 cleanly,
    // still returns transport_interrupted, and sends zero POST /v1/tasks to svc2.
    shutdown_with_deadline(svc1).await;

    let svc2_status = Arc::new(AtomicUsize::new(0));
    let svc2_posts = Arc::new(AtomicUsize::new(0));
    let svc2 = start_service_with_metrics(
        &root,
        ListenerMetrics {
            fixture_hooks: FixtureHooks {
                status_request_counter: Some(Arc::clone(&svc2_status)),
                post_tasks_counter: Some(Arc::clone(&svc2_posts)),
                mutation_fault: None,
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .await
    .expect("start svc2");

    let err_restart = client
        .submit_task("core.m10.restart:001", &sample_submit())
        .await
        .expect_err("must report transport_interrupted after restart rediscovery");
    assert_eq!(err_restart.code(), "transport_interrupted");
    assert_eq!(client.rediscovery_attempts(), 2);
    assert_eq!(client.discovery().instance_id, svc2.instance_id);
    assert_eq!(
        svc2_status.load(Ordering::SeqCst),
        1,
        "rediscovery attached to svc2 via read-only status"
    );
    assert_eq!(
        svc2_posts.load(Ordering::SeqCst),
        0,
        "svc2 must receive zero automatic mutation resends"
    );
    assert_eq!(task_count(&root), 1);

    // Explicit caller submission on the reattached client now succeeds on svc2.
    let admitted = client
        .submit_task("core.m10.restart:001", &sample_submit())
        .await
        .expect("explicit submit on reattached client");
    assert!(!admitted.data.replayed);
    assert_eq!(svc2_posts.load(Ordering::SeqCst), 1);
    assert_eq!(task_count(&root), 2);

    shutdown_with_deadline(svc2).await;
}
