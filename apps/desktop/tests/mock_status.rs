//! Minimal TLS mock returning a fixed `/v1/status` body (desktop V4 launch fixtures).

#![allow(dead_code)]

use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use apollo_core::protocol::{Range, Version};
use apollo_core::wire::{Discovery, ServiceState, Status};
use apollo_core::DB_SCHEMA_VERSION;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio_rustls::TlsAcceptor;
use uuid::Uuid;

pub struct MockTlsStatus {
    pub port: u16,
    pub instance_id: Uuid,
    pub ca_pem: String,
    handle: JoinHandle<()>,
    pub connections: Arc<AtomicUsize>,
    pub post_hits: Arc<AtomicUsize>,
}

pub enum MockStatusKind {
    MajorIncompatible,
    MinorDisjoint,
    SchemaNewer,
}

impl MockTlsStatus {
    pub async fn start(profile_id: Uuid, kind: MockStatusKind) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("mock bind");
        let port = listener.local_addr().unwrap().port();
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

        let (protocol_range, schema_version) = match kind {
            MockStatusKind::MajorIncompatible => (
                Range {
                    major: 2,
                    min_minor: 0,
                    max_minor: 0,
                },
                1_i64,
            ),
            MockStatusKind::MinorDisjoint => (
                Range {
                    major: 1,
                    min_minor: 2,
                    max_minor: 3,
                },
                1_i64,
            ),
            MockStatusKind::SchemaNewer => (
                Range {
                    major: 1,
                    min_minor: 0,
                    max_minor: 0,
                },
                DB_SCHEMA_VERSION + 1,
            ),
        };

        let status = Status {
            profile_id,
            instance_id,
            service_version: "mock".into(),
            protocol_range,
            schema_version,
            started_at: chrono::Utc::now().to_rfc3339(),
            state: ServiceState::Ready,
            extra: Default::default(),
        };
        let status_json =
            serde_json::to_string(&apollo_core::wire::DataEnvelope { data: status }).unwrap();

        let connections = Arc::new(AtomicUsize::new(0));
        let post_hits = Arc::new(AtomicUsize::new(0));
        let connections_task = Arc::clone(&connections);
        let post_task = Arc::clone(&post_hits);
        let handle = tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else {
                    break;
                };
                connections_task.fetch_add(1, Ordering::SeqCst);
                let acceptor = acceptor.clone();
                let body = status_json.clone();
                let posts = Arc::clone(&post_task);
                tokio::spawn(async move {
                    if let Ok(mut tls) = acceptor.accept(tcp).await {
                        let mut buf = [0u8; 8192];
                        let n = tls.read(&mut buf).await.unwrap_or(0);
                        if n > 0 {
                            let req = std::str::from_utf8(&buf[..n]).unwrap_or("");
                            if req.starts_with("POST") || req.contains("\nPOST ") {
                                posts.fetch_add(1, Ordering::SeqCst);
                            }
                        }
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = tls.write_all(response.as_bytes()).await;
                    }
                });
            }
        });

        Self {
            port,
            instance_id,
            ca_pem,
            handle,
            connections,
            post_hits,
        }
    }

    pub fn discovery(&self, profile_id: Uuid) -> Discovery {
        Discovery {
            discovery_version: 1,
            scheme: "https".into(),
            host: "127.0.0.1".into(),
            port: self.port,
            profile_id,
            instance_id: self.instance_id,
            tls_ca_cert_pem: self.ca_pem.clone(),
            bearer_token: "fixture-bearer".into(),
            protocol_version: Version { major: 1, minor: 0 },
            started_at: chrono::Utc::now().to_rfc3339(),
            pid: std::process::id(),
        }
    }

    pub async fn shutdown(self) {
        self.handle.abort();
        let _ = self.handle.await;
    }
}
