#![cfg(windows)]

//! C1 matrix row 8 closeout: clean restart bearer rotation + CLI status.

use std::process::{Command, Stdio};
use std::time::Duration;

use apollo_client::profile;
use apollo_service::bootstrap::{start_service, RunningService};
use tempfile::tempdir;

fn apollo_exe() -> &'static str {
    env!("CARGO_BIN_EXE_apollo-runner")
}

async fn shutdown_with_deadline(service: RunningService) {
    tokio::time::timeout(Duration::from_secs(5), service.shutdown())
        .await
        .expect("shutdown deadline")
        .expect("shutdown ok");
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
    if resp.status().is_success() {
        return Ok(());
    }
    let text = resp.text().await.unwrap_or_default();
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_8a_clean_restart_rejects_old_bearer() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("clean-bearer");
    let service = start_service(&root).await.expect("start");
    let old_bearer = service.bearer_token.clone();
    let profile_id = service.profile_id;
    shutdown_with_deadline(service).await;

    let service2 = start_service(&root).await.expect("reopen");
    assert_eq!(service2.profile_id, profile_id);
    assert_ne!(service2.bearer_token, old_bearer);

    let new_disc = profile::read_discovery(&root).expect("discovery");
    let err = raw_status_with_bearer(&new_disc, &old_bearer)
        .await
        .expect_err("old bearer after clean restart");
    assert_eq!(err.code(), "invalid_credential");
    shutdown_with_deadline(service2).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_8a_clean_restart_cli_status_succeeds() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("clean-cli");
    let service = start_service(&root).await.expect("start");
    shutdown_with_deadline(service).await;
    let service2 = start_service(&root).await.expect("restart");

    let out = Command::new(apollo_exe())
        .args(["status", "--data-dir"])
        .arg(&root)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("status after clean restart");
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );

    shutdown_with_deadline(service2).await;
}
