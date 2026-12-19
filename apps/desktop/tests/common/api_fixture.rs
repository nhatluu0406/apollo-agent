//! TLS runner fixture. Logs every request line and answers from a table.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use apollo_core::protocol::{Version, PROTOCOL_RANGE};
use apollo_core::wire::Discovery;
use apollo_core::DB_SCHEMA_VERSION;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Semaphore;
use tokio_rustls::TlsAcceptor;
use uuid::Uuid;

/// A fresh self-signed identity for 127.0.0.1 and its PEM.
pub fn tls_acceptor() -> (TlsAcceptor, String) {
    let params = rcgen::CertificateParams::new(vec!["127.0.0.1".into()]).unwrap();
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = params.self_signed(&key).unwrap();
    let key_der = rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into());
    let cert_der = rustls::pki_types::CertificateDer::from(cert.der().to_vec());
    apollo_client::crypto::ensure_rustls_provider();
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let config = rustls::ServerConfig::builder_with_provider(provider.into())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert_der], key_der)
        .unwrap();
    (TlsAcceptor::from(Arc::new(config)), cert.pem())
}

#[derive(Clone)]
pub enum Reply {
    Json(u16, Value),
    Text(u16, String),
    /// Close the connection without an answer.
    Drop,
    /// Wait for one permit before the answer.
    Hold(Arc<Semaphore>, Box<Reply>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Received {
    /// `METHOD /path?query`
    pub target: String,
    pub idempotency_key: Option<String>,
    pub body: Value,
}

#[derive(Clone)]
pub struct ApiFixture {
    pub discovery: Discovery,
    requests: Arc<Mutex<Vec<Received>>>,
    connections: Arc<AtomicUsize>,
    replies: Arc<Mutex<HashMap<String, Reply>>>,
}

impl ApiFixture {
    pub async fn start(profile_id: Uuid) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let (acceptor, tls_ca_cert_pem) = tls_acceptor();
        let started_at = chrono::Utc::now().to_rfc3339();
        let discovery = Discovery {
            discovery_version: 1,
            scheme: "https".into(),
            host: "127.0.0.1".into(),
            port: listener.local_addr().unwrap().port(),
            profile_id,
            instance_id: Uuid::new_v4(),
            tls_ca_cert_pem,
            bearer_token: "fixture-bearer-d11c1".into(),
            protocol_version: Version { major: 1, minor: 0 },
            started_at: started_at.clone(),
            pid: std::process::id(),
        };
        let fixture = Self {
            requests: Arc::default(),
            connections: Arc::default(),
            replies: Arc::default(),
            discovery,
        };
        let status = json!({ "data": {
            "profile_id": profile_id,
            "instance_id": fixture.discovery.instance_id,
            "service_version": "fixture",
            "protocol_range": PROTOCOL_RANGE,
            "schema_version": DB_SCHEMA_VERSION,
            "started_at": started_at,
            "state": "ready",
        }});
        let capabilities = json!({ "data": {
            "protocol_version": { "major": 1, "minor": 0 },
            "features": { "projects": true, "run_summaries": true },
            "limits": { "max_request_bytes": 65536 },
        }});
        fixture.reply("/v1/status", Reply::Json(200, status));
        fixture.reply("/v1/capabilities", Reply::Json(200, capabilities));
        let projects = json!({ "data": { "projects": [] } });
        fixture.reply("/v1/projects", Reply::Json(200, projects));

        let server = fixture.clone();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                server.connections.fetch_add(1, Ordering::SeqCst);
                let (server, acceptor) = (server.clone(), acceptor.clone());
                tokio::spawn(async move {
                    if let Ok(mut tls) = acceptor.accept(tcp).await {
                        server.answer(&mut tls).await;
                        let _ = tls.shutdown().await;
                    }
                });
            }
        });
        fixture
    }

    async fn answer(&self, tls: &mut (impl AsyncReadExt + AsyncWriteExt + Unpin)) {
        let mut data = Vec::new();
        let mut buf = [0u8; 4096];
        let head_len = loop {
            if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                break end + 4;
            }
            match tls.read(&mut buf).await {
                Ok(n) if n > 0 => data.extend_from_slice(&buf[..n]),
                _ => return,
            }
        };
        let head = String::from_utf8_lossy(&data[..head_len]).into_owned();
        let header = |name: &str| {
            head.lines()
                .filter_map(|line| line.split_once(": "))
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.to_string())
        };
        let body_len: usize = header("content-length").map_or(0, |len| len.parse().unwrap());
        while data.len() < head_len + body_len {
            match tls.read(&mut buf).await {
                Ok(n) if n > 0 => data.extend_from_slice(&buf[..n]),
                _ => return,
            }
        }
        let line = head.lines().next().unwrap();
        let target = line.trim_end_matches(" HTTP/1.1").to_string();
        let path = target.split(' ').nth(1).unwrap().to_string();
        self.requests.lock().unwrap().push(Received {
            target,
            idempotency_key: header("idempotency-key"),
            body: serde_json::from_slice(&data[head_len..]).unwrap_or(Value::Null),
        });
        // A reply for the path without its query answers every query that has none of its own.
        let mut reply = {
            let replies = self.replies.lock().unwrap();
            let without_query = path.split('?').next().unwrap_or(&path);
            replies
                .get(&path)
                .or_else(|| replies.get(without_query))
                .cloned()
        };
        while let Some(Reply::Hold(permits, next)) = reply {
            permits.acquire().await.unwrap().forget();
            reply = Some(*next);
        }
        let (status, body) = match reply {
            Some(Reply::Drop) => return,
            Some(Reply::Json(status, body)) => (status, body.to_string()),
            Some(Reply::Text(status, body)) => (status, body),
            Some(Reply::Hold(..)) | None => {
                let error = json!({ "code": "not_found", "message": "no such row", "details": {} });
                (404, json!({ "error": error }).to_string())
            }
        };
        let response = format!(
            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let _ = tls.write_all(response.as_bytes()).await;
    }

    pub fn reply(&self, path: &str, reply: Reply) {
        self.replies.lock().unwrap().insert(path.into(), reply);
    }

    /// Requests since the last call, as `METHOD /path?query`.
    pub fn take_requests(&self) -> Vec<String> {
        let requests = std::mem::take(&mut *self.requests.lock().unwrap());
        requests.into_iter().map(|request| request.target).collect()
    }

    /// Mutations so far. This does not clear the log.
    pub fn posts(&self) -> Vec<Received> {
        let requests = self.requests.lock().unwrap();
        let posts = requests.iter().filter(|r| r.target.starts_with("POST "));
        posts.cloned().collect()
    }

    /// TCP connections since the last call, with or without TLS.
    pub fn take_connections(&self) -> usize {
        self.connections.swap(0, Ordering::SeqCst)
    }
}
