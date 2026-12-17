#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use apollo_client::profile;
use apollo_core::wire::Discovery;
use apollo_service::bootstrap::{start_service, RunningService};
use tempfile::TempDir;
use uuid::Uuid;

static APOLLO_EXE: OnceLock<PathBuf> = OnceLock::new();

pub fn apollo_exe() -> PathBuf {
    APOLLO_EXE.get_or_init(resolve_apollo_exe).clone()
}

pub fn desktop_exe() -> PathBuf {
    if let Some(path) = option_env!("CARGO_BIN_EXE_apollo_desktop") {
        return PathBuf::from(path);
    }
    // Fallback when Cargo does not inject the bin path into this test target.
    let mut candidates = vec![
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/apollo-desktop.exe"),
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/apollo_desktop.exe"),
    ];
    if let Ok(dir) = std::env::var("CARGO_TARGET_DIR") {
        candidates.insert(0, PathBuf::from(dir).join("debug/apollo-desktop.exe"));
    }
    candidates
        .into_iter()
        .find(|p| p.is_file())
        .unwrap_or_else(build_desktop_exe)
}

fn build_desktop_exe() -> PathBuf {
    let build = Command::new(env!("CARGO"))
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .args([
            "build",
            "--locked",
            "-p",
            "apollo-desktop",
            "--bin",
            "apollo-desktop",
            "--message-format=json",
        ])
        .output()
        .expect("spawn cargo build apollo-desktop");
    assert!(
        build.status.success(),
        "build apollo-desktop failed: {}",
        String::from_utf8_lossy(&build.stderr)
    );
    build
        .stdout
        .split(|b| *b == b'\n')
        .filter_map(|line| serde_json::from_slice::<serde_json::Value>(line).ok())
        .filter(|m| m["reason"] == "compiler-artifact" && m["target"]["name"] == "apollo-desktop")
        .find_map(|m| m["executable"].as_str().map(PathBuf::from))
        .expect("apollo-desktop executable from cargo json")
}

fn resolve_apollo_exe() -> PathBuf {
    if let Some(parent) = desktop_exe().parent() {
        let beside = parent.join("apollo.exe");
        if beside.is_file() {
            return beside;
        }
    }
    build_apollo_cli()
}

fn build_apollo_cli() -> PathBuf {
    let build = Command::new(env!("CARGO"))
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .args([
            "build",
            "--locked",
            "-p",
            "apollo-cli",
            "--bin",
            "apollo",
            "--message-format=json",
        ])
        .output()
        .expect("spawn cargo build apollo");
    assert!(
        build.status.success(),
        "build apollo failed: {}\n{}",
        String::from_utf8_lossy(&build.stderr),
        String::from_utf8_lossy(&build.stdout)
    );
    build
        .stdout
        .split(|b| *b == b'\n')
        .filter_map(|line| serde_json::from_slice::<serde_json::Value>(line).ok())
        .filter(|m| m["reason"] == "compiler-artifact" && m["target"]["name"] == "apollo")
        .find_map(|m| m["executable"].as_str().map(PathBuf::from))
        .expect("apollo executable from cargo json")
}

pub fn copy_file(src: &Path, dst: &Path) {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::copy(src, dst)
        .unwrap_or_else(|e| panic!("copy {} -> {}: {e}", src.display(), dst.display()));
}

/// Stage `apollo.exe` + `apollo-desktop.exe` (+ WebView2Loader when found) under `bundle_dir`.
pub fn stage_portable_bundle(bundle_dir: &Path) {
    fs::create_dir_all(bundle_dir).expect("bundle dir");
    copy_file(&apollo_exe(), &bundle_dir.join("apollo.exe"));
    copy_file(&desktop_exe(), &bundle_dir.join("apollo-desktop.exe"));
    if let Some(loader) = find_webview2_loader() {
        copy_file(&loader, &bundle_dir.join("WebView2Loader.dll"));
    }
}

pub fn find_webview2_loader() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("APOLLO_WEBVIEW2_LOADER") {
        let path = PathBuf::from(p);
        if path.is_file() {
            return Some(path);
        }
    }
    let wpt = PathBuf::from(
        r"C:\Program Files (x86)\Windows Kits\10\Windows Performance Toolkit\WebView2Loader.dll",
    );
    if wpt.is_file() {
        return Some(wpt);
    }
    let beside = desktop_exe().parent()?.join("WebView2Loader.dll");
    if beside.is_file() {
        return Some(beside);
    }
    None
}

pub fn vietnamese_bundle_parent(dir: &TempDir) -> PathBuf {
    let parent = dir.path().join("Apollo thử nghiệm");
    fs::create_dir_all(&parent).unwrap();
    parent.join("apollo-v1.0.0")
}

pub fn wait_for_discovery(root: &Path, timeout: Duration) {
    wait_for_discovery_after(root, None, timeout);
}

pub fn wait_for_discovery_after(root: &Path, prev: Option<uuid::Uuid>, timeout: Duration) {
    let path = root.join("runtime").join("endpoint.json");
    let start = Instant::now();
    while start.elapsed() < timeout {
        if path.exists() {
            if let Ok(disc) = profile::read_discovery(root) {
                let fresh = prev.map(|p| p != disc.instance_id).unwrap_or(true);
                if fresh {
                    return;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("discovery not published within {timeout:?}");
}

pub struct OwnedServe(Child);

impl OwnedServe {
    pub fn spawn(root: &Path) -> Self {
        let child = Command::new(apollo_exe())
            .args(["serve", "--data-dir"])
            .arg(root)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn apollo serve");
        wait_for_discovery(root, Duration::from_secs(30));
        Self(child)
    }
}

impl Drop for OwnedServe {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub async fn prepare_profile_root(name: &str) -> (TempDir, PathBuf) {
    let dir = TempDir::new().unwrap();
    let root = dir.path().join(name);
    let service = start_service(&root).await.unwrap();
    shutdown_service(service).await;
    (dir, root)
}

pub fn profile_id_from_root(root: &Path) -> Uuid {
    #[derive(serde::Deserialize)]
    struct StoredProfile {
        profile_id: Uuid,
    }
    let bytes = std::fs::read(root.join("profile.json")).expect("profile.json");
    serde_json::from_slice::<StoredProfile>(&bytes)
        .expect("parse profile.json")
        .profile_id
}

pub fn write_protected_discovery(root: &Path, disc: &Discovery) {
    let bytes = serde_json::to_vec_pretty(disc).expect("serialize discovery");
    let path = root.join("runtime").join("endpoint.json");
    apollo_client::profile::win::write_protected_file(&path, &bytes)
        .expect("protected discovery write");
}

pub fn run_desktop_stdout(desktop: &Path, cwd: &Path) -> (i32, String) {
    let out = Command::new(desktop)
        .current_dir(cwd)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .expect("spawn apollo-desktop");
    let code = out.status.code().unwrap_or(-1);
    (code, String::from_utf8_lossy(&out.stdout).into_owned())
}

pub async fn shutdown_service(service: RunningService) {
    tokio::time::timeout(Duration::from_secs(10), service.shutdown())
        .await
        .expect("shutdown deadline")
        .expect("shutdown ok");
}

pub async fn shutdown_root(root: &Path) {
    let mut child = match Command::new(apollo_exe())
        .args(["shutdown", "--data-dir", "--timeout-secs", "10"])
        .arg(root)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(_) => return,
    };
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(20) {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => return,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}
