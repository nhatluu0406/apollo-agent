#![cfg(windows)]

//! V4 — attach mapping fixtures (incompatible / profile_error / stale / stopped).

mod common;

use std::fs;
use std::net::TcpListener;
use std::time::Duration;

use apollo_client::profile;
use apollo_client::ClientError;
use apollo_core::wire::Discovery;
use apollo_desktop::attach::{map_connect_error, try_attach};
use apollo_desktop::AttachState;
use common::{stage_portable_bundle, OwnedServe};
use tempfile::TempDir;
use uuid::Uuid;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v4_stopped_when_no_discovery() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().join("data");
    fs::create_dir_all(&root).unwrap();
    let obs = try_attach(&root).await;
    assert_eq!(obs.state, AttachState::Stopped);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v4_stale_discovery_without_listener() {
    let dir = TempDir::new().unwrap();
    let bundle = dir.path().join("bundle");
    stage_portable_bundle(&bundle);
    let root = dir.path().join("data");

    // Start once so the root has a protected layout + profile identity.
    let serve = OwnedServe::spawn(&root);
    let disc = profile::read_discovery(&root).expect("discovery");
    drop(serve);
    // Leave discovery behind (crash-style stale endpoint).
    std::thread::sleep(Duration::from_millis(200));

    // Bind then drop so the port is closed; rewrite discovery to a free closed port.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);

    let mut stale = disc;
    stale.port = port;
    stale.pid = 1;
    write_discovery(&root, &stale);

    let obs = try_attach(&root).await;
    assert_eq!(
        obs.state,
        AttachState::Stale,
        "code={:?} msg={}",
        obs.code,
        obs.message
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v4_profile_mismatch_is_profile_error() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().join("data");
    let serve = OwnedServe::spawn(&root);
    let mut disc = profile::read_discovery(&root).expect("discovery");
    drop(serve);
    std::thread::sleep(Duration::from_millis(200));
    disc.profile_id = Uuid::new_v4();
    write_discovery(&root, &disc);

    // Discovery profile_id no longer matches profile.json → profile_error before TLS.
    let obs = try_attach(&root).await;
    assert_eq!(obs.state, AttachState::ProfileError);
    assert_eq!(obs.code.as_deref(), Some("profile_mismatch"));
}

#[test]
fn v4_unit_incompatible_and_stale_mapping() {
    let major = ClientError::api("protocol_major_incompatible", "major");
    assert_eq!(
        map_connect_error(&major, true).state,
        AttachState::Incompatible
    );
    let minor = ClientError::api("protocol_minor_unsupported", "minor");
    assert_eq!(
        map_connect_error(&minor, true).state,
        AttachState::Incompatible
    );
    let stale = ClientError::api("transport_interrupted", "down");
    assert_eq!(map_connect_error(&stale, true).state, AttachState::Stale);
}

fn write_discovery(root: &std::path::Path, discovery: &Discovery) {
    let path = root.join("runtime").join("endpoint.json");
    let bytes = serde_json::to_vec_pretty(discovery).unwrap();
    #[cfg(windows)]
    {
        if apollo_client::profile::win::write_protected_file(&path, &bytes).is_err() {
            fs::write(&path, &bytes).expect("rewrite discovery");
        }
    }
    #[cfg(not(windows))]
    {
        fs::write(&path, &bytes).expect("rewrite discovery");
    }
}
