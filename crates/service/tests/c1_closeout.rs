#![cfg(windows)]

//! Residual C1 matrix rows 7, 9, and 10 (automated closeout, including row 10 rediscovery).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use apollo_client::connect::ApiClient;
use apollo_client::profile;
use apollo_core::protocol::{Range, Version};
use apollo_core::wire::{Discovery, ServiceState, Status};
use apollo_service::bootstrap::{
    start_service, start_service_with_metrics, ListenerMetrics, RunningService,
};
use apollo_service::discovery;
use tempfile::tempdir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

const SHUTDOWN_DEADLINE: Duration = Duration::from_secs(5);

async fn shutdown_with_deadline(service: RunningService) {
    tokio::time::timeout(SHUTDOWN_DEADLINE, service.shutdown())
        .await
        .expect("shutdown deadline")
        .expect("shutdown ok");
}

async fn prepared_root(name: &str) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempdir().unwrap();
    let root = dir.path().join(name);
    let service = start_service(&root).await.unwrap();
    shutdown_with_deadline(service).await;
    (dir, root)
}

fn write_discovery(root: &std::path::Path, disc: &Discovery) {
    let bytes = serde_json::to_vec_pretty(disc).unwrap();
    profile::win::write_protected_file(&root.join("runtime").join("endpoint.json"), &bytes)
        .expect("protected discovery write");
}

/// Waits until the accept counter is stable (readiness probe accepts race ahead of callers).
async fn stable_tcp_accept_count(counter: &AtomicUsize) -> usize {
    use std::time::{Duration, Instant};

    let deadline = Instant::now() + Duration::from_millis(750);
    let mut last = counter.load(Ordering::SeqCst);
    let mut stable_ticks = 0u32;
    while Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
        let cur = counter.load(Ordering::SeqCst);
        if cur == last {
            stable_ticks += 1;
            if stable_ticks >= 3 {
                return cur;
            }
        } else {
            last = cur;
            stable_ticks = 0;
        }
    }
    counter.load(Ordering::SeqCst)
}

/// Matrix 7 — same-major disjoint-minor bootstrap rejected (client fixture).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_7_client_same_major_disjoint_minor_rejected() {
    use std::net::Ipv4Addr;
    use std::sync::Arc;
    use tokio::net::TcpListener;
    use tokio_rustls::TlsAcceptor;

    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("mock bind");
    let mock_port = listener.local_addr().unwrap().port();
    let (_dir, root) = prepared_root("proto-disjoint-minor").await;
    let stored: apollo_service::profile::ProfileDocument =
        serde_json::from_slice(&std::fs::read(root.join("profile.json")).expect("profile.json"))
            .expect("parse profile.json");
    let profile_id = stored.profile_id;
    let instance_id = Uuid::new_v4();
    let params = rcgen::CertificateParams::new(vec!["127.0.0.1".into()]).unwrap();
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = params.self_signed(&key).unwrap();
    let key_der = rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into());
    let cert_der = rustls::pki_types::CertificateDer::from(cert.der().to_vec());
    let ca_pem = cert.pem();
    apollo_client::crypto::ensure_rustls_provider();
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let cfg = rustls::ServerConfig::builder_with_provider(provider.into())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert_der], key_der)
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(cfg));
    let status = Status {
        profile_id,
        instance_id,
        service_version: "test".into(),
        protocol_range: Range {
            major: 1,
            min_minor: 2,
            max_minor: 3,
        },
        schema_version: 1,
        started_at: chrono::Utc::now().to_rfc3339(),
        state: ServiceState::Ready,
        extra: Default::default(),
    };
    let status_json =
        serde_json::to_string(&apollo_core::wire::DataEnvelope { data: status }).unwrap();
    let server = tokio::spawn(async move {
        if let Ok((tcp, _)) = listener.accept().await {
            if let Ok(mut tls) = acceptor.accept(tcp).await {
                let mut buf = [0u8; 2048];
                let _ = tls.read(&mut buf).await;
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                    status_json.len(),
                    status_json
                );
                let _ = tls.write_all(response.as_bytes()).await;
            }
        }
    });

    let disc = Discovery {
        discovery_version: 1,
        scheme: "https".into(),
        host: "127.0.0.1".into(),
        port: mock_port,
        profile_id,
        instance_id,
        tls_ca_cert_pem: ca_pem,
        bearer_token: "fixture-bearer".into(),
        protocol_version: Version { major: 1, minor: 0 },
        started_at: chrono::Utc::now().to_rfc3339(),
        pid: std::process::id(),
    };
    write_discovery(&root, &disc);
    let err = match ApiClient::connect(&root).await {
        Err(e) => e,
        Ok(_) => panic!("disjoint minor bootstrap must fail"),
    };
    assert_eq!(err.code(), "protocol_minor_unsupported");
    server.await.expect("mock server");
}

/// Matrix 9 — direct atomic discovery replace while concurrent readers run.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_9_atomic_replace_under_concurrent_readers() {
    struct ReaderPool {
        stop: Arc<AtomicBool>,
        handles: Vec<std::thread::JoinHandle<Result<(), String>>>,
    }

    impl ReaderPool {
        fn stop_and_join(mut self) -> Vec<String> {
            self.stop.store(true, Ordering::Release);
            let mut errors = Vec::new();
            for (idx, handle) in self.handles.drain(..).enumerate() {
                match handle.join() {
                    Ok(Ok(())) => {}
                    Ok(Err(err)) => errors.push(format!("reader {idx}: {err}")),
                    Err(payload) => errors.push(format!("reader {idx} panicked: {payload:?}")),
                }
            }
            errors
        }
    }

    impl Drop for ReaderPool {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            for handle in self.handles.drain(..) {
                let _ = handle.join();
            }
        }
    }

    let dir = tempdir().unwrap();
    let root = dir.path().join("atomic-readers");
    let service = start_service(&root).await.unwrap();
    let baseline = profile::read_discovery(&root).unwrap();
    let expected_profile_id = baseline.profile_id;
    let root_for_readers = root.clone();

    let stop = Arc::new(AtomicBool::new(false));
    let publishing = Arc::new(AtomicBool::new(false));
    let reads = Arc::new(AtomicUsize::new(0));
    let reads_during_publish = Arc::new(AtomicUsize::new(0));
    let reader_failed = Arc::new(AtomicBool::new(false));
    let mut handles = Vec::new();
    for _ in 0..8 {
        let root = root_for_readers.clone();
        let stop = Arc::clone(&stop);
        let publishing = Arc::clone(&publishing);
        let reads = Arc::clone(&reads);
        let reads_during_publish = Arc::clone(&reads_during_publish);
        let reader_failed = Arc::clone(&reader_failed);
        handles.push(std::thread::spawn(move || {
            while !stop.load(Ordering::Acquire) && !reader_failed.load(Ordering::Acquire) {
                let started_during_publish = publishing.load(Ordering::Acquire);
                match profile::read_discovery(&root) {
                    Ok(disc) => {
                        if disc.profile_id != expected_profile_id {
                            reader_failed.store(true, Ordering::Release);
                            return Err(format!(
                                "unexpected profile_id: got {}, expected {}",
                                disc.profile_id, expected_profile_id
                            ));
                        }
                        reads.fetch_add(1, Ordering::AcqRel);
                        if started_during_publish || publishing.load(Ordering::Acquire) {
                            reads_during_publish.fetch_add(1, Ordering::AcqRel);
                        }
                    }
                    Err(err) => {
                        reader_failed.store(true, Ordering::Release);
                        return Err(format!("production discovery read failed: {err}"));
                    }
                }
            }
            Ok(())
        }));
    }
    let pool = ReaderPool {
        stop: Arc::clone(&stop),
        handles,
    };

    let ready = std::time::Instant::now();
    let mut ready_err: Option<String> = None;
    while reads.load(Ordering::Acquire) == 0 && !reader_failed.load(Ordering::Acquire) {
        if ready.elapsed() >= Duration::from_secs(2) {
            ready_err = Some("readers never started within 2s".into());
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }

    let mut publish_err: Option<String> = None;
    if ready_err.is_none() && !reader_failed.load(Ordering::Acquire) {
        publishing.store(true, Ordering::Release);
        for seq in 0..12_u32 {
            if let Err(err) = discovery::publish(
                &root,
                baseline.profile_id,
                Uuid::new_v4(),
                baseline.port,
                &baseline.tls_ca_cert_pem,
                &format!("bearer-{seq}"),
            ) {
                publish_err = Some(format!("atomic publish {seq} failed: {err:#}"));
                break;
            }
        }
        publishing.store(false, Ordering::Release);
    }

    let reader_errors = pool.stop_and_join();
    shutdown_with_deadline(service).await;

    assert!(
        reader_errors.is_empty(),
        "production readers must not fail while endpoint exists: {reader_errors:?}"
    );
    assert!(
        ready_err.is_none(),
        "{}",
        ready_err.as_deref().unwrap_or("")
    );
    assert!(
        publish_err.is_none(),
        "{}",
        publish_err.as_deref().unwrap_or("")
    );
    assert!(
        reads.load(Ordering::Acquire) > 0,
        "concurrent readers must observe discovery"
    );
    assert!(
        reads_during_publish.load(Ordering::Acquire) > 0,
        "concurrent readers must overlap discovery publication"
    );
}

/// Matrix 9 — held production reader keeps prior bytes across replace; new open sees replaced record.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn matrix_9_held_production_reader_sees_stable_bytes_across_posix_replace() {
    use apollo_client::profile::win::{open_file_read_validate, HandleGuard};
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{ReadFile, SetFilePointerEx, FILE_BEGIN};

    fn read_prefix(handle: HANDLE, count: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(count);
        let mut chunk = vec![0u8; count];
        while out.len() < count {
            let remaining = count - out.len();
            let mut read = 0u32;
            unsafe {
                ReadFile(handle, Some(&mut chunk[..remaining]), Some(&mut read), None)
                    .expect("read prefix from held handle");
            }
            assert!(read > 0, "unexpected EOF while reading prefix");
            out.extend_from_slice(&chunk[..read as usize]);
        }
        out
    }

    fn read_to_eof(handle: HANDLE) -> Vec<u8> {
        let mut out = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let mut read = 0u32;
            unsafe {
                ReadFile(handle, Some(&mut chunk), Some(&mut read), None)
                    .expect("read remainder from held handle");
            }
            if read == 0 {
                break;
            }
            out.extend_from_slice(&chunk[..read as usize]);
        }
        out
    }

    let dir = tempdir().unwrap();
    let root = dir.path().join("posix-held");
    let service = start_service(&root).await.unwrap();
    let before = profile::read_discovery(&root).unwrap();
    let endpoint = root.join("runtime").join("endpoint.json");
    let expected_old_bytes = std::fs::read(&endpoint).expect("read baseline discovery bytes");
    let prefix_len = (expected_old_bytes.len() / 2).max(1);

    let handle = open_file_read_validate(&endpoint).expect("production open");
    let _guard = HandleGuard(handle);
    let prefix = read_prefix(handle, prefix_len);

    let new_instance = Uuid::new_v4();
    discovery::publish(
        &root,
        before.profile_id,
        new_instance,
        before.port,
        &before.tls_ca_cert_pem,
        "posix-held-bearer",
    )
    .expect("posix replace under held reader");

    let remainder = read_to_eof(handle);
    let mut combined = prefix;
    combined.extend_from_slice(&remainder);
    assert_eq!(
        combined, expected_old_bytes,
        "held handle must finish reading exact prior record bytes after POSIX replace"
    );

    unsafe {
        SetFilePointerEx(handle, 0, None, FILE_BEGIN).expect("seek held handle to offset 0");
    }
    let reread_full = read_to_eof(handle);
    assert_eq!(
        reread_full, expected_old_bytes,
        "rewound held handle must re-read exact prior record bytes after POSIX replace"
    );
    let held_disc: Discovery = serde_json::from_slice(&reread_full).expect("held json");
    assert_eq!(held_disc.bearer_token, before.bearer_token);
    assert_eq!(held_disc.instance_id, before.instance_id);
    assert_eq!(held_disc.profile_id, before.profile_id);

    let after = profile::read_discovery(&root).expect("new open after replace");
    assert_eq!(after.profile_id, before.profile_id);
    assert_eq!(after.instance_id, new_instance);
    assert_eq!(after.bearer_token, "posix-held-bearer");
    assert_eq!(after.port, before.port);
    assert_ne!(after.bearer_token, before.bearer_token);

    drop(_guard);
    shutdown_with_deadline(service).await;
}

/// Matrix 10 — substituted discovery for another live profile: reject before any HTTP.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_10_live_other_profile_listener_zero_requests() {
    let dir = tempdir().unwrap();
    let root_a = dir.path().join("profile-a");
    let root_b = dir.path().join("profile-b");

    let svc_a = start_service(&root_a).await.unwrap();
    let profile_a = svc_a.profile_id;
    shutdown_with_deadline(svc_a).await;

    let svc_b = start_service(&root_b).await.unwrap();
    let disc_b = profile::read_discovery(&root_b).unwrap();
    assert_ne!(disc_b.profile_id, profile_a);

    let substituted = Discovery {
        discovery_version: disc_b.discovery_version,
        scheme: disc_b.scheme.clone(),
        host: disc_b.host.clone(),
        port: disc_b.port,
        profile_id: disc_b.profile_id,
        instance_id: disc_b.instance_id,
        tls_ca_cert_pem: disc_b.tls_ca_cert_pem.clone(),
        bearer_token: disc_b.bearer_token.clone(),
        protocol_version: disc_b.protocol_version,
        started_at: disc_b.started_at.clone(),
        pid: disc_b.pid,
    };
    write_discovery(&root_a, &substituted);

    let err = match ApiClient::connect(&root_a).await {
        Err(e) => e,
        Ok(_) => panic!("must not connect to another profile listener"),
    };
    assert_eq!(err.code(), "profile_mismatch");

    let status_b = ApiClient::connect(&root_b)
        .await
        .expect("profile b still healthy")
        .status()
        .await
        .expect("status b");
    assert_eq!(status_b.data.profile_id, disc_b.profile_id);

    shutdown_with_deadline(svc_b).await;
}

/// Matrix 10 — warm client on profile A, transport loss, rediscovery reads a different profile;
/// live profile-B listener must see zero TCP accepts.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_10_warm_rediscovery_other_profile_zero_accepts_to_b() {
    let dir = tempdir().unwrap();
    let root_a = dir.path().join("profile-a-redisc");
    let root_b = dir.path().join("profile-b-redisc");

    let b_accepts = Arc::new(AtomicUsize::new(0));
    let svc_b = start_service_with_metrics(
        &root_b,
        ListenerMetrics {
            tcp_accept_counter: Some(Arc::clone(&b_accepts)),
            ..Default::default()
        },
    )
    .await
    .expect("profile b serve");
    let disc_b = profile::read_discovery(&root_b).expect("disc b");
    let profile_b = disc_b.profile_id;
    let b_after_b_start = stable_tcp_accept_count(&b_accepts).await;

    let svc_a = start_service(&root_a).await.expect("profile a serve");
    let client = ApiClient::connect(&root_a).await.expect("warm connect a");
    let profile_a = client.discovery().profile_id;
    assert_ne!(profile_a, profile_b);
    client.status().await.expect("warm status a");
    assert_eq!(
        b_accepts.load(Ordering::SeqCst),
        b_after_b_start,
        "warming profile A must not accept TCP on profile B"
    );

    shutdown_with_deadline(svc_a).await;
    tokio::time::sleep(Duration::from_millis(100)).await;

    let mut substituted = disc_b.clone();
    substituted.profile_id = profile_b;
    write_discovery(&root_a, &substituted);
    assert_eq!(
        profile::read_discovery(&root_a)
            .expect_err("discovery must not trust other profile id")
            .code(),
        "profile_mismatch"
    );

    let before_rediscovery = stable_tcp_accept_count(&b_accepts).await;
    let err = client
        .status()
        .await
        .expect_err("rediscovery must reject other profile");
    assert_eq!(err.code(), "profile_mismatch");
    assert_eq!(
        b_accepts.load(Ordering::SeqCst),
        before_rediscovery,
        "first rediscovery status must not connect to profile B"
    );

    let err2 = client.status().await.expect_err("single rediscovery only");
    assert_eq!(
        err2.code(),
        "transport_interrupted",
        "second call must not rediscover again"
    );
    assert_eq!(
        b_accepts.load(Ordering::SeqCst),
        before_rediscovery,
        "second status must not connect to profile B"
    );

    let before_direct_b = stable_tcp_accept_count(&b_accepts).await;
    ApiClient::connect(&root_b)
        .await
        .expect("direct connect b")
        .status()
        .await
        .expect("direct status b");
    assert!(
        b_accepts.load(Ordering::SeqCst) > before_direct_b,
        "fixture counter must observe accepts when client connects to B"
    );

    shutdown_with_deadline(svc_b).await;
}
