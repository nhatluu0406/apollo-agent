//! Production HTTPS transport for the pinned OpenAI Responses destination.
//!
//! One request per call over a connection Apollo opens itself: no proxy discovery, no
//! redirects, no retries, no TLS session resumption. The TLS name is always the pinned host;
//! only the test-only `qualification-fixture` build may replace the connect address and roots.

use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use hyper::body::Body as _;
use hyper::client::conn::http1;
use hyper::header::{
    HeaderValue, ACCEPT, AUTHORIZATION, CONNECTION, CONTENT_LENGTH, CONTENT_TYPE, HOST, USER_AGENT,
};
use hyper::{Method, Request, StatusCode};
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, RootCertStore};
use tokio::net::TcpStream;
use tokio::task::JoinSet;
use tokio::time::Instant;
use tokio_rustls::TlsConnector;
use zeroize::Zeroizing;

pub const PINNED_HOST: &str = "api.openai.com";
pub const PINNED_PORT: u16 = 443;
/// Upper bound for TCP connect plus TLS handshake; the attempt deadline can only shorten it.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

const RESPONSES_PATH: &str = "/v1/responses";
const MAX_RESPONSE_HEAD_BYTES: usize = 64 * 1024;

/// Where the transport connects and which roots it trusts.
#[derive(Clone)]
pub struct HttpsTarget {
    connect: ConnectTarget,
    tls: Arc<ClientConfig>,
    description: String,
}

#[derive(Clone)]
enum ConnectTarget {
    PinnedHost,
    #[cfg(feature = "qualification-fixture")]
    Replay(std::net::SocketAddr),
}

impl std::fmt::Debug for HttpsTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpsTarget")
            .field("target", &self.description)
            .finish()
    }
}

impl HttpsTarget {
    /// System DNS for the pinned host and the compiled Mozilla root set.
    pub fn production() -> Self {
        let mut roots = RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        Self {
            connect: ConnectTarget::PinnedHost,
            tls: client_config(roots),
            description: format!("{PINNED_HOST}:{PINNED_PORT}"),
        }
    }

    /// Test-only loopback replay trusted through the given CA certificates.
    #[cfg(feature = "qualification-fixture")]
    pub fn qualification_replay(
        addr: std::net::SocketAddr,
        ca_pem: &[u8],
    ) -> Result<Self, &'static str> {
        if !addr.ip().is_loopback() {
            return Err("non_loopback_replay_rejected");
        }
        let mut roots = RootCertStore::empty();
        let mut reader = std::io::BufReader::new(ca_pem);
        for cert in rustls_pemfile::certs(&mut reader) {
            let cert = cert.map_err(|_| "replay_ca_invalid")?;
            roots.add(cert).map_err(|_| "replay_ca_invalid")?;
        }
        if roots.is_empty() {
            return Err("replay_ca_invalid");
        }
        Ok(Self {
            connect: ConnectTarget::Replay(addr),
            tls: client_config(roots),
            description: format!("replay:{addr}:{}", apollo_core::sources::sha256_hex(ca_pem)),
        })
    }

    /// Stable description for the readiness configuration fingerprint.
    pub fn description(&self) -> &str {
        &self.description
    }
}

fn client_config(roots: RootCertStore) -> Arc<ClientConfig> {
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .expect("ring supports TLS 1.2 and 1.3")
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    config.resumption = rustls::client::Resumption::disabled();
    config.enable_early_data = false;
    Arc::new(config)
}

/// Typed transport failure. Categories are redacted diagnostic codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportError {
    /// No request byte was written (DNS, connect, TLS identity, handshake).
    NotSent(&'static str),
    /// The request may have reached the provider.
    Sent(&'static str),
    /// The 200 response body exceeded the bound.
    ResponseTooLarge,
}

#[derive(Debug)]
pub struct HttpsResponse {
    pub status: StatusCode,
    /// Collected only for `200 OK`; other statuses are never read.
    pub body: Vec<u8>,
}

/// Sends one `POST /v1/responses`. `request_started` turns true just before the first request
/// byte can be written. Dropping the future closes the connection.
pub async fn post_responses(
    target: &HttpsTarget,
    bearer: &str,
    body: Vec<u8>,
    connect_deadline: Instant,
    max_response_bytes: usize,
    request_started: &AtomicBool,
) -> Result<HttpsResponse, TransportError> {
    let tls = tokio::time::timeout_at(connect_deadline, connect(target))
        .await
        .map_err(|_| TransportError::NotSent("connect_timeout"))??;

    let (mut sender, conn) = http1::Builder::new()
        .max_buf_size(MAX_RESPONSE_HEAD_BYTES)
        .handshake::<_, Body>(TokioIo::new(tls))
        .await
        .map_err(|_| TransportError::NotSent("http_handshake_failed"))?;
    // The driver owns the socket; dropping this set on Stop or timeout aborts it.
    let mut driver = JoinSet::new();
    driver.spawn(async move {
        let _ = conn.await;
    });

    let header_text = Zeroizing::new(format!("Bearer {bearer}"));
    let mut authorization = HeaderValue::from_str(&header_text)
        .map_err(|_| TransportError::NotSent("credential_header_invalid"))?;
    authorization.set_sensitive(true);
    let content_length = body.len();
    let request = Request::builder()
        .method(Method::POST)
        .uri(RESPONSES_PATH)
        .header(HOST, PINNED_HOST)
        .header(AUTHORIZATION, authorization)
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "application/json")
        .header(CONTENT_LENGTH, content_length)
        .header(
            USER_AGENT,
            concat!("apollo-service/", env!("CARGO_PKG_VERSION")),
        )
        .header(CONNECTION, "close")
        .body(Body::from(body))
        .map_err(|_| TransportError::NotSent("request_build_failed"))?;

    request_started.store(true, Ordering::SeqCst);
    let response = sender
        .send_request(request)
        .await
        .map_err(|_| TransportError::Sent("send_failed"))?;
    let status = response.status();
    if status != StatusCode::OK {
        return Ok(HttpsResponse {
            status,
            body: Vec::new(),
        });
    }
    let declared = response
        .headers()
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if declared.is_some_and(|len| len > max_response_bytes as u64) {
        return Err(TransportError::ResponseTooLarge);
    }
    let mut incoming = response.into_body();
    let mut collected = Vec::new();
    while let Some(frame) = std::future::poll_fn(|cx| Pin::new(&mut incoming).poll_frame(cx)).await
    {
        let frame = frame.map_err(|_| TransportError::Sent("response_read_failed"))?;
        if let Ok(data) = frame.into_data() {
            if collected.len() + data.len() > max_response_bytes {
                return Err(TransportError::ResponseTooLarge);
            }
            collected.extend_from_slice(&data);
        }
    }
    Ok(HttpsResponse {
        status,
        body: collected,
    })
}

async fn connect(
    target: &HttpsTarget,
) -> Result<tokio_rustls::client::TlsStream<TcpStream>, TransportError> {
    let tcp = match &target.connect {
        ConnectTarget::PinnedHost => {
            let addrs = tokio::net::lookup_host((PINNED_HOST, PINNED_PORT))
                .await
                .map_err(|_| TransportError::NotSent("dns_failed"))?;
            let mut stream = None;
            for addr in addrs {
                if let Ok(s) = TcpStream::connect(addr).await {
                    stream = Some(s);
                    break;
                }
            }
            stream.ok_or(TransportError::NotSent("connect_failed"))?
        }
        #[cfg(feature = "qualification-fixture")]
        ConnectTarget::Replay(addr) => TcpStream::connect(addr)
            .await
            .map_err(|_| TransportError::NotSent("connect_failed"))?,
    };
    let _ = tcp.set_nodelay(true);
    let name = ServerName::try_from(PINNED_HOST)
        .map_err(|_| TransportError::NotSent("tls_name_invalid"))?
        .to_owned();
    let tls = TlsConnector::from(Arc::clone(&target.tls))
        .connect(name, tcp)
        .await
        .map_err(|err| {
            let identity = err
                .get_ref()
                .and_then(|inner| inner.downcast_ref::<rustls::Error>())
                .is_some_and(|e| {
                    matches!(
                        e,
                        rustls::Error::InvalidCertificate(_)
                            | rustls::Error::NoCertificatesPresented
                    )
                });
            TransportError::NotSent(if identity {
                "tls_identity_rejected"
            } else {
                "tls_handshake_failed"
            })
        })?;
    if !matches!(tls.get_ref().1.alpn_protocol(), None | Some(b"http/1.1")) {
        return Err(TransportError::NotSent("alpn_mismatch"));
    }
    Ok(tls)
}
