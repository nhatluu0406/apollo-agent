#![cfg(windows)]

//! Repeatable C1 process-level checks (matrix rows 1 and 8b).

use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::{Duration, Instant};

use apollo_client::connect::ApiClient;
use apollo_client::profile;
use apollo_service::bootstrap::start_service;
use tempfile::tempdir;

fn apollo_exe() -> &'static str {
    env!("CARGO_BIN_EXE_apollo-runner")
}

fn wait_for_discovery(root: &std::path::Path, timeout: Duration) {
    let path = root.join("runtime").join("endpoint.json");
    let start = Instant::now();
    while start.elapsed() < timeout {
        if path.exists() && profile::read_discovery(root).is_ok() {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
    panic!("discovery not published within {:?}", timeout);
}

struct ServeChild(Child);

impl Drop for ServeChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn matrix_1_concurrent_first_start_two_cli_processes() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("fresh-two-start");
    let barrier = Arc::new(Barrier::new(3));
    let starters = [(); 2].map(|()| {
        let root = root.clone();
        let barrier = Arc::clone(&barrier);
        thread::spawn(move || {
            barrier.wait();
            ServeChild(
                Command::new(apollo_exe())
                    .args(["serve", "--data-dir"])
                    .arg(root)
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .spawn()
                    .expect("spawn serve candidate"),
            )
        })
    });

    barrier.wait();
    let mut children = starters.map(|starter| starter.join().expect("start serve"));
    let deadline = Instant::now() + Duration::from_secs(5);
    let loser = 'poll: loop {
        for (index, child) in children.iter_mut().enumerate() {
            if let Some(status) = child.0.try_wait().expect("serve process status") {
                let mut stderr = String::new();
                child
                    .0
                    .stderr
                    .take()
                    .unwrap()
                    .read_to_string(&mut stderr)
                    .unwrap();
                assert_eq!(status.code(), Some(3), "serve stderr: {stderr}");
                assert_eq!(
                    stderr.trim(),
                    "profile_locked: Another Apollo runner already uses this data folder."
                );
                break 'poll index;
            }
        }
        assert!(Instant::now() < deadline, "neither serve process exited");
        thread::sleep(Duration::from_millis(20));
    };
    wait_for_discovery(&root, Duration::from_secs(5));
    assert!(children[1 - loser].0.try_wait().unwrap().is_none());
    assert!(root.join("profile.json").exists());
    assert!(root.join("state.sqlite").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_8b_crash_restart_rejects_old_bearer() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("crash-bearer");
    let apollo = apollo_exe();

    let mut child = std::process::Command::new(apollo)
        .args(["serve", "--data-dir"])
        .arg(&root)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn serve");

    wait_for_discovery(&root, Duration::from_secs(10));
    let old_disc = profile::read_discovery(&root).expect("discovery");
    let old_bearer = old_disc.bearer_token.clone();
    let profile_id = old_disc.profile_id;

    let _ = child.kill();
    let _ = child.wait();

    tokio::time::sleep(Duration::from_millis(300)).await;

    let service = start_service(&root).await.expect("restart after crash");
    assert_eq!(service.profile_id, profile_id);
    assert_ne!(service.bearer_token, old_bearer);

    let new_disc = profile::read_discovery(&root).expect("new discovery");
    let err = raw_status_with_bearer(&new_disc, &old_bearer)
        .await
        .expect_err("old bearer must fail");
    assert_eq!(err.code(), "invalid_credential");

    let client = ApiClient::connect(&root).await.expect("new client");
    client.status().await.expect("status with new bearer");

    let cli_out = Command::new(apollo)
        .args(["status", "--data-dir"])
        .arg(&root)
        .output()
        .expect("cli status after crash restart");
    assert!(
        cli_out.status.success(),
        "cli status stderr={}",
        String::from_utf8_lossy(&cli_out.stderr)
    );
    let cli_json: serde_json::Value =
        serde_json::from_slice(&cli_out.stdout).expect("cli status json");
    assert_eq!(cli_json["data"]["profile_id"], profile_id.to_string());
    assert_eq!(
        cli_json["data"]["instance_id"],
        service.instance_id.to_string()
    );

    service.shutdown().await.expect("shutdown");
}

async fn raw_status_with_bearer(
    disc: &apollo_core::wire::Discovery,
    bearer: &str,
) -> Result<(), apollo_client::ClientError> {
    use reqwest::header::{AUTHORIZATION, HOST};

    profile::validate_discovery_tuple(disc)?;
    let tls = build_test_tls(&disc.tls_ca_cert_pem)?;
    let client = reqwest::Client::builder()
        .use_preconfigured_tls(tls)
        .https_only(true)
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(apollo_client::ClientError::from)?;

    let url = format!("https://{}:{}/v1/status", disc.host, disc.port);
    let host = format!("{}:{}", disc.host, disc.port);
    let resp = client
        .get(url)
        .header(HOST, host)
        .header(AUTHORIZATION, format!("Bearer {bearer}"))
        .header("X-Apollo-Instance-Id", disc.instance_id.to_string())
        .header("X-Apollo-Protocol-Version", "1.0")
        .send()
        .await
        .map_err(apollo_client::ClientError::from)?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if status.is_success() {
        return Ok(());
    }
    Err(apollo_client::ClientError::parse_api_body(&text))
}

fn build_test_tls(ca_pem: &str) -> Result<rustls::ClientConfig, apollo_client::ClientError> {
    use rustls::client::Resumption;
    apollo_client::crypto::ensure_rustls_provider();
    let mut roots = rustls::RootCertStore::empty();
    let mut reader = std::io::Cursor::new(ca_pem.as_bytes());
    for cert in rustls_pemfile::certs(&mut reader) {
        roots
            .add(cert.map_err(|e| {
                apollo_client::ClientError::api("invalid_credential", e.to_string())
            })?)
            .map_err(|e| apollo_client::ClientError::api("invalid_credential", e.to_string()))?;
    }
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let mut config = rustls::ClientConfig::builder_with_provider(provider.into())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| apollo_client::ClientError::api("transport_interrupted", e.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.enable_early_data = false;
    config.resumption = Resumption::disabled();
    Ok(config)
}

struct RoguePeer {
    tcp_accepted: Arc<AtomicUsize>,
    http_bytes: Arc<AtomicUsize>,
}

fn spawn_rogue_tls_listener(port: u16) -> (RoguePeer, tokio::task::JoinHandle<()>) {
    use std::net::Ipv4Addr;
    use std::sync::Arc;
    use tokio::net::TcpListener;
    use tokio_rustls::TlsAcceptor;

    let tcp_accepted = Arc::new(AtomicUsize::new(0));
    let http_bytes = Arc::new(AtomicUsize::new(0));
    let tcp_count = Arc::clone(&tcp_accepted);
    let http_total = Arc::clone(&http_bytes);
    use tokio::io::AsyncReadExt;
    let handle = tokio::spawn(async move {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
            .await
            .expect("rogue bind");
        if let Ok((tcp, _)) = listener.accept().await {
            tcp_count.fetch_add(1, Ordering::SeqCst);
            let params = rcgen::CertificateParams::new(vec!["127.0.0.1".into()]).unwrap();
            let key = rcgen::KeyPair::generate().unwrap();
            let cert = params.self_signed(&key).unwrap();
            let key_der = rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into());
            let cert_der = rustls::pki_types::CertificateDer::from(cert.der().to_vec());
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
            if let Ok(mut tls) = acceptor.accept(tcp).await {
                let mut buf = [0u8; 512];
                if let Ok(n) = tls.read(&mut buf).await {
                    http_total.fetch_add(n, Ordering::SeqCst);
                }
            }
        }
    });
    (
        RoguePeer {
            tcp_accepted,
            http_bytes,
        },
        handle,
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_5_stale_port_rogue_tls_rejects_client() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("stale");
    let apollo = apollo_exe();
    let mut child = Command::new(apollo)
        .args(["serve", "--data-dir"])
        .arg(&root)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("serve");
    wait_for_discovery(&root, Duration::from_secs(10));
    let stale = profile::read_discovery(&root).expect("disc");
    let port = stale.port;
    let _ = child.kill();
    let _ = child.wait();
    tokio::time::sleep(Duration::from_millis(300)).await;

    let (peer, rogue) = spawn_rogue_tls_listener(port);

    let err = ApiClient::connect(&root)
        .await
        .err()
        .expect("tls to rogue must fail");
    assert!(
        err.code() == "transport_interrupted" || err.code() == "invalid_credential",
        "code={}",
        err.code()
    );
    let _ = rogue.await;
    assert_eq!(peer.tcp_accepted.load(Ordering::SeqCst), 1);
    assert_eq!(peer.http_bytes.load(Ordering::SeqCst), 0, "zero HTTP bytes");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_6a_warm_pool_rebound_rogue_tls_zero_http() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("warm-pool");
    let apollo = apollo_exe();
    let mut child = Command::new(apollo)
        .args(["serve", "--data-dir"])
        .arg(&root)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn serve");
    wait_for_discovery(&root, Duration::from_secs(10));
    let client = ApiClient::connect(&root).await.expect("connect");
    client.status().await.expect("warm status");
    client.status().await.expect("warm pooled status");
    let port = profile::read_discovery(&root).expect("disc").port;
    let _ = child.kill();
    let _ = child.wait();
    tokio::time::sleep(Duration::from_millis(300)).await;

    let (peer, rogue) = spawn_rogue_tls_listener(port);
    let err = client.status().await.expect_err("rogue rebound must fail");
    assert!(
        err.code() == "transport_interrupted"
            || err.code() == "invalid_credential"
            || err.code() == "instance_mismatch",
        "code={}",
        err.code()
    );
    let _ = rogue.await;
    assert_eq!(peer.tcp_accepted.load(Ordering::SeqCst), 1);
    assert_eq!(peer.http_bytes.load(Ordering::SeqCst), 0, "zero HTTP bytes");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_10_rediscovery_profile_mismatch_and_single_attempt() {
    use uuid::Uuid;

    let dir = tempdir().unwrap();
    let root = dir.path().join("redisc-limits");
    let apollo = apollo_exe();
    let mut child = Command::new(apollo)
        .args(["serve", "--data-dir"])
        .arg(&root)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn serve");
    wait_for_discovery(&root, Duration::from_secs(10));
    let client = ApiClient::connect(&root).await.expect("connect");
    client.status().await.expect("warm status");
    let expected_profile = client.discovery().profile_id;

    let mut tampered = profile::read_discovery(&root).expect("discovery");
    tampered.profile_id = Uuid::new_v4();
    assert_ne!(tampered.profile_id, expected_profile);
    let bytes = serde_json::to_vec_pretty(&tampered).expect("serialize");
    apollo_client::profile::win::write_protected_file(
        &root.join("runtime").join("endpoint.json"),
        &bytes,
    )
    .expect("rewrite tampered discovery under protected acl");
    let tamper_read =
        profile::read_discovery(&root).expect_err("tampered discovery must fail closed");
    assert_eq!(tamper_read.code(), "profile_mismatch");

    let _ = child.kill();
    let _ = child.wait();
    tokio::time::sleep(Duration::from_millis(200)).await;

    let err = client
        .status()
        .await
        .expect_err("profile mismatch on rediscovery");
    assert_eq!(err.code(), "profile_mismatch");
    let err2 = client.status().await.expect_err("second failure");
    assert_eq!(
        err2.code(),
        "transport_interrupted",
        "second call must not rediscover again"
    );
}

#[test]
fn inaccessible_explicit_root_typed_failure_no_partial_writes() {
    let dir = tempdir().unwrap();
    let blocker = dir.path().join("not-a-dir");
    std::fs::write(&blocker, b"x").unwrap();
    let bad = blocker.join("child-data");
    let apollo = apollo_exe();
    for path in [&blocker, &bad] {
        for subcommand in ["serve", "status"] {
            let out = Command::new(apollo)
                .args([subcommand, "--data-dir"])
                .arg(path)
                .output()
                .expect("cli");
            assert_eq!(out.status.code(), Some(3), "cmd {subcommand}: {out:?}");
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(
                err.starts_with("profile_acl_unsafe:"),
                "cmd {subcommand}: {err}"
            );
            if subcommand == "serve" {
                let body: serde_json::Value =
                    serde_json::from_slice(&out.stdout).expect("serve stdout envelope");
                assert_eq!(body["error"]["code"], "profile_acl_unsafe");
            } else {
                assert!(out.stdout.is_empty(), "cmd {subcommand}: {out:?}");
            }
        }
    }
    assert_eq!(std::fs::read(&blocker).unwrap(), b"x");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    assert!(
        !bad.exists(),
        "inaccessible root must not create partial profile tree"
    );
}

#[test]
fn portable_release_bundle_other_cwd_smoke() {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let release = manifest
        .join("..")
        .join("..")
        .join("target")
        .join("release")
        .join("apollo-runner.exe");
    assert!(
        release.is_file(),
        "release binary missing; run cargo build --release -p apollo-cli"
    );

    let bundle = tempfile::tempdir().unwrap();
    let data = bundle.path().join("data");
    std::fs::copy(&release, bundle.path().join("apollo-runner.exe")).unwrap();
    let exe = std::fs::canonicalize(bundle.path().join("apollo-runner.exe")).unwrap();

    let mut child = Command::new(&exe)
        .current_dir(std::env::temp_dir())
        .args(["serve", "--data-dir"])
        .arg(&data)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("serve release from other cwd");
    wait_for_discovery(&data, Duration::from_secs(30));
    let data = std::fs::canonicalize(&data).unwrap();

    let out = Command::new(&exe)
        .current_dir(std::env::temp_dir())
        .args(["status", "--data-dir"])
        .arg(&data)
        .output()
        .expect("status release from other cwd");
    assert!(
        out.status.success(),
        "status stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(data.join("profile.json").exists());
    assert!(data.join("runtime").join("endpoint.json").exists());

    let _ = child.kill();
    let _ = child.wait();
}

#[tokio::test]
async fn portable_smoke_other_cwd_serve_status() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("portable-data");
    let apollo = apollo_exe();

    let mut child = Command::new(apollo)
        .current_dir(std::env::temp_dir())
        .args(["serve", "--data-dir"])
        .arg(&root)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("serve from other cwd");

    wait_for_discovery(&root, Duration::from_secs(10));

    let out = Command::new(apollo)
        .current_dir(std::env::temp_dir())
        .args(["status", "--data-dir"])
        .arg(&root)
        .output()
        .expect("status from other cwd");
    assert!(
        out.status.success(),
        "status stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );

    let _ = child.kill();
    let _ = child.wait();
}
