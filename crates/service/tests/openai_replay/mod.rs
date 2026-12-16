#![allow(dead_code)]
//! Offline TLS replay of the pinned OpenAI Responses destination (C5.3a). A test CA signs an
//! `api.openai.com` leaf; the service reaches it only through the test-only replay override.
//! Inputs, keys and responses are synthetic.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::ServerConfig;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::task::JoinSet;
use tokio_rustls::TlsAcceptor;

pub const SYNTHETIC_KEY: &str = "sk-apollo-c53a-SYNTHETIC-KEY-0123456789abcdef";
pub const RAW_PAYLOAD_MARKER: &str = "RAW-PROVIDER-PAYLOAD-c53a-0f9e";
pub const MODEL: &str = "gpt-5.4-mini-2026-03-17";
pub const RESPONSE_ID: &str = "resp_c53a_replay_0001";
pub const PROJECT: &str = "release-docs";
pub const SRC_V1: &str = "src_v1";
pub const SRC_V2: &str = "src_v2";
pub const V1: &[u8] = b"# Release Notes\n\n- Target: Windows x64\n- Status: Draft\n";
pub const V2: &[u8] =
    b"# Release Notes\n\n- Target: Windows x64\n- Status: Qualified\n- Gate: Offline\n";
pub const UNGRANTED_SENTINEL: &str = "UNGRANTED-SIBLING-c53a-77d1";
pub const USAGE: (i64, i64, i64) = (182, 124, 306);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scenario {
    Ok,
    OkWithoutUsage,
    WrongModel,
    ToolCall,
    Refusal,
    Malformed,
    Status(u16),
    Redirect,
    HangHandshake,
    HangResponse,
    Drip,
    Oversize,
    WrongIdentity,
    UntrustedCa,
}

#[derive(Clone, Debug)]
pub struct Captured {
    pub request_line: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Captured {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Default)]
struct Counters {
    accepts: AtomicUsize,
    closed_after_request: AtomicUsize,
}

pub struct Replay {
    pub addr: SocketAddr,
    pub ca_pem: String,
    counters: Arc<Counters>,
    requests: Arc<Mutex<Vec<Captured>>>,
    scenario: Arc<Mutex<Scenario>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Replay {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct Acceptors {
    good: TlsAcceptor,
    wrong_name: TlsAcceptor,
    untrusted: TlsAcceptor,
}

fn ca(name: &str) -> (CertificateParams, KeyPair, String) {
    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    params.distinguished_name.push(DnType::CommonName, name);
    let key = KeyPair::generate().unwrap();
    let pem = params.self_signed(&key).unwrap().pem();
    (params, key, pem)
}

fn acceptor(ca_params: &CertificateParams, ca_key: &KeyPair, host: &str) -> TlsAcceptor {
    let issuer = Issuer::from_params(ca_params, ca_key);
    let mut params = CertificateParams::new(vec![host.to_string()]).unwrap();
    params.is_ca = IsCa::NoCa;
    params.distinguished_name.push(DnType::CommonName, host);
    params
        .extended_key_usages
        .push(ExtendedKeyUsagePurpose::ServerAuth);
    let key = KeyPair::generate().unwrap();
    let cert = params.signed_by(&key, &issuer).unwrap();
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let mut config = ServerConfig::builder_with_provider(provider.into())
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(cert.der().to_vec())],
            PrivateKeyDer::Pkcs8(key.serialize_der().into()),
        )
        .unwrap();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    TlsAcceptor::from(Arc::new(config))
}

impl Replay {
    pub async fn start(scenario: Scenario) -> Self {
        let (ca_params, ca_key, ca_pem) = ca("apollo-c53a-replay-ca");
        let (rogue_params, rogue_key, _) = ca("apollo-c53a-rogue-ca");
        let acceptors = Arc::new(Acceptors {
            good: acceptor(&ca_params, &ca_key, "api.openai.com"),
            wrong_name: acceptor(&ca_params, &ca_key, "api.openai.example"),
            untrusted: acceptor(&rogue_params, &rogue_key, "api.openai.com"),
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let counters = Arc::new(Counters::default());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let scenario = Arc::new(Mutex::new(scenario));
        let task = {
            let counters = Arc::clone(&counters);
            let requests = Arc::clone(&requests);
            let scenario = Arc::clone(&scenario);
            tokio::spawn(async move {
                let mut conns = JoinSet::new();
                loop {
                    let Ok((tcp, _)) = listener.accept().await else {
                        continue;
                    };
                    counters.accepts.fetch_add(1, Ordering::SeqCst);
                    let current = scenario.lock().unwrap().clone();
                    let acceptors = Arc::clone(&acceptors);
                    let counters = Arc::clone(&counters);
                    let requests = Arc::clone(&requests);
                    conns.spawn(async move {
                        serve_conn(tcp, current, acceptors, counters, requests).await;
                    });
                    while conns.try_join_next().is_some() {}
                }
            })
        };
        Self {
            addr,
            ca_pem,
            counters,
            requests,
            scenario,
            task,
        }
    }

    pub fn set(&self, scenario: Scenario) {
        *self.scenario.lock().unwrap() = scenario;
    }

    /// TCP connections accepted (any outbound attempt reaches this).
    pub fn accepts(&self) -> usize {
        self.counters.accepts.load(Ordering::SeqCst)
    }

    /// Complete HTTP requests received after a successful TLS handshake.
    pub fn request_count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }

    pub fn requests(&self) -> Vec<Captured> {
        self.requests.lock().unwrap().clone()
    }

    /// Connections the client closed while a request was held unanswered.
    pub fn closed_while_held(&self) -> usize {
        self.counters.closed_after_request.load(Ordering::SeqCst)
    }
}

async fn serve_conn(
    tcp: tokio::net::TcpStream,
    scenario: Scenario,
    acceptors: Arc<Acceptors>,
    counters: Arc<Counters>,
    requests: Arc<Mutex<Vec<Captured>>>,
) {
    if scenario == Scenario::HangHandshake {
        let mut tcp = tcp;
        let mut sink = [0u8; 1024];
        while matches!(tcp.read(&mut sink).await, Ok(n) if n > 0) {}
        return;
    }
    let acceptor = match scenario {
        Scenario::WrongIdentity => &acceptors.wrong_name,
        Scenario::UntrustedCa => &acceptors.untrusted,
        _ => &acceptors.good,
    };
    let Ok(mut tls) = acceptor.accept(tcp).await else {
        return;
    };
    let Some(captured) = read_request(&mut tls).await else {
        return;
    };
    requests.lock().unwrap().push(captured);

    match scenario {
        Scenario::HangResponse => {
            let mut sink = [0u8; 1024];
            while matches!(tls.read(&mut sink).await, Ok(n) if n > 0) {}
            counters.closed_after_request.fetch_add(1, Ordering::SeqCst);
        }
        Scenario::Drip => {
            let head = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ntransfer-encoding: chunked\r\n\r\n";
            if tls.write_all(head.as_bytes()).await.is_err() {
                return;
            }
            loop {
                if tls.write_all(b"1\r\n \r\n").await.is_err() || tls.flush().await.is_err() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
        Scenario::Oversize => {
            let size = 512 * 1024;
            let head = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {size}\r\nconnection: close\r\n\r\n"
            );
            let _ = tls.write_all(head.as_bytes()).await;
            let _ = tls.write_all(&vec![b' '; size]).await;
            let _ = tls.shutdown().await;
        }
        other => {
            let (status, extra_headers, body) = response_for(&other);
            let head = format!(
                "HTTP/1.1 {status} {}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nx-request-id: req_c53a_replay\r\n{extra_headers}connection: close\r\n\r\n",
                reason_phrase(status),
                body.len()
            );
            let _ = tls.write_all(head.as_bytes()).await;
            let _ = tls.write_all(body.as_bytes()).await;
            let _ = tls.flush().await;
            let _ = tls.shutdown().await;
        }
    }
}

async fn read_request<S: AsyncReadExt + Unpin>(stream: &mut S) -> Option<Captured> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    let head_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        if buf.len() > 1024 * 1024 {
            return None;
        }
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let mut lines = head.split("\r\n");
    let request_line = lines.next()?.to_string();
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    let length: usize = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(0);
    let mut body = buf[head_end + 4..].to_vec();
    while body.len() < length {
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    Some(Captured {
        request_line,
        headers,
        body,
    })
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        307 => "Temporary Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        _ => "Status",
    }
}

pub fn valid_structured_payload() -> String {
    json!({
        "summary": { "shared_lines": 3, "removed_lines": 1, "added_lines": 2 },
        "removed": [ { "line_number": 4, "text": "- Status: Draft" } ],
        "added": [
            { "line_number": 4, "text": "- Status: Qualified" },
            { "line_number": 5, "text": "- Gate: Offline" }
        ],
        "citations": [
            { "source_id": SRC_V1, "line_number": 1, "excerpt": "# Release Notes" },
            { "source_id": SRC_V2, "line_number": 1, "excerpt": "# Release Notes" },
            { "source_id": SRC_V1, "line_number": 4, "excerpt": "- Status: Draft" },
            { "source_id": SRC_V2, "line_number": 4, "excerpt": "- Status: Qualified" },
            { "source_id": SRC_V2, "line_number": 5, "excerpt": "- Gate: Offline" }
        ]
    })
    .to_string()
}

fn envelope(model: &str, output: serde_json::Value, usage: bool) -> String {
    let mut value = json!({
        "id": RESPONSE_ID,
        "object": "response",
        "created_at": 1_800_000_000,
        "status": "completed",
        "model": model,
        "error": null,
        "incomplete_details": null,
        "output": output,
        "service_tier": "default",
        "store": false,
        "tools": [],
        "tool_choice": "none",
        "metadata": { "replay_note": RAW_PAYLOAD_MARKER },
    });
    if usage {
        value["usage"] = json!({
            "input_tokens": USAGE.0,
            "input_tokens_details": { "cached_tokens": 0 },
            "output_tokens": USAGE.1,
            "output_tokens_details": { "reasoning_tokens": 0 },
            "total_tokens": USAGE.2
        });
    }
    value.to_string()
}

fn message(text: &str) -> serde_json::Value {
    json!([{
        "id": "msg_c53a_replay_0001",
        "type": "message",
        "status": "completed",
        "role": "assistant",
        "content": [ { "type": "output_text", "text": text, "annotations": [] } ]
    }])
}

fn response_for(scenario: &Scenario) -> (u16, String, String) {
    let payload = valid_structured_payload();
    match scenario {
        Scenario::Ok => (200, String::new(), envelope(MODEL, message(&payload), true)),
        Scenario::OkWithoutUsage => (
            200,
            String::new(),
            envelope(MODEL, message(&payload), false),
        ),
        Scenario::WrongModel => (
            200,
            String::new(),
            envelope("gpt-5.4-mini", message(&payload), true),
        ),
        Scenario::ToolCall => (
            200,
            String::new(),
            envelope(
                MODEL,
                json!([{
                    "id": "fc_c53a", "type": "function_call", "status": "completed",
                    "name": "read_file", "call_id": "call_1",
                    "arguments": format!("{{\"path\":\"{RAW_PAYLOAD_MARKER}\"}}")
                }]),
                true,
            ),
        ),
        Scenario::Refusal => (
            200,
            String::new(),
            envelope(
                MODEL,
                json!([{
                    "id": "msg_refusal", "type": "message", "status": "completed",
                    "role": "assistant",
                    "content": [ { "type": "refusal", "refusal": RAW_PAYLOAD_MARKER } ]
                }]),
                true,
            ),
        ),
        Scenario::Malformed => (
            200,
            String::new(),
            format!("{{\"id\": \"{RAW_PAYLOAD_MARKER}\", "),
        ),
        Scenario::Status(code) => (
            *code,
            String::new(),
            json!({ "error": {
                "message": RAW_PAYLOAD_MARKER, "type": "invalid_request_error",
                "param": null, "code": "replay_error"
            }})
            .to_string(),
        ),
        Scenario::Redirect => (
            307,
            "location: https://api.openai.example/v1/responses\r\n".to_string(),
            json!({ "redirect": RAW_PAYLOAD_MARKER }).to_string(),
        ),
        _ => unreachable!("scenario has a dedicated handler"),
    }
}

/// Every file beneath `root` (SQLite, WAL, logs, artifacts, evidence, discovery) as bytes.
pub fn all_file_bytes(root: &std::path::Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(bytes) = std::fs::read(&path) {
                out.push((path, bytes));
            }
        }
    }
    out
}

pub fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w == needle.as_bytes())
}

/// Asserts neither the synthetic key nor raw provider payload appears in any file under root.
pub fn assert_no_leak_in_tree(root: &std::path::Path) {
    for (path, bytes) in all_file_bytes(root) {
        for needle in [SYNTHETIC_KEY, RAW_PAYLOAD_MARKER] {
            assert!(
                !contains(&bytes, needle),
                "{needle} leaked into {}",
                path.display()
            );
        }
    }
}
