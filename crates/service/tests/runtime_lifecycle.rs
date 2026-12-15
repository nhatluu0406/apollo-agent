#![cfg(windows)]

use std::time::Duration;

use apollo_client::connect::ApiClient;
use apollo_core::wire::ServiceState;
use apollo_service::bootstrap::{start_service, RunningService};
use tempfile::tempdir;

const SHUTDOWN_DEADLINE: Duration = Duration::from_secs(5);

async fn shutdown_with_deadline(service: RunningService) {
    tokio::time::timeout(SHUTDOWN_DEADLINE, service.shutdown())
        .await
        .expect("service shutdown exceeded deadline")
        .expect("service shutdown failed");
}

fn profile_root(dir: &tempfile::TempDir, name: &str) -> std::path::PathBuf {
    dir.path().join(name)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn listener_accepts_tcp() {
    let dir = tempdir().unwrap();
    let root = profile_root(&dir, "tcp");
    let service = start_service(&root).await.unwrap();
    let _ = read_disc(&root);
    let connected = tokio::time::timeout(
        Duration::from_secs(2),
        tokio::net::TcpStream::connect(("127.0.0.1", service.port)),
    )
    .await
    .expect("timeout")
    .expect("connect");
    drop(connected);
    shutdown_with_deadline(service).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tls_handshake_completes() {
    use std::net::Ipv4Addr;
    use std::sync::Arc;

    use rustls::pki_types::ServerName;
    use rustls::RootCertStore;
    use tokio_rustls::rustls::ClientConfig;
    use tokio_rustls::TlsConnector;

    apollo_client::crypto::ensure_rustls_provider();
    let dir = tempdir().unwrap();
    let root = profile_root(&dir, "tls");
    let service = start_service(&root).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(service.is_serve_alive());
    let disc = read_disc(&root);
    let mut roots = RootCertStore::empty();
    let mut reader = std::io::Cursor::new(disc.tls_ca_cert_pem.as_bytes());
    for cert in rustls_pemfile::certs(&mut reader) {
        roots.add(cert.unwrap()).unwrap();
    }
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let config = ClientConfig::builder_with_provider(provider.into())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let connector = TlsConnector::from(Arc::new(config));
    let tcp = tokio::time::timeout(
        Duration::from_secs(3),
        tokio::net::TcpStream::connect(("127.0.0.1", service.port)),
    )
    .await
    .expect("tcp timeout")
    .unwrap();
    let name = ServerName::IpAddress(rustls::pki_types::IpAddr::from(Ipv4Addr::LOCALHOST));
    let tls = tokio::time::timeout(Duration::from_secs(3), connector.connect(name, tcp))
        .await
        .expect("tls timeout")
        .unwrap();
    // Keep the live TLS connection open across shutdown.
    shutdown_with_deadline(service).await;
    assert!(!root.join("runtime").join("endpoint.json").exists());
    drop(tls);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn clean_start_status_shutdown_reopen() {
    let dir = tempdir().unwrap();
    let root = profile_root(&dir, "profile-a");
    let service = start_service(&root).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let profile_id = service.profile_id;
    let first_instance = service.instance_id;
    let old_bearer = service.bearer_token.clone();
    let client = tokio::time::timeout(Duration::from_secs(20), ApiClient::connect(&root))
        .await
        .expect("connect timeout")
        .unwrap();
    let status = tokio::time::timeout(Duration::from_secs(5), client.status())
        .await
        .expect("status timeout")
        .expect("status request");
    assert_eq!(status.data.profile_id, profile_id);
    assert_eq!(status.data.state, ServiceState::Ready);
    let caps = client
        .capabilities(client.negotiated_version())
        .await
        .expect("capabilities");
    assert!(caps.data.features.contains_key("status"));
    // Keep the live HTTP keep-alive client open across shutdown.
    shutdown_with_deadline(service).await;
    assert!(!root.join("runtime").join("endpoint.json").exists());
    drop(client);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let service2 = start_service(&root).await.unwrap();
    assert_eq!(service2.profile_id, profile_id);
    assert_ne!(service2.instance_id, first_instance);
    let client2 = ApiClient::connect(&root).await.unwrap();
    assert_ne!(client2.discovery().bearer_token, old_bearer);
    shutdown_with_deadline(service2).await;
    assert!(!root.join("runtime").join("endpoint.json").exists());
    drop(client2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shutdown_unblocks_stalled_pre_tls_and_mid_request_sockets() {
    use std::net::Ipv4Addr;
    use std::sync::Arc;

    use rustls::pki_types::ServerName;
    use rustls::RootCertStore;
    use tokio::io::AsyncWriteExt;
    use tokio_rustls::rustls::ClientConfig;
    use tokio_rustls::TlsConnector;

    apollo_client::crypto::ensure_rustls_provider();
    let dir = tempdir().unwrap();
    let root = profile_root(&dir, "stalled");
    let service = start_service(&root).await.unwrap();
    let profile_id = service.profile_id;
    let disc = read_disc(&root);

    // 1. Socket stalled before TLS ClientHello.
    let stalled_tcp = tokio::time::timeout(
        Duration::from_secs(3),
        tokio::net::TcpStream::connect(("127.0.0.1", service.port)),
    )
    .await
    .expect("tcp timeout")
    .unwrap();

    // 2. Socket stalled mid-HTTP request after TLS completes.
    let mut roots = RootCertStore::empty();
    let mut reader = std::io::Cursor::new(disc.tls_ca_cert_pem.as_bytes());
    for cert in rustls_pemfile::certs(&mut reader) {
        roots.add(cert.unwrap()).unwrap();
    }
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let config = ClientConfig::builder_with_provider(provider.into())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let connector = TlsConnector::from(Arc::new(config));
    let tcp_for_tls = tokio::time::timeout(
        Duration::from_secs(3),
        tokio::net::TcpStream::connect(("127.0.0.1", service.port)),
    )
    .await
    .expect("tcp2 timeout")
    .unwrap();
    let name = ServerName::IpAddress(rustls::pki_types::IpAddr::from(Ipv4Addr::LOCALHOST));
    let mut stalled_http =
        tokio::time::timeout(Duration::from_secs(3), connector.connect(name, tcp_for_tls))
            .await
            .expect("tls timeout")
            .unwrap();
    stalled_http
        .write_all(b"GET /v1/status HTTP/1.1\r\nHost: 127.0.0.1\r\n")
        .await
        .unwrap();
    stalled_http.flush().await.unwrap();

    // Both sockets remain open across shutdown; bounded drain must finish,
    // remove discovery, and release the profile lock for reopen.
    shutdown_with_deadline(service).await;
    assert!(!root.join("runtime").join("endpoint.json").exists());
    drop(stalled_tcp);
    drop(stalled_http);

    let service2 = start_service(&root).await.unwrap();
    assert_eq!(service2.profile_id, profile_id);
    shutdown_with_deadline(service2).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_second_owner_profile_locked() {
    let dir = tempdir().unwrap();
    let root = profile_root(&dir, "race");
    let service = start_service(&root).await.unwrap();
    let second = start_service(&root).await;
    let err = second.err().expect("expected profile_locked");
    assert!(err.to_string().contains("profile_locked"));
    shutdown_with_deadline(service).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn acl_drift_rejected() {
    let dir = tempdir().unwrap();
    let root = profile_root(&dir, "acl");
    let service = start_service(&root).await.unwrap();
    shutdown_with_deadline(service).await;
    let status = std::process::Command::new("icacls")
        .arg(&root)
        .args(["/grant", "Users:(OI)(CI)M"])
        .status()
        .expect("icacls");
    assert!(status.success());
    let drifted = std::process::Command::new("icacls")
        .arg(&root)
        .output()
        .expect("icacls read");
    assert!(drifted.status.success());
    let drift_mark = String::from_utf8_lossy(&drifted.stdout);
    assert!(
        drift_mark.contains("Users") && drift_mark.contains("(M)"),
        "drift marker missing before retry: {drift_mark}"
    );
    let err = start_service(&root)
        .await
        .err()
        .expect("expected acl failure");
    assert!(err.to_string().contains("profile_acl_unsafe"));
    let after = std::process::Command::new("icacls")
        .arg(&root)
        .output()
        .expect("icacls read after");
    assert!(after.status.success());
    let after_mark = String::from_utf8_lossy(&after.stdout);
    assert!(
        after_mark.contains("Users") && after_mark.contains("(M)"),
        "ACL was rewritten after rejection: {after_mark}"
    );
}

fn read_disc(root: &std::path::Path) -> apollo_core::wire::Discovery {
    apollo_client::profile::read_discovery(root).unwrap()
}
