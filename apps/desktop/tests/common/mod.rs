#![allow(dead_code)]

pub mod api_fixture;
pub mod browser;
pub mod mock_status;
pub mod native;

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
static STARTUP_DEADLINE_STUB: OnceLock<PathBuf> = OnceLock::new();

pub fn apollo_exe() -> PathBuf {
    APOLLO_EXE.get_or_init(resolve_apollo_exe).clone()
}

pub fn desktop_exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_apollo"))
}

/// Runner image that stays alive without writing discovery (startup deadline tests).
pub fn startup_deadline_stub_exe() -> PathBuf {
    STARTUP_DEADLINE_STUB
        .get_or_init(|| PathBuf::from(env!("CARGO_BIN_EXE_startup-deadline-stub")))
        .clone()
}

/// The CLI a qualifying run staged, with its digest (`scripts/windows_verify.py`).
const QUALIFIED_EXE: &str = "APOLLO_TEST_APOLLO_EXE";
const QUALIFIED_SHA256: &str = "APOLLO_TEST_APOLLO_SHA256";

/// A qualifying run names the CLI it built for this source and its digest, so a stale sibling
/// such as a feature build left in `target/debug` cannot be picked up. A local run without them
/// keeps the sibling, and says so.
fn resolve_apollo_exe() -> PathBuf {
    match (
        std::env::var_os(QUALIFIED_EXE),
        std::env::var(QUALIFIED_SHA256),
    ) {
        (Some(exe), Ok(expected)) => return qualified_apollo_exe(PathBuf::from(exe), &expected),
        (None, Err(std::env::VarError::NotPresent)) => {}
        _ => panic!("{QUALIFIED_EXE} and {QUALIFIED_SHA256} must be set together"),
    }
    let exe = unqualified_apollo_exe();
    eprintln!("apollo-runner.exe provenance: unqualified local run ({QUALIFIED_EXE} not set)");
    exe
}

fn qualified_apollo_exe(exe: PathBuf, expected: &str) -> PathBuf {
    let bytes = fs::read(&exe).unwrap_or_else(|e| panic!("{QUALIFIED_EXE}: {e}"));
    let actual = apollo_core::sources::sha256_hex(&bytes);
    assert_eq!(
        actual,
        expected.to_ascii_lowercase(),
        "{QUALIFIED_EXE} does not match the digest this run recorded"
    );
    exe
}

fn unqualified_apollo_exe() -> PathBuf {
    if let Some(parent) = desktop_exe().parent() {
        let beside = parent.join("apollo-runner.exe");
        if beside.is_file() {
            return beside;
        }
    }
    build_apollo_cli()
}

fn build_apollo_cli() -> PathBuf {
    let build = Command::new(env!("CARGO"))
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .env("CARGO_INCREMENTAL", "0")
        .args([
            "build",
            "--locked",
            "-j",
            "1",
            "-p",
            "apollo-cli",
            "--bin",
            "apollo-runner",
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
        .filter(|m| m["reason"] == "compiler-artifact" && m["target"]["name"] == "apollo-runner")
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

/// Stage `apollo-runner.exe` and `apollo.exe` under `bundle_dir`.
pub fn stage_portable_bundle(bundle_dir: &Path) {
    fs::create_dir_all(bundle_dir).expect("bundle dir");
    copy_file(&apollo_exe(), &bundle_dir.join("apollo-runner.exe"));
    copy_file(&desktop_exe(), &bundle_dir.join("apollo.exe"));
}

/// Temporary directory that ends every process started from an executable inside it.
///
/// Runners are detached by design, so this also cleans up when an assertion fails first.
pub struct TestDir(Option<TempDir>);

impl TestDir {
    pub fn new() -> Self {
        Self(Some(TempDir::new().unwrap()))
    }

    pub fn path(&self) -> &Path {
        self.0.as_ref().unwrap().path()
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        native::terminate_processes_under(self.path());
        // WebView2 releases its files shortly after its host job ends.
        let path = self.0.take().unwrap().keep();
        let deadline = Instant::now() + Duration::from_secs(10);
        while fs::remove_dir_all(&path).is_err() && path.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

pub fn vietnamese_bundle_parent(dir: &TestDir) -> PathBuf {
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

pub async fn prepare_profile_root(name: &str) -> (TestDir, PathBuf) {
    let dir = TestDir::new();
    let root = dir.path().join(name);
    prepare_profile(&root).await;
    (dir, root)
}

/// Let the service create a valid profile at `root` with its workspace chosen, then stop it.
pub async fn prepare_profile(root: &Path) {
    let service = start_service(root).await.unwrap();
    choose_default_workspace(&service);
    shutdown_service(service).await;
}

/// As `choose_default_workspace`, for a runner in another process.
pub async fn choose_default_workspace_through(client: &apollo_client::connect::ApiClient) {
    let status = client.documents_get("/v1/workspace").await.unwrap().data;
    if status["binding_rev"] != 0 {
        return;
    }
    let body = serde_json::json!({
        "target": { "kind": "portable_default" },
        "mode": "create",
        "expected_binding_rev": 0,
    });
    client
        .documents_post("/v1/workspace/select", Some("test:first-use"), Some(&body))
        .await
        .expect("choose the portable default workspace");
}

/// The answer to the first-use confirmation (documents contract 4.3), for scenes that open after
/// it. A profile that already has a workspace keeps it.
pub fn choose_default_workspace(service: &RunningService) {
    use apollo_core::documents::{SelectMode, SelectWorkspace, WorkspaceTarget};
    if service
        .workspaces
        .status()
        .expect("workspace status")
        .binding_rev
        > 0
    {
        return;
    }
    let select = SelectWorkspace {
        target: WorkspaceTarget::PortableDefault,
        mode: SelectMode::Create,
        expected_binding_rev: 0,
    };
    service
        .workspaces
        .select("test:first-use", &select)
        .expect("choose the portable default workspace");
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

pub async fn shutdown_service(service: RunningService) {
    tokio::time::timeout(Duration::from_secs(10), service.shutdown())
        .await
        .expect("shutdown deadline")
        .expect("shutdown ok");
}

/// Ask the runner on `root` to stop. `TestDir` ends whatever does not answer.
pub async fn shutdown_root(root: &Path) {
    let _ = Command::new(apollo_exe())
        .arg("--data-dir")
        .arg(root)
        .args(["shutdown", "--timeout-secs", "10"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}
