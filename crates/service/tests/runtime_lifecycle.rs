#![cfg(windows)]

use std::time::Duration;

use apollo_client::connect::ApiClient;
use apollo_core::wire::ServiceState;
use apollo_service::bootstrap::start_service;
use tempfile::tempdir;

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
    service.shutdown().await.unwrap();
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
    let _tls = tokio::time::timeout(Duration::from_secs(3), connector.connect(name, tcp))
        .await
        .expect("tls timeout")
        .unwrap();
    service.shutdown().await.unwrap();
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
    service.shutdown().await.unwrap();
    assert!(!root.join("runtime").join("endpoint.json").exists());
    tokio::time::sleep(Duration::from_millis(200)).await;
    let service2 = start_service(&root).await.unwrap();
    assert_eq!(service2.profile_id, profile_id);
    assert_ne!(service2.instance_id, first_instance);
    let client2 = ApiClient::connect(&root).await.unwrap();
    assert_ne!(client2.discovery().bearer_token, old_bearer);
    service2.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_second_owner_profile_locked() {
    let dir = tempdir().unwrap();
    let root = profile_root(&dir, "race");
    let service = start_service(&root).await.unwrap();
    let second = start_service(&root).await;
    let err = second.err().expect("expected profile_locked");
    assert!(err.to_string().contains("profile_locked"));
    service.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn acl_drift_rejected() {
    let dir = tempdir().unwrap();
    let root = profile_root(&dir, "acl");
    start_service(&root)
        .await
        .unwrap()
        .shutdown()
        .await
        .unwrap();
    let status = std::process::Command::new("icacls")
        .arg(&root)
        .args(["/grant", "Users:(OI)(CI)M"])
        .status()
        .expect("icacls");
    assert!(status.success());
    let err = start_service(&root)
        .await
        .err()
        .expect("expected acl failure");
    assert!(err.to_string().contains("profile_acl_unsafe"));
}

fn read_disc(root: &std::path::Path) -> apollo_core::wire::Discovery {
    apollo_client::profile::read_discovery(root).unwrap()
}
