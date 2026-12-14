#![cfg(windows)]

//! C1 Windows acceptance matrix checks (in-process / synthetic where noted).

use std::process::Command;
use std::time::Duration;

use apollo_client::connect::ApiClient;
use apollo_client::profile;
use apollo_core::wire::Discovery;
use apollo_service::bootstrap::{start_service, RunningService};
use reqwest::header::{AUTHORIZATION, HOST};
use tempfile::tempdir;

const SHUTDOWN_DEADLINE: Duration = Duration::from_secs(5);

async fn shutdown_with_deadline(service: RunningService) {
    tokio::time::timeout(SHUTDOWN_DEADLINE, service.shutdown())
        .await
        .expect("shutdown deadline")
        .expect("shutdown ok");
}

async fn raw_get(
    disc: &Discovery,
    ca_pem: &str,
    build: impl FnOnce(reqwest::RequestBuilder) -> reqwest::RequestBuilder,
) -> (reqwest::StatusCode, String) {
    apollo_client::crypto::ensure_rustls_provider();
    let mut roots = rustls::RootCertStore::empty();
    let mut reader = std::io::Cursor::new(ca_pem.as_bytes());
    for cert in rustls_pemfile::certs(&mut reader) {
        roots.add(cert.unwrap()).unwrap();
    }
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let mut config = rustls::ClientConfig::builder_with_provider(provider.into())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.enable_early_data = false;
    config.resumption = rustls::client::Resumption::disabled();
    let client = reqwest::Client::builder()
        .use_preconfigured_tls(config)
        .https_only(true)
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();

    let url = format!("https://{}:{}/v1/status", disc.host, disc.port);
    let host = format!("{}:{}", disc.host, disc.port);
    let req = build(client.get(&url).header(HOST, &host));
    let resp = req.send().await.unwrap();
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    (status, body)
}

/// Matrix 4b — same user; API rejection (not cross-user).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_4b_api_rejections_same_user() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("api-neg");
    let service = start_service(&root).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let disc = profile::read_discovery(&root).unwrap();
    let ca = disc.tls_ca_cert_pem.clone();
    let bearer = disc.bearer_token.clone();
    let instance = disc.instance_id;

    let (code, body) = raw_get(&disc, &ca, |r| {
        r.header(AUTHORIZATION, "Bearer wrong-token")
            .header("X-Apollo-Instance-Id", instance.to_string())
            .header("X-Apollo-Protocol-Version", "1.0")
    })
    .await;
    assert_eq!(code, reqwest::StatusCode::UNAUTHORIZED);
    assert!(body.contains("invalid_credential"));

    let (code, _) = raw_get(&disc, &ca, |r| {
        r.header(AUTHORIZATION, format!("Bearer {bearer}"))
            .header("X-Apollo-Instance-Id", instance.to_string())
            .header("X-Apollo-Protocol-Version", "1.0")
            .header(HOST, "evil.local:1")
    })
    .await;
    assert_eq!(code, reqwest::StatusCode::FORBIDDEN);

    let (code, body) = raw_get(&disc, &ca, |r| {
        r.header(AUTHORIZATION, format!("Bearer {bearer}"))
            .header("X-Apollo-Instance-Id", instance.to_string())
            .header("X-Apollo-Protocol-Version", "1.0")
            .header("Origin", "http://evil.local")
    })
    .await;
    assert_eq!(code, reqwest::StatusCode::FORBIDDEN);
    assert!(body.contains("origin_not_allowed"));

    let (code, body) = raw_get(&disc, &ca, |r| {
        r.header(AUTHORIZATION, format!("Bearer {bearer}"))
            .header("X-Apollo-Instance-Id", instance.to_string())
            .header("X-Apollo-Protocol-Version", "1.0")
            .header("Sec-Fetch-Site", "cross-site")
    })
    .await;
    assert_eq!(code, reqwest::StatusCode::FORBIDDEN);
    assert!(body.contains("origin_not_allowed"));

    shutdown_with_deadline(service).await;
}

/// Matrix 7 — negative protocol negotiation.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_7_protocol_negotiation_rejects() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("proto-neg");
    let service = start_service(&root).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let disc = profile::read_discovery(&root).unwrap();
    let ca = disc.tls_ca_cert_pem.clone();
    let bearer = disc.bearer_token.clone();
    let instance = disc.instance_id;

    let (code, body) = raw_get(&disc, &ca, |r| {
        r.header(AUTHORIZATION, format!("Bearer {bearer}"))
            .header("X-Apollo-Instance-Id", instance.to_string())
            .header("X-Apollo-Protocol-Version", "9.0")
    })
    .await;
    assert_eq!(code, reqwest::StatusCode::BAD_REQUEST);
    assert!(body.contains("protocol_major_incompatible"));

    let (code, body) = raw_get(&disc, &ca, |r| {
        r.header(AUTHORIZATION, format!("Bearer {bearer}"))
            .header("X-Apollo-Instance-Id", instance.to_string())
            .header("X-Apollo-Protocol-Version", "1.99")
    })
    .await;
    assert_eq!(code, reqwest::StatusCode::BAD_REQUEST);
    assert!(body.contains("protocol_minor_unsupported"));

    shutdown_with_deadline(service).await;
}

/// Matrix 2 — ancestor junction into profile path rejected at start.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_2_ancestor_junction_rejected() {
    let dir = tempdir().unwrap();
    let parent = dir.path().join("parent");
    let root = parent.join("profile");
    let service = start_service(&root).await.unwrap();
    shutdown_with_deadline(service).await;

    let junction = dir.path().join("via");
    let out = Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            &junction.to_string_lossy(),
            &parent.to_string_lossy(),
        ])
        .output()
        .expect("mklink ancestor");
    assert!(out.status.success(), "mklink failed: {:?}", out.stderr);

    let via_root = junction.join("profile");
    match start_service(&via_root).await {
        Err(e) => assert!(e.to_string().contains("profile_path_reparse_point")),
        Ok(_) => panic!("ancestor junction start must fail"),
    }
}

/// Matrix 2 — leaf junction rejected at start.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_2_leaf_junction_rejected() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("real");
    let service = start_service(&root).await.unwrap();
    shutdown_with_deadline(service).await;

    let link = dir.path().join("leaf-link");
    let out = Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            &link.to_string_lossy(),
            &root.to_string_lossy(),
        ])
        .output()
        .expect("mklink");
    assert!(out.status.success(), "mklink failed: {:?}", out.stderr);

    match start_service(&link).await {
        Err(e) => assert!(e.to_string().contains("profile_path_reparse_point")),
        Ok(_) => panic!("junction start must fail"),
    }
}

/// Matrix 2 — case alias hits same lock while owner holds it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_2_case_alias_profile_locked() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("CaseAlias");
    let service = start_service(&root).await.unwrap();
    let alias = std::path::PathBuf::from(root.to_string_lossy().to_ascii_lowercase());
    match start_service(&alias).await {
        Err(e) => assert!(e.to_string().contains("profile_locked")),
        Ok(_) => panic!("expected profile_locked"),
    }
    shutdown_with_deadline(service).await;
}

/// Matrix 3 — ACL drift on runtime/ and endpoint.json.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_3_acl_drift_runtime_and_endpoint() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("acl-sub");
    let service = start_service(&root).await.unwrap();
    shutdown_with_deadline(service).await;

    let runtime = root.join("runtime");
    assert!(Command::new("icacls")
        .arg(&runtime)
        .args(["/grant", "Users:(OI)(CI)M"])
        .status()
        .unwrap()
        .success());
    match start_service(&root).await {
        Err(e) => assert!(e.to_string().contains("profile_acl_unsafe")),
        Ok(_) => panic!("runtime drift must fail"),
    }

    let dir2 = tempdir().unwrap();
    let root2 = dir2.path().join("acl-ep");
    let service2 = start_service(&root2).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let endpoint = root2.join("runtime").join("endpoint.json");
    assert!(endpoint.exists());
    assert!(Command::new("icacls")
        .arg(&endpoint)
        .args(["/grant", "Users:M"])
        .status()
        .unwrap()
        .success());
    let err = profile::read_discovery(&root2).expect_err("endpoint drift");
    assert_eq!(err.code(), "profile_acl_unsafe");
    shutdown_with_deadline(service2).await;
}

/// Matrix 6b — warm client rediscovers after clean restart (same profile, new instance).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_6b_pooled_client_rediscovery_after_restart() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("rediscover");
    let service = start_service(&root).await.unwrap();
    let client = ApiClient::connect(&root).await.unwrap();
    client.status().await.unwrap();
    let profile_id = client.discovery().profile_id;
    let old_instance = client.discovery().instance_id;

    shutdown_with_deadline(service).await;
    let service2 = start_service(&root).await.unwrap();
    assert_eq!(service2.profile_id, profile_id);
    assert_ne!(service2.instance_id, old_instance);

    let status = client.status().await.expect("rediscovery after restart");
    assert_eq!(status.data.profile_id, profile_id);
    assert_eq!(status.data.instance_id, service2.instance_id);

    shutdown_with_deadline(service2).await;
}

/// Matrix 11 — HTTP_PROXY set; ApiClient still reaches loopback (no_proxy).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn matrix_11_proxy_env_ignored_by_client() {
    std::env::set_var("HTTP_PROXY", "http://127.0.0.1:9");
    std::env::set_var("HTTPS_PROXY", "http://127.0.0.1:9");
    let dir = tempdir().unwrap();
    let root = dir.path().join("no-proxy");
    let service = start_service(&root).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let client = ApiClient::connect(&root)
        .await
        .expect("connect despite proxy env");
    client.status().await.expect("status");
    shutdown_with_deadline(service).await;
    std::env::remove_var("HTTP_PROXY");
    std::env::remove_var("HTTPS_PROXY");
}
