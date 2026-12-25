#![cfg(windows)]
//! X1.2 offline qualification of the service-owned Codex CLI adapter (`cli:codex`).
//!
//! The synthetic `apollo-codex-fixture` is copied into a per-test directory and launched on the
//! production path (`CodexCliAdapter`, Job Object supervision, `may_dispatch` authority). It
//! covers EX-05 (recovery with real process trees), EX-08 (account continuity), EX-09 (zero
//! spawns before `may_dispatch`) and EX-10 (isolation, minimal environment, outcomes, cleanup).
//! No real Codex binary, account or network is used.

mod exec_support;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use apollo_client::{ApiClient, ClientError};
use apollo_core::execution::{
    AccountIdentity, AdapterKind, CapabilityState, ControlVerification, ExecutionSelection,
    MeasurementStatus, ProfileBounds, ProfileStatus, PutDestinationApproval, PutExecutionProfile,
    ReadinessState, SignInState, UsageStatus,
};
use apollo_core::sources::sha256_hex;
use apollo_core::wire::{Admission, RunState, Snapshot, Submit};
use apollo_service::bootstrap::{start_service_with_metrics, ListenerMetrics, RunningService};
use apollo_service::execution::cli_boundary::{
    QualifiedBuild, RegistryHive, RegistryKey, HOST_CLASS, SYNTHETIC_FIXTURE_EVIDENCE,
};
use apollo_service::execution::codex::{
    CodexCliAdapter, CodexCliConfig, ACCOUNT_CLASS, ALLOWED_ENV_KEYS, BOUNDARY_REVISION,
    FIXTURE_PIN_ENV, POLICY_REGISTRY_KEY,
};
use apollo_service::execution::{
    AdapterRegistry, DispatchPoint, ExecutionAdapter, ExecutionBarriers, ExecutionRuntime,
    ProbeInput,
};
use apollo_service::executor::ExecutorConfig;
use apollo_service::runtime::{Clock, ManualClock};
use apollo_service::store::StateStore;
use base64::Engine as _;
use chrono::{Duration as ChronoDuration, Utc};
use exec_support::{
    outcome_reason, probe_wait_for_run_deadline, receipt, shutdown_service_bounded,
    wait_for_run_bounded, wait_until, wait_until_for, Barrier, WaitForRunDeadline, NEW, OLD,
    PROJECT,
};
use tempfile::TempDir;
use uuid::Uuid;

const CODEX: AdapterKind = AdapterKind::CliCodex;
const PROFILE: &str = "codex";
const ACCOUNT_A: &str = "fixture-account-a";
const ACCOUNT_B: &str = "fixture-account-b";
const FIXTURE_VERSION: &str = "apollo-codex-fixture 1.0.0";
const OLD_MD: &[u8] = b"# Policy v1\n\nRetention: 30 days\nTransport: TLS 1.2\n";
const NEW_MD: &[u8] = b"# Policy v2\n\nRetention: 90 days\nTransport: TLS 1.3\n";

const X12_WAIT_FOR_RUN: Duration = Duration::from_secs(240);
const X12_SERVICE_SHUTDOWN: Duration = Duration::from_secs(120);
const X12_SERVICE_RESTART: Duration = Duration::from_secs(120);
const X12_CHILD_REAP: Duration = Duration::from_secs(30);
const X12_STALL_QUAL: Duration = Duration::from_millis(800);

// ---------------------------------------------------------------------------------------------
// Fixture installation and audit logs
// ---------------------------------------------------------------------------------------------

#[derive(Clone)]
struct Fixture {
    bin: PathBuf,
    exe: PathBuf,
    codex_home: PathBuf,
    user_profile: PathBuf,
    /// Managed-policy directory the adapter observes; absent unless a test creates it.
    policy_dir: PathBuf,
    /// Test-only pin: SHA-256 of the installed fixture image.
    pin: String,
}

#[derive(Debug, Default)]
struct Invocation {
    pid: u32,
    cwd: String,
    args: Vec<String>,
    env: Vec<String>,
    violations: Vec<String>,
}

impl Fixture {
    fn install(base: &Path) -> Self {
        let bin = base.join("codex-bin");
        std::fs::create_dir_all(&bin).unwrap();
        let exe = bin.join("codex.exe");
        std::fs::copy(env!("CARGO_BIN_EXE_apollo-codex-fixture"), &exe).unwrap();
        let codex_home = base.join("codex-home");
        std::fs::create_dir_all(&codex_home).unwrap();
        std::fs::write(codex_home.join("config.toml"), b"model = \"fixture\"\n").unwrap();
        let user_profile = base.join("user-profile");
        std::fs::create_dir_all(&user_profile).unwrap();
        let pin = sha256_hex(&std::fs::read(&exe).unwrap());
        let fixture = Self {
            bin,
            exe,
            codex_home,
            user_profile,
            policy_dir: base.join("program-data").join("OpenAI").join("Codex"),
            pin,
        };
        fixture.scenario("ok");
        fixture
    }

    fn configure(&self, scenario: &str, signed_in: bool, account: Option<&str>, version: &str) {
        std::fs::write(
            self.bin.join("fixture.conf"),
            format!(
                "scenario={scenario}\nsigned_in={signed_in}\naccount={}\nversion={version}\n",
                account.unwrap_or("")
            ),
        )
        .unwrap();
    }

    fn scenario(&self, scenario: &str) {
        self.configure(scenario, true, Some(ACCOUNT_A), "");
    }

    /// Appends one `key=value` line to `fixture.conf`.
    fn append_conf(&self, line: &str) {
        let conf = self.bin.join("fixture.conf");
        let mut text = std::fs::read_to_string(&conf).unwrap();
        text.push_str(line);
        text.push('\n');
        std::fs::write(conf, text).unwrap();
    }

    fn config(&self) -> CodexCliConfig {
        CodexCliConfig {
            executable: Some(self.exe.clone()),
            codex_home: Some(self.codex_home.clone()),
            user_profile: Some(self.user_profile.clone()),
            managed_policy_dir: Some(self.policy_dir.clone()),
            policy_registry: Vec::new(),
            qualified_fixture_image_sha256: Some(self.pin.clone()),
        }
    }

    /// `%ProgramData%` for a service process, so its policy directory is the fixture's.
    fn program_data(&self) -> PathBuf {
        self.policy_dir
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf()
    }

    /// What a service process configured from its environment observes: the fixture's policy
    /// directory and the host's policy registry keys.
    fn service_config(&self) -> CodexCliConfig {
        let key = |hive| RegistryKey {
            hive,
            subkey: POLICY_REGISTRY_KEY.to_string(),
        };
        CodexCliConfig {
            policy_registry: vec![
                key(RegistryHive::LocalMachine),
                key(RegistryHive::CurrentUser),
            ],
            ..self.config()
        }
    }

    /// Makes `--version` answer only after `ms`, so a probe holds the image meanwhile.
    fn slow_version(&self, ms: u64) {
        let conf = self.bin.join("fixture.conf");
        let mut text = std::fs::read_to_string(&conf).unwrap();
        text.push_str(&format!("version_delay_ms={ms}\n"));
        std::fs::write(conf, text).unwrap();
    }

    /// Every fixture process started so far, whatever its mode.
    fn invocation_count(&self) -> usize {
        self.log_files("").len()
    }

    fn log_files(&self, prefix: &str) -> Vec<String> {
        std::fs::read_dir(self.bin.join("log"))
            .map(|rd| {
                rd.filter_map(Result::ok)
                    .filter(|e| e.file_name().to_string_lossy().starts_with(prefix))
                    .filter_map(|e| std::fs::read_to_string(e.path()).ok())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn invocations(&self, mode: &str) -> Vec<Invocation> {
        self.log_files(&format!("{mode}-"))
            .iter()
            .filter_map(|text| parse_invocation(text))
            .collect()
    }

    fn exec_for(&self, run_id: Uuid) -> Vec<Invocation> {
        let dir = format!("exec-{run_id}");
        self.invocations("exec")
            .into_iter()
            .filter(|i| i.cwd.ends_with(&dir))
            .collect()
    }

    /// `(breakaway outcome, grandchild pid)` recorded by each `grandchild` scenario run.
    fn grandchildren(&self) -> Vec<(String, u32)> {
        self.log_files("spawn-")
            .iter()
            .filter_map(|text| {
                let mut breakaway = None;
                let mut pid = None;
                for line in text.lines() {
                    match line.split_once('=') {
                        Some(("breakaway", v)) => breakaway = Some(v.to_string()),
                        Some(("grandchild_pid", v)) => pid = v.parse().ok(),
                        _ => {}
                    }
                }
                Some((breakaway?, pid?))
            })
            .collect()
    }

    /// Digest of everything under the Codex auth home (must never change).
    fn home_digest(&self) -> String {
        tree_digest(&self.codex_home)
    }
}

fn parse_invocation(text: &str) -> Option<Invocation> {
    let mut inv = Invocation::default();
    for line in text.lines() {
        let (key, value) = line.split_once('=')?;
        match key {
            "pid" => inv.pid = value.parse().ok()?,
            "cwd" => inv.cwd = value.to_string(),
            "arg" => inv.args.push(value.to_string()),
            "env" => inv.env.push(value.to_string()),
            "violation" => inv.violations.push(value.to_string()),
            _ => {}
        }
    }
    (inv.pid != 0).then_some(inv)
}

fn tree_digest(root: &Path) -> String {
    let mut entries = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().filter_map(Result::ok) {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let rel = path.strip_prefix(root).unwrap().display().to_string();
                entries.push(format!(
                    "{rel}:{}",
                    sha256_hex(&std::fs::read(&path).unwrap())
                ));
            }
        }
    }
    entries.sort();
    sha256_hex(entries.join("\n").as_bytes())
}

fn assert_minimal_env(inv: &Invocation) {
    assert!(inv.violations.is_empty(), "fixture violations: {inv:?}");
    for key in &inv.env {
        assert!(
            ALLOWED_ENV_KEYS
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(key)),
            "unexpected child env key {key}"
        );
        assert!(!key.to_ascii_uppercase().starts_with("APOLLO_"));
    }
}

// ---------------------------------------------------------------------------------------------
// Windows process helpers
// ---------------------------------------------------------------------------------------------

fn alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    // SAFETY: plain Win32 calls on a handle owned and closed within this function.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(handle, &mut code);
        CloseHandle(handle);
        ok != 0 && code == STILL_ACTIVE as u32
    }
}

/// An extra handle to a run's Job Object: while it is open, kill-on-close cannot fire, which
/// models a process tree whose absence cannot be proven after a service crash.
struct HeldJob(windows_sys::Win32::Foundation::HANDLE);

// SAFETY: a job handle is a process-wide kernel handle usable from any thread.
unsafe impl Send for HeldJob {}

impl HeldJob {
    fn open(run_id: Uuid) -> Option<Self> {
        // 0x0004 is JOB_OBJECT_QUERY.
        Self::open_with(run_id, 0x0004)
    }

    fn open_with(run_id: Uuid, access: u32) -> Option<Self> {
        use windows_sys::Win32::System::JobObjects::OpenJobObjectW;
        let name: Vec<u16> = format!("Local\\apollo-exec-{run_id}")
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: `name` is a NUL-terminated UTF-16 string.
        let handle = unsafe { OpenJobObjectW(access, 0, name.as_ptr()) };
        (!handle.is_null()).then_some(Self(handle))
    }
}

/// A process this test spawned and owns: dropping it kills and reaps it, so a failing assertion
/// between the join and the explicit reap cannot leave a suspended child behind.
struct OwnedChild(Child);

impl std::ops::Deref for OwnedChild {
    type Target = Child;
    fn deref(&self) -> &Child {
        &self.0
    }
}

impl std::ops::DerefMut for OwnedChild {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.0
    }
}

impl Drop for OwnedChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Joins a suspended process to a run's job after teardown terminated it. The test's own job
/// handle closes before returning, so only the adapter's handle keeps the member's job alive.
///
/// Immediately after `TerminateJobObject`, `AssignProcessToJobObject` can fail with Win32 error 5
/// (`ERROR_ACCESS_DENIED`) for a few milliseconds while the job finishes terminating, so that one
/// error is retried within a bounded budget. Any other error, or the exhausted budget, returns
/// `Err` with the last Win32 code instead of panicking inside the service's teardown thread, and
/// the spawned child is killed and reaped on every failure path.
fn join_late_member(run_id: Uuid) -> Result<OwnedChild, String> {
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ACCESS_DENIED};
    use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
    const CREATE_SUSPENDED: u32 = 0x0000_0004;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const BUDGET: Duration = Duration::from_secs(2);
    // JOB_OBJECT_ASSIGN_PROCESS | JOB_OBJECT_QUERY.
    let held = HeldJob::open_with(run_id, 0x0001 | 0x0004)
        .ok_or_else(|| "late member: the run job cannot be opened".to_string())?;
    let system_root = std::env::var_os("SystemRoot")
        .ok_or_else(|| "late member: SystemRoot unset".to_string())?;
    let mut child = Command::new(Path::new(&system_root).join(r"System32\cmd.exe"))
        .args(["/d", "/c", "exit"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW)
        .spawn()
        .map_err(|err| format!("late member: spawn failed: {err}"))?;
    let started = Instant::now();
    let mut attempts = 0u32;
    loop {
        attempts += 1;
        // SAFETY: both handles are valid for the duration of the call.
        let assigned = unsafe { AssignProcessToJobObject(held.0, child.as_raw_handle() as _) };
        if assigned != 0 {
            return Ok(OwnedChild(child));
        }
        // SAFETY: reads the calling thread's last error immediately after the failed call.
        let code = unsafe { GetLastError() };
        if code != ERROR_ACCESS_DENIED || started.elapsed() >= BUDGET {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "late member: AssignProcessToJobObject failed with Win32 error {code} after {attempts} attempt(s) in {:?}",
                started.elapsed()
            ));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

impl Drop for HeldJob {
    fn drop(&mut self) {
        // SAFETY: closes the handle opened in `open` exactly once.
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

async fn reap_child_bounded(child: &mut Child, phase: &str, timeout: Duration) {
    if child.try_wait().ok().flatten().is_none() {
        child.kill().expect("kill owned child for reap");
    }
    wait_until_for(&format!("{phase}.reap"), timeout, || {
        matches!(child.try_wait(), Ok(Some(_)))
    })
    .await;
}

async fn wait_all_dead(pids: &[u32]) {
    wait_until("process tree gone", || pids.iter().all(|pid| !alive(*pid))).await;
}

// ---------------------------------------------------------------------------------------------
// Service rig
// ---------------------------------------------------------------------------------------------

async fn start_service(
    root: &Path,
    adapter: &Arc<CodexCliAdapter>,
    barrier: Option<Arc<Barrier>>,
    clock: Option<ManualClock>,
) -> RunningService {
    let mut registry = AdapterRegistry::default();
    registry.register(adapter.clone());
    start_service_with_metrics(
        root,
        ListenerMetrics {
            clock: clock.map(|c| Arc::new(c) as Arc<dyn Clock>),
            executor_config: ExecutorConfig {
                execution: ExecutionRuntime {
                    adapters: registry,
                    barriers: barrier.map(|b| b as Arc<dyn ExecutionBarriers>),
                },
                ..ExecutorConfig::default()
            },
            ..ListenerMetrics::default()
        },
    )
    .await
    .expect("start service")
}

fn codex_profile(timeout_ms: Option<i64>) -> PutExecutionProfile {
    PutExecutionProfile {
        adapter_kind: CODEX,
        display_name: Some("Codex CLI".to_string()),
        role_label: None,
        connection_id: None,
        requested_model: None,
        budget_scope: None,
        bounds: timeout_ms.map(|timeout_ms| ProfileBounds {
            timeout_ms,
            ..ProfileBounds::default()
        }),
        enabled: None,
    }
}

fn approval(approved: bool) -> PutDestinationApproval {
    PutDestinationApproval {
        approved,
        data_controls_note: Some("synthetic fixture only".to_string()),
    }
}

struct CodexRig {
    _dir: TempDir,
    root: PathBuf,
    scope: PathBuf,
    fixture: Fixture,
    adapter: Arc<CodexCliAdapter>,
    barrier: Arc<Barrier>,
    clock: Option<ManualClock>,
    svc: Option<RunningService>,
    client: ApiClient,
}

impl CodexRig {
    async fn start(clock: Option<ManualClock>) -> Self {
        Self::start_with(clock, |_, _| {}).await
    }

    async fn start_with(
        clock: Option<ManualClock>,
        configure: impl FnOnce(&Fixture, &mut CodexCliConfig),
    ) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("data");
        let scope = dir.path().join("scope");
        std::fs::create_dir_all(&scope).unwrap();
        std::fs::write(scope.join("old.md"), OLD_MD).unwrap();
        std::fs::write(scope.join("new.md"), NEW_MD).unwrap();
        let fixture = Fixture::install(dir.path());
        let mut config = fixture.config();
        configure(&fixture, &mut config);
        let adapter = Arc::new(CodexCliAdapter::new(config));
        let barrier = Barrier::new();
        let svc = start_service(&root, &adapter, Some(barrier.clone()), clock.clone()).await;
        provision(&svc.store, &scope);
        let client = ApiClient::connect(&root).await.expect("connect");
        Self {
            _dir: dir,
            root,
            scope,
            fixture,
            adapter,
            barrier,
            clock,
            svc: Some(svc),
            client,
        }
    }

    fn store(&self) -> StateStore {
        self.svc.as_ref().expect("service").store.clone()
    }

    async fn ready(&self, profile_id: &str, timeout_ms: Option<i64>) -> ProfileStatus {
        self.client
            .put_execution_profile(profile_id, &codex_profile(timeout_ms))
            .await
            .expect("put profile");
        self.client
            .set_destination_approval(PROJECT, CODEX.canonical_destination(), &approval(true))
            .await
            .expect("approve destination");
        self.client
            .probe_profile(profile_id)
            .await
            .expect("probe")
            .data
    }

    async fn submit(&self, key: &str, profile_id: &str) -> Result<Admission, ClientError> {
        self.client
            .submit_task_selected(key, &submit_body(), &selection(profile_id))
            .await
            .map(|e| e.data)
    }

    async fn run(&self, key: &str, profile_id: &str) -> Snapshot {
        let adm = self.submit(key, profile_id).await.expect("admit");
        self.client.wait_for_run(adm.run_id).await.expect("wait")
    }

    async fn restart(&mut self) {
        if let Some(svc) = self.svc.take() {
            svc.shutdown().await.expect("shutdown");
        }
        self.barrier = Barrier::new();
        let svc = start_service(
            &self.root,
            &self.adapter,
            Some(self.barrier.clone()),
            self.clock.clone(),
        )
        .await;
        self.svc = Some(svc);
        self.client = ApiClient::connect(&self.root).await.expect("reconnect");
    }

    async fn shutdown(mut self) {
        if let Some(svc) = self.svc.take() {
            svc.shutdown().await.expect("shutdown");
        }
    }

    async fn shutdown_bounded(mut self, phase: &str, timeout: Duration) {
        if let Some(svc) = self.svc.take() {
            shutdown_service_bounded(svc, phase, timeout).await;
        }
    }

    async fn restart_bounded(&mut self, phase: &str, timeout: Duration) {
        if let Some(svc) = self.svc.take() {
            shutdown_service_bounded(svc, &format!("{phase}.shutdown"), timeout).await;
        }
        self.barrier = Barrier::new();
        let svc = start_service(
            &self.root,
            &self.adapter,
            Some(self.barrier.clone()),
            self.clock.clone(),
        )
        .await;
        self.svc = Some(svc);
        self.client = ApiClient::connect(&self.root).await.expect("reconnect");
    }

    fn per_run_dirs(&self) -> Vec<String> {
        per_run_dirs(&self.root)
    }

    fn task_count(&self) -> i64 {
        self.store()
            .with_connection(|c| Ok(c.query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))?))
            .unwrap()
    }

    fn artifact_count(&self) -> i64 {
        self.store()
            .with_connection(|c| {
                Ok(c.query_row("SELECT COUNT(*) FROM run_artifacts", [], |r| r.get(0))?)
            })
            .unwrap()
    }
}

fn provision(store: &StateStore, scope: &Path) {
    store
        .register_fixture_project_with_scope(PROJECT, scope)
        .unwrap();
    for (id, file) in [(OLD, "old.md"), (NEW, "new.md")] {
        store
            .register_fixture_source(PROJECT, id, Some(file))
            .unwrap();
    }
}

fn submit_body() -> Submit {
    Submit {
        project_id: PROJECT.to_string(),
        goal: "Compare policy revisions".to_string(),
        source_ids: vec![OLD.to_string(), NEW.to_string()],
    }
}

fn selection(profile_id: &str) -> ExecutionSelection {
    ExecutionSelection {
        profile_id: profile_id.to_string(),
        profile_revision: None,
    }
}

fn per_run_dirs(root: &Path) -> Vec<String> {
    std::fs::read_dir(root.join("tmp"))
        .map(|rd| {
            rd.filter_map(Result::ok)
                .map(|e| e.file_name().to_string_lossy().to_string())
                .filter(|n| n.starts_with("exec-"))
                .collect()
        })
        .unwrap_or_default()
}

fn reconciliation_required(snapshot: &Snapshot) -> bool {
    snapshot
        .outcome
        .as_ref()
        .is_some_and(|o| o.reconciliation_required)
}

fn slot_held(store: &StateStore, run_id: Uuid) -> i64 {
    store
        .with_connection(|c| {
            Ok(c.query_row(
                "SELECT slot_held FROM exec_usage_reservations WHERE run_id = ?1",
                [run_id.to_string()],
                |r| r.get(0),
            )?)
        })
        .unwrap()
}

fn exec_pid(fixture: &Fixture, run_id: Uuid) -> u32 {
    let runs = fixture.exec_for(run_id);
    assert_eq!(runs.len(), 1, "exactly one exec for {run_id}");
    runs[0].pid
}

// ---------------------------------------------------------------------------------------------
// EX-10: success path, isolation, minimal environment and reconnect
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ex10_codex_fixture_publishes_verified_report_from_isolated_minimal_env() {
    let mut rig = CodexRig::start(None).await;
    let home_before = rig.fixture.home_digest();
    let scope_before = tree_digest(&rig.scope);

    // Operator API: profile PUT is idempotent for identical settings.
    let first = rig
        .client
        .put_execution_profile(PROFILE, &codex_profile(None))
        .await
        .unwrap()
        .data;
    assert_eq!(first.profile_revision, 1);
    assert_eq!(first.destination_id, CODEX.canonical_destination());
    assert!(!first.credential_configured);
    let again = rig
        .client
        .put_execution_profile(PROFILE, &codex_profile(None))
        .await
        .unwrap()
        .data;
    assert_eq!(again, first, "identical PUT keeps the active revision");
    let mut out_of_range = codex_profile(None);
    out_of_range.bounds = Some(ProfileBounds {
        max_output_tokens: Some(0),
        ..ProfileBounds::default()
    });
    let err = rig
        .client
        .put_execution_profile(PROFILE, &out_of_range)
        .await
        .unwrap_err();
    assert_eq!(err.code(), "invalid_request");
    out_of_range.bounds = Some(ProfileBounds {
        sub_caps: Some(apollo_core::execution::ProfileSubCaps {
            max_concurrency: Some(17),
            ..Default::default()
        }),
        ..ProfileBounds::default()
    });
    let err = rig
        .client
        .put_execution_profile(PROFILE, &out_of_range)
        .await
        .unwrap_err();
    assert_eq!(err.code(), "invalid_request");
    let err = rig
        .client
        .set_destination_approval("ghost", CODEX.canonical_destination(), &approval(true))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "not_found");

    let status = rig.ready(PROFILE, None).await;
    assert_eq!(status.readiness_state, ReadinessState::Fresh);
    assert_eq!(status.capability_state, CapabilityState::Ready);
    assert_eq!(status.sign_in_state, SignInState::SignedIn);
    assert_eq!(status.adapter_version.as_deref(), Some(FIXTURE_VERSION));
    assert_eq!(
        status.account_identity,
        AccountIdentity::verified(sha256_hex(ACCOUNT_A.as_bytes()))
    );
    assert_eq!(
        status.required_controls.first_unproven(CODEX),
        None,
        "qualified fixture proves every required control"
    );
    assert_eq!(rig.adapter.dispatch_count(), 0, "probe never dispatches");
    assert!(rig.fixture.invocations("exec").is_empty());
    // Probes run only in an empty scratch directory, never in the project or data root.
    for mode in ["version", "login", "doctor"] {
        let probes = rig.fixture.invocations(mode);
        assert!(!probes.is_empty(), "{mode} probe ran");
        for probe in probes {
            assert!(probe.cwd.contains("apollo-codex-probe-"), "{probe:?}");
            assert_minimal_env(&probe);
        }
    }

    let snap = rig.run("x12.ok", PROFILE).await;
    assert_eq!(snap.state, RunState::Succeeded, "{snap:?}");
    let run_id = snap.run_id;
    let outcome = snap.outcome.as_ref().unwrap();
    assert!(!outcome.checks.is_empty());
    assert!(
        outcome.checks.iter().all(|c| c.status == "passed"),
        "{:?}",
        outcome.checks
    );
    let report = outcome.report.clone().expect("verified report");
    let content = rig
        .client
        .get_artifact(run_id, report.ref_id)
        .await
        .unwrap()
        .data;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&content.bytes)
        .unwrap();
    assert_eq!(Some(sha256_hex(&bytes)), report.sha256);
    let markdown = String::from_utf8(bytes).unwrap();
    assert!(markdown.starts_with("# Comparison Report"));
    assert!(markdown.contains("+ [L3] Retention: 90 days"));

    let r = receipt(&snap).expect("execution receipt");
    assert_eq!(r.profile_id, PROFILE);
    assert_eq!(r.resolved.adapter_version.as_deref(), Some(FIXTURE_VERSION));
    assert_eq!(
        r.account_identity,
        AccountIdentity::verified(sha256_hex(ACCOUNT_A.as_bytes()))
    );
    assert_eq!(
        r.controls.working_dir_isolated,
        ControlVerification::Verified
    );
    assert_eq!(r.controls.env_minimized, ControlVerification::Verified);
    assert_eq!(r.usage.measurement_status, MeasurementStatus::Reported);

    // Exactly one exec, in the per-run directory, with only allowlisted environment keys.
    let exec = rig.fixture.exec_for(run_id);
    assert_eq!(exec.len(), 1);
    let expected_dir = rig.root.join("tmp").join(format!("exec-{run_id}"));
    assert_eq!(
        exec[0].cwd.to_ascii_lowercase(),
        expected_dir.display().to_string().to_ascii_lowercase()
    );
    assert_minimal_env(&exec[0]);
    for flag in [
        "--json",
        "--ephemeral",
        "--ignore-user-config",
        "--ignore-rules",
    ] {
        assert!(exec[0].args.iter().any(|a| a == flag), "{flag}");
    }
    assert_eq!(rig.adapter.dispatch_count(), 1);
    assert!(rig.adapter.active_pids(run_id).is_empty());
    assert!(rig.adapter.confirm_absent(run_id));
    wait_until("per-run dir removed", || rig.per_run_dirs().is_empty()).await;
    assert!(!alive(exec[0].pid));
    assert_eq!(
        rig.fixture.home_digest(),
        home_before,
        "CODEX_HOME untouched"
    );
    assert_eq!(
        tree_digest(&rig.scope),
        scope_before,
        "project scope untouched"
    );

    // Reconnect after restart shows the same receipt and reopens the same report.
    rig.restart().await;
    let shown = rig.client.get_run(run_id).await.unwrap().data;
    assert_eq!(receipt(&shown), Some(r));
    let reopened = rig
        .client
        .get_artifact(run_id, report.ref_id)
        .await
        .unwrap()
        .data;
    assert_eq!(reopened.bytes, content.bytes);
    assert_eq!(
        rig.adapter.dispatch_count(),
        1,
        "restart never redispatches"
    );
    rig.shutdown().await;
}

// ---------------------------------------------------------------------------------------------
// EX-10: fail-closed outcomes and whole-tree cleanup
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ex10_tool_calls_bad_output_failures_and_timeouts_fail_closed() {
    let rig = CodexRig::start(None).await;
    rig.ready(PROFILE, None).await;
    rig.ready("codex-short", Some(1_000)).await;

    for (scenario, profile, reason) in [
        ("tool_call", PROFILE, "tool_call_rejected"),
        ("model_swap", PROFILE, "control_unverified"),
        ("managed", PROFILE, "control_unverified"),
        ("bad_json", PROFILE, "output_invalid"),
        ("fail", PROFILE, "provider_error"),
        ("timeout", "codex-short", "execution_timeout"),
    ] {
        rig.fixture.scenario(scenario);
        let snap = rig.run(&format!("x12.{scenario}"), profile).await;
        assert_eq!(snap.state, RunState::Failed, "{scenario}: {snap:?}");
        assert_eq!(outcome_reason(&snap).as_deref(), Some(reason), "{scenario}");
        assert!(
            snap.outcome.as_ref().unwrap().report.is_none(),
            "{scenario}"
        );
        let pid = exec_pid(&rig.fixture, snap.run_id);
        wait_all_dead(&[pid]).await;
        assert!(rig.adapter.confirm_absent(snap.run_id), "{scenario}");
    }
    assert_eq!(rig.artifact_count(), 0, "no failed run publishes a report");
    wait_until("per-run dirs removed", || rig.per_run_dirs().is_empty()).await;
    rig.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ex10_stop_kills_whole_tree_including_signal_ignoring_grandchild() {
    let rig = CodexRig::start(None).await;
    rig.ready(PROFILE, None).await;
    rig.fixture.scenario("grandchild");
    let adm = rig.submit("x12.stop", PROFILE).await.unwrap();
    wait_until("grandchild spawned", || {
        rig.fixture.grandchildren().len() == 1 && rig.fixture.exec_for(adm.run_id).len() == 1
    })
    .await;
    let (breakaway, grandchild) = rig.fixture.grandchildren().remove(0);
    assert_eq!(breakaway, "denied", "job forbids breakaway");
    let pids = [exec_pid(&rig.fixture, adm.run_id), grandchild];
    assert!(pids.iter().all(|pid| alive(*pid)));
    let tracked = rig.adapter.active_pids(adm.run_id);
    assert!(tracked.contains(&pids[0]), "adapter tracks the exec pid");
    assert!(!rig.adapter.confirm_absent(adm.run_id));

    rig.client.stop_run(adm.run_id).await.unwrap();
    let snap = rig.client.wait_for_run(adm.run_id).await.unwrap();
    assert_eq!(snap.state, RunState::Cancelled);
    assert_eq!(outcome_reason(&snap).as_deref(), Some("stop_requested"));
    wait_all_dead(&pids).await;
    assert!(rig.adapter.active_pids(adm.run_id).is_empty());
    assert!(rig.adapter.confirm_absent(adm.run_id));
    assert_eq!(rig.artifact_count(), 0);
    wait_until("per-run dir removed", || rig.per_run_dirs().is_empty()).await;
    rig.shutdown().await;
}

// ---------------------------------------------------------------------------------------------
// EX-09: rejections before may_dispatch start nothing
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ex09_readiness_approval_sign_in_and_control_rejections_spawn_nothing() {
    let clock = ManualClock::new(Utc::now());
    let rig = CodexRig::start(Some(clock.clone())).await;
    let dest = CODEX.canonical_destination();
    rig.client
        .put_execution_profile(PROFILE, &codex_profile(None))
        .await
        .unwrap();

    let reject = |key: &'static str, code: &'static str| {
        let rig = &rig;
        async move {
            let tasks = rig.task_count();
            let err = rig.submit(key, PROFILE).await.unwrap_err();
            assert_eq!(err.code(), code, "{key}");
            assert_eq!(rig.task_count(), tasks, "{key}: no task or run");
            assert_eq!(rig.adapter.dispatch_count(), 0, "{key}: zero dispatch");
            assert!(rig.fixture.invocations("exec").is_empty(), "{key}: no exec");
            assert!(rig.per_run_dirs().is_empty(), "{key}: no per-run files");
        }
    };

    // Unapproved destination, including an approval that exists only for another project.
    reject("x12.unapproved", "destination_not_approved").await;
    let other_scope = rig.scope.join("other");
    std::fs::create_dir_all(&other_scope).unwrap();
    rig.store()
        .register_fixture_project_with_scope("other", &other_scope)
        .unwrap();
    rig.client
        .set_destination_approval("other", dest, &approval(true))
        .await
        .unwrap();
    reject("x12.other_project", "destination_not_approved").await;
    rig.client
        .set_destination_approval(PROJECT, dest, &approval(true))
        .await
        .unwrap();

    // X1.5a: the Codex quota read is unqualified, starts no child and leaves readiness cold.
    let obs = rig.client.get_profile_quota(PROFILE).await.unwrap().data;
    assert_eq!(obs.status, apollo_core::quota::QuotaStatus::Unknown);
    assert_eq!(obs.reasons, ["codex_read_unqualified"]);
    assert!(rig.fixture.invocations("exec").is_empty());
    assert_eq!(rig.adapter.dispatch_count(), 0);

    // Never probed.
    reject("x12.cold", "readiness_unknown").await;

    // Signed out.
    rig.fixture.configure("ok", false, None, "");
    rig.client.probe_profile(PROFILE).await.unwrap();
    reject("x12.signed_out", "not_signed_in").await;

    // A real-looking Codex build is never trusted: its controls stay unverified.
    rig.fixture
        .configure("ok", true, Some(ACCOUNT_A), "codex-cli 0.172.0");
    let status = rig.client.probe_profile(PROFILE).await.unwrap().data;
    assert_eq!(status.capability_state, CapabilityState::Ready);
    assert_eq!(
        status.required_controls.non_interactive,
        ControlVerification::Unverified
    );
    reject("x12.unqualified", "control_unverified").await;

    // Incompatible version.
    rig.fixture
        .configure("ok", true, Some(ACCOUNT_A), "codex-cli 0.100.0");
    let status = rig.client.probe_profile(PROFILE).await.unwrap().data;
    assert_eq!(status.capability_state, CapabilityState::UnsupportedVersion);
    reject("x12.old_version", "capability_unavailable").await;

    // Missing executable.
    rig.fixture.scenario("ok");
    let parked = rig.fixture.bin.join("codex.exe.parked");
    std::fs::rename(&rig.fixture.exe, &parked).unwrap();
    let status = rig.client.probe_profile(PROFILE).await.unwrap().data;
    assert_eq!(status.capability_state, CapabilityState::NotInstalled);
    reject("x12.missing", "capability_unavailable").await;
    std::fs::rename(&parked, &rig.fixture.exe).unwrap();

    // Stale readiness after the TTL.
    rig.client.probe_profile(PROFILE).await.unwrap();
    clock.advance(ChronoDuration::minutes(16));
    reject("x12.stale", "readiness_stale").await;

    // Revocation between admission and may_dispatch: failed, still zero spawns.
    rig.client.probe_profile(PROFILE).await.unwrap();
    {
        let store = rig.store();
        rig.barrier
            .on(DispatchPoint::BeforeDispatchCommit, move |_| {
                store
                    .exec_set_destination_approval(PROJECT, dest, false, None)
                    .unwrap();
            });
    }
    let snap = rig.run("x12.revoked", PROFILE).await;
    assert_eq!(snap.state, RunState::Failed);
    assert_eq!(
        outcome_reason(&snap).as_deref(),
        Some("destination_not_approved")
    );
    assert_eq!(rig.adapter.dispatch_count(), 0);
    assert!(rig.fixture.invocations("exec").is_empty());
    rig.barrier.clear();

    // Every probe ran outside the project and data root.
    for mode in ["version", "login", "doctor"] {
        for probe in rig.fixture.invocations(mode) {
            assert!(probe.cwd.contains("apollo-codex-probe-"), "{probe:?}");
        }
    }

    // Repaired, the same profile runs exactly once.
    rig.client
        .set_destination_approval(PROJECT, dest, &approval(true))
        .await
        .unwrap();
    let snap = rig.run("x12.repaired", PROFILE).await;
    assert_eq!(snap.state, RunState::Succeeded, "{snap:?}");
    assert_eq!(rig.adapter.dispatch_count(), 1);
    assert_eq!(rig.fixture.invocations("exec").len(), 1);
    rig.shutdown().await;
}

// ---------------------------------------------------------------------------------------------
// EX-08: account continuity
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ex08_account_change_before_dispatch_fails_closed_without_spawn() {
    let rig = CodexRig::start(None).await;
    rig.ready(PROFILE, None).await;
    let fp_a = AccountIdentity::verified(sha256_hex(ACCOUNT_A.as_bytes()));

    // Signed in as A at admission; an explicit re-probe sees B before may_dispatch.
    {
        let store = rig.store();
        let adapter = rig.adapter.clone();
        let fixture = rig.fixture.clone();
        rig.barrier
            .on(DispatchPoint::BeforeDispatchCommit, move |_| {
                fixture.configure("ok", true, Some(ACCOUNT_B), "");
                let profile = store.exec_get_profile(PROFILE, None).unwrap().unwrap();
                let observation = adapter.probe(&ProbeInput {
                    profile,
                    credential_configured: false,
                });
                store.exec_record_probe(PROFILE, &observation).unwrap();
            });
    }
    let snap = rig.run("x12.account", PROFILE).await;
    rig.barrier.clear();
    assert_eq!(snap.state, RunState::Failed);
    assert_eq!(
        outcome_reason(&snap).as_deref(),
        Some("execution_binding_changed")
    );
    assert_eq!(receipt(&snap).unwrap().account_identity, fp_a);
    assert_eq!(rig.adapter.dispatch_count(), 0);
    assert!(rig.fixture.invocations("exec").is_empty());

    // Retry under B, or with the account no longer verifiable, is rejected at admission.
    let err = rig
        .client
        .retry_run(snap.run_id, "x12.retry.b")
        .await
        .unwrap_err();
    assert_eq!(err.code(), "execution_binding_changed");
    rig.fixture.configure("ok", true, None, "");
    let status = rig.client.probe_profile(PROFILE).await.unwrap().data;
    assert_eq!(status.account_identity, AccountIdentity::unknown());
    let err = rig
        .client
        .retry_run(snap.run_id, "x12.retry.unknown")
        .await
        .unwrap_err();
    assert_eq!(err.code(), "execution_binding_changed");
    assert_eq!(rig.adapter.dispatch_count(), 0);

    // Back to A: the explicit retry runs once.
    rig.fixture.scenario("ok");
    rig.client.probe_profile(PROFILE).await.unwrap();
    let retry = rig
        .client
        .retry_run(snap.run_id, "x12.retry.a")
        .await
        .unwrap()
        .data;
    let done = rig.client.wait_for_run(retry.run_id).await.unwrap();
    assert_eq!(done.state, RunState::Succeeded, "{done:?}");
    assert_eq!(receipt(&done).unwrap().account_identity, fp_a);
    assert_eq!(rig.adapter.dispatch_count(), 1);
    rig.shutdown().await;
}

// ---------------------------------------------------------------------------------------------
// EX-05: hard-killed service with a real process tree
// ---------------------------------------------------------------------------------------------

struct ServiceProcess(Child);

impl ServiceProcess {
    fn spawn(root: &Path, fixture: &Fixture) -> Self {
        let endpoint = root.join("runtime").join("endpoint.json");
        if endpoint.exists() {
            std::fs::remove_file(&endpoint).unwrap();
        }
        let child = Command::new(env!("CARGO_BIN_EXE_apollo-service-bin"))
            .arg("--data-dir")
            .arg(root)
            .env("APOLLO_CODEX_CLI_EXECUTABLE", &fixture.exe)
            .env("CODEX_HOME", &fixture.codex_home)
            .env("USERPROFILE", &fixture.user_profile)
            .env(FIXTURE_PIN_ENV, &fixture.pin)
            .env("ProgramData", fixture.program_data())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn apollo-service-bin");
        Self(child)
    }

    fn hard_kill(mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

impl Drop for ServiceProcess {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

async fn connect_when_ready(root: &Path) -> ApiClient {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(client) = ApiClient::connect(root).await {
            if client.status().await.is_ok() {
                return client;
            }
        }
        assert!(Instant::now() < deadline, "service process did not start");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn hard_kill_with_live_tree(hold_tree: bool) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("data");
    let scope = dir.path().join("scope");
    std::fs::create_dir_all(&scope).unwrap();
    std::fs::write(scope.join("old.md"), OLD_MD).unwrap();
    std::fs::write(scope.join("new.md"), NEW_MD).unwrap();
    let fixture = Fixture::install(dir.path());

    // Provision in-process, then hand the data root to a real service process whose Codex
    // adapter comes from the production registration and environment.
    let adapter = Arc::new(CodexCliAdapter::new(fixture.config()));
    let svc = start_service(&root, &adapter, None, None).await;
    provision(&svc.store, &scope);
    svc.shutdown().await.unwrap();

    let service = ServiceProcess::spawn(&root, &fixture);
    let client = connect_when_ready(&root).await;
    client
        .put_execution_profile(PROFILE, &codex_profile(None))
        .await
        .unwrap();
    client
        .set_destination_approval(PROJECT, CODEX.canonical_destination(), &approval(true))
        .await
        .unwrap();
    let status = client.probe_profile(PROFILE).await.unwrap().data;
    assert_eq!(status.adapter_version.as_deref(), Some(FIXTURE_VERSION));
    fixture.scenario("grandchild");
    let adm = client
        .submit_task_selected("x12.crash", &submit_body(), &selection(PROFILE))
        .await
        .unwrap()
        .data;
    wait_until("tree started", || {
        fixture.grandchildren().len() == 1 && fixture.exec_for(adm.run_id).len() == 1
    })
    .await;
    let (breakaway, grandchild) = fixture.grandchildren().remove(0);
    assert_eq!(breakaway, "denied");
    let exec = fixture.exec_for(adm.run_id).remove(0);
    assert_minimal_env(&exec);
    let pids = [exec.pid, grandchild];
    assert!(pids.iter().all(|pid| alive(*pid)));

    let held = hold_tree.then(|| HeldJob::open(adm.run_id).expect("run job exists"));
    service.hard_kill();
    if hold_tree {
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(
            pids.iter().all(|pid| alive(*pid)),
            "held job keeps the tree"
        );
    } else {
        wait_all_dead(&pids).await;
    }

    // Restart in-process: startup recovery asks the adapter to prove absence.
    fixture.scenario("ok");
    let adapter = Arc::new(CodexCliAdapter::new(fixture.service_config()));
    let svc = start_service(&root, &adapter, None, None).await;
    let client = ApiClient::connect(&root).await.unwrap();
    let snap = client.get_run(adm.run_id).await.unwrap().data;
    assert_eq!(snap.state, RunState::Interrupted);
    assert_eq!(outcome_reason(&snap).as_deref(), Some("service_restarted"));
    assert_eq!(reconciliation_required(&snap), hold_tree);
    assert_eq!(adapter.dispatch_count(), 0, "recovery never resends");

    if let Some(held) = held {
        let err = client
            .retry_run(adm.run_id, "x12.crash.retry.blocked")
            .await
            .unwrap_err();
        assert_eq!(err.code(), "reconciliation_required");
        assert!(!adapter.confirm_absent(adm.run_id));
        assert!(pids.iter().all(|pid| alive(*pid)));

        // Closing the last job handle kills the tree, but a missing job name never resolves a
        // known unresolved effect: the slot stays held until the operator resolves it.
        drop(held);
        wait_all_dead(&pids).await;
        assert!(!adapter.confirm_unresolved_absent(adm.run_id));
        let err = client
            .retry_run(adm.run_id, "x12.crash.retry.still_blocked")
            .await
            .unwrap_err();
        assert_eq!(err.code(), "reconciliation_required");
        svc.store.exec_resolve_effect(adm.run_id).unwrap();
    } else {
        wait_until("per-run dir removed", || per_run_dirs(&root).is_empty()).await;
    }

    let retry = client
        .retry_run(adm.run_id, "x12.crash.retry")
        .await
        .unwrap()
        .data;
    let done = client.wait_for_run(retry.run_id).await.unwrap();
    assert_eq!(done.state, RunState::Succeeded, "{done:?}");
    assert_eq!(
        adapter.dispatch_count(),
        1,
        "only the explicit retry dispatches"
    );
    svc.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ex05_hard_kill_with_dead_tree_recovers_without_reconciliation() {
    hard_kill_with_live_tree(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ex05_hard_kill_with_unprovable_tree_requires_reconciliation_until_absent() {
    hard_kill_with_live_tree(true).await;
}

// ---------------------------------------------------------------------------------------------
// Dispatch-boundary identity and unconfirmed teardown
// ---------------------------------------------------------------------------------------------

/// A run refused at the dispatch gate: no child of any kind, no per-run input, no report and
/// usage released.
async fn assert_refused_at_gate(rig: &CodexRig, key: &str) {
    assert_refused_at_gate_with(rig, key, "readiness_stale").await;
}

/// [`assert_refused_at_gate`] with the expected gate reason.
async fn assert_refused_at_gate_with(rig: &CodexRig, key: &str, reason: &str) {
    let dispatches = rig.adapter.dispatch_count();
    let children = rig.fixture.invocation_count();
    let artifacts = rig.artifact_count();
    let materialized: Arc<Mutex<Vec<Uuid>>> = Arc::default();
    {
        let materialized = materialized.clone();
        rig.barrier
            .on(DispatchPoint::AfterMaterialization, move |run_id| {
                materialized.lock().unwrap().push(run_id);
            });
    }
    let snap = rig.run(key, PROFILE).await;
    rig.barrier.clear();
    assert_eq!(snap.state, RunState::Failed, "{key}: {snap:?}");
    assert_eq!(outcome_reason(&snap).as_deref(), Some(reason), "{key}");
    assert!(snap.outcome.as_ref().unwrap().report.is_none(), "{key}");
    assert_eq!(
        rig.adapter.dispatch_count(),
        dispatches,
        "{key}: execute never reached"
    );
    assert_eq!(
        rig.fixture.invocation_count(),
        children,
        "{key}: zero child processes, diagnostics included"
    );
    assert!(
        materialized.lock().unwrap().is_empty(),
        "{key}: zero input handoff"
    );
    assert_eq!(receipt(&snap).unwrap().usage.status, UsageStatus::Released);
    assert_eq!(rig.artifact_count(), artifacts, "{key}: zero publication");
    assert!(rig.per_run_dirs().is_empty(), "{key}: no per-run files");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn x12_executable_and_config_drift_refuse_at_the_gate_without_any_child() {
    let mut rig = CodexRig::start(None).await;
    let status = rig.ready(PROFILE, None).await;
    assert_eq!(status.capability_state, CapabilityState::Ready);
    let original = std::fs::read(&rig.fixture.exe).unwrap();

    // Executable replaced after readiness; the pinned binding survives a restart.
    let mut replaced = original.clone();
    replaced.extend_from_slice(b"drift");
    std::fs::write(&rig.fixture.exe, &replaced).unwrap();
    rig.restart().await;
    assert_refused_at_gate(&rig, "x12.drift.exe").await;

    // Config drift after a fresh probe of the restored executable.
    std::fs::write(&rig.fixture.exe, &original).unwrap();
    rig.client.probe_profile(PROFILE).await.unwrap();
    let config = rig.fixture.codex_home.join("config.toml");
    std::fs::write(&config, b"model = \"drifted\"\n").unwrap();
    assert_refused_at_gate(&rig, "x12.drift.config").await;

    // Re-probed, the same profile dispatches exactly once.
    rig.client.probe_profile(PROFILE).await.unwrap();
    let snap = rig.run("x12.drift.reprobed", PROFILE).await;
    assert_eq!(snap.state, RunState::Succeeded, "{snap:?}");
    assert_eq!(rig.fixture.invocations("exec").len(), 1);
    rig.shutdown().await;
}

/// Creates or retargets a directory junction (no elevation needed).
fn junction(link: &Path, target: &Path) {
    if std::fs::symlink_metadata(link).is_ok() {
        std::fs::remove_dir(link).unwrap();
    }
    let system_root = std::env::var_os("SystemRoot").expect("SystemRoot");
    let status = Command::new(Path::new(&system_root).join(r"System32\cmd.exe"))
        .args(["/d", "/c", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .stdout(Stdio::null())
        .status()
        .expect("run mklink");
    assert!(status.success(), "junction {link:?} -> {target:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn x12_link_retargeted_after_the_gate_cannot_change_the_launched_image() {
    // The configured path goes through `codex-link`, a junction to the pinned fixture. A decoy
    // with different bytes sits next to it.
    let rig = CodexRig::start_with(None, |fixture, config| {
        let base = fixture.bin.parent().unwrap();
        let decoy = base.join("codex-decoy");
        std::fs::create_dir_all(&decoy).unwrap();
        let mut image = std::fs::read(&fixture.exe).unwrap();
        image.extend_from_slice(b"decoy");
        std::fs::write(decoy.join("codex.exe"), image).unwrap();
        std::fs::copy(fixture.bin.join("fixture.conf"), decoy.join("fixture.conf")).unwrap();
        let link = base.join("codex-link");
        junction(&link, &fixture.bin);
        config.executable = Some(link.join("codex.exe"));
    })
    .await;
    let base = rig.fixture.bin.parent().unwrap().to_path_buf();
    let decoy = Fixture {
        bin: base.join("codex-decoy"),
        exe: base.join("codex-decoy").join("codex.exe"),
        ..rig.fixture.clone()
    };
    let link = base.join("codex-link");
    let status = rig.ready(PROFILE, None).await;
    assert_eq!(status.capability_state, CapabilityState::Ready);

    // Retarget the link after the gate locked the image and before `exec` starts.
    {
        let (link, decoy_bin) = (link.clone(), decoy.bin.clone());
        rig.barrier
            .on(DispatchPoint::AfterMaterialization, move |_| {
                junction(&link, &decoy_bin)
            });
    }
    let snap = rig.run("x12.link.retargeted", PROFILE).await;
    rig.barrier.clear();
    assert_eq!(snap.state, RunState::Succeeded, "{snap:?}");
    assert_eq!(
        rig.fixture.exec_for(snap.run_id).len(),
        1,
        "pinned image ran"
    );
    assert_eq!(decoy.invocation_count(), 0, "decoy never started");

    // The next dispatch resolves the decoy through the link and is refused at the gate.
    assert_refused_at_gate(&rig, "x12.link.decoy").await;
    assert_eq!(decoy.invocation_count(), 0, "decoy never started");
    rig.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn x12_probe_holds_one_image_and_discards_config_drift() {
    let rig = CodexRig::start(None).await;
    let status = rig.ready(PROFILE, None).await;
    assert_eq!(status.capability_state, CapabilityState::Ready);

    rig.fixture.slow_version(1_500);
    let versions = rig.fixture.invocations("version").len();
    let exe = rig.fixture.exe.clone();
    let tamper = async {
        wait_until("version probe running", || {
            rig.fixture.invocations("version").len() > versions
        })
        .await;
        let write = std::fs::OpenOptions::new().write(true).open(&exe);
        let rename = std::fs::rename(&exe, exe.with_file_name("codex-swapped.exe"));
        let config = rig.fixture.codex_home.join("config.toml");
        std::fs::write(config, b"model = \"drifted mid-probe\"\n").unwrap();
        (write.is_err(), rename.is_err())
    };
    let (status, (write_denied, rename_denied)) = tokio::join!(
        async { rig.client.probe_profile(PROFILE).await.unwrap().data },
        tamper
    );
    assert!(write_denied, "the probed image cannot be rewritten");
    assert!(rename_denied, "the probed image cannot be renamed away");
    assert_eq!(
        status.capability_state,
        CapabilityState::CapabilityUnknown,
        "config drift during the probe discards the observation"
    );
    let err = rig.submit("x12.probe.drifted", PROFILE).await.unwrap_err();
    assert_eq!(err.code(), "capability_unavailable");
    assert_eq!(rig.adapter.dispatch_count(), 0);

    rig.fixture.scenario("ok");
    let status = rig.client.probe_profile(PROFILE).await.unwrap().data;
    assert_eq!(status.capability_state, CapabilityState::Ready);
    let snap = rig.run("x12.probe.reprobed", PROFILE).await;
    assert_eq!(snap.state, RunState::Succeeded, "{snap:?}");
    rig.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn x12_fixture_self_report_without_the_test_pin_is_not_trusted() {
    // Production configuration has no pin; a pin for other bytes is no better.
    for (case, pin) in [("production", None), ("other_image", Some("0".repeat(64)))] {
        let rig = CodexRig::start_with(None, move |_, config| {
            config.qualified_fixture_image_sha256 = pin;
        })
        .await;
        rig.client
            .put_execution_profile(PROFILE, &codex_profile(None))
            .await
            .unwrap();
        rig.client
            .set_destination_approval(PROJECT, CODEX.canonical_destination(), &approval(true))
            .await
            .unwrap();

        let status = rig.client.probe_profile(PROFILE).await.unwrap().data;
        assert_eq!(
            status.adapter_version.as_deref(),
            Some(FIXTURE_VERSION),
            "{case}"
        );
        assert_eq!(
            status.capability_state,
            CapabilityState::UnsupportedVersion,
            "{case}"
        );
        assert_eq!(
            status.required_controls.non_interactive,
            ControlVerification::Unverified,
            "{case}"
        );
        assert_eq!(
            status.account_identity,
            AccountIdentity::unknown(),
            "{case}"
        );
        assert!(
            rig.fixture.invocations("doctor").is_empty(),
            "{case}: unpinned self-report is never consulted"
        );
        let err = rig.submit("x12.spoof", PROFILE).await.unwrap_err();
        assert_eq!(err.code(), "capability_unavailable", "{case}");
        assert_eq!(rig.adapter.dispatch_count(), 0, "{case}");
        assert!(rig.fixture.invocations("exec").is_empty(), "{case}");
        rig.shutdown().await;
    }
}

async fn unconfirmed_teardown_requires_reconciliation(stop: bool) {
    let mut rig = CodexRig::start(None).await;
    let (profile, timeout_ms) = if stop {
        (PROFILE, None)
    } else {
        ("codex-short", Some(1_500))
    };
    rig.ready(profile, timeout_ms).await;
    rig.fixture.scenario("hold");
    let late: Arc<Mutex<Option<OwnedChild>>> = Arc::default();
    let join_failure: Arc<Mutex<Option<String>>> = Arc::default();
    {
        let late = late.clone();
        let join_failure = join_failure.clone();
        rig.adapter
            .set_teardown_observer(Some(Arc::new(move |run_id| {
                match join_late_member(run_id) {
                    Ok(child) => *late.lock().unwrap() = Some(child),
                    Err(err) => *join_failure.lock().unwrap() = Some(err),
                }
            })));
    }

    let key = if stop {
        "x12.unproven.stop"
    } else {
        "x12.unproven.timeout"
    };
    let adm = rig.submit(key, profile).await.unwrap();
    wait_until("exec started", || {
        rig.fixture.exec_for(adm.run_id).len() == 1
    })
    .await;
    let exec = exec_pid(&rig.fixture, adm.run_id);
    if stop {
        rig.client.stop_run(adm.run_id).await.unwrap();
    }
    let snap = wait_for_run_bounded(
        &rig.client,
        adm.run_id,
        "unconfirmed_teardown_interrupted",
        X12_WAIT_FOR_RUN,
    )
    .await;
    rig.adapter.set_teardown_observer(None);
    // A failed join reports its Win32 error instead of a state mismatch.
    if let Some(err) = join_failure.lock().unwrap().take() {
        panic!("{key}: {err}");
    }
    assert_eq!(snap.state, RunState::Interrupted, "{key}: {snap:?}");
    assert_eq!(
        outcome_reason(&snap).as_deref(),
        Some("reconciliation_required")
    );
    assert!(reconciliation_required(&snap));
    assert!(snap.outcome.as_ref().unwrap().report.is_none());
    assert_eq!(rig.artifact_count(), 0);
    wait_all_dead(&[exec]).await;
    let member = late
        .lock()
        .unwrap()
        .as_ref()
        .map(|child| child.id())
        .expect("observer ran after termination");

    // The test holds no job handle: the adapter's retained handle alone keeps the job and its
    // member observable.
    assert!(
        HeldJob::open(adm.run_id).is_some(),
        "the adapter keeps the run job open"
    );
    assert!(alive(member), "unproven member outlives teardown");
    assert!(!rig.adapter.confirm_absent(adm.run_id));
    assert!(!rig.adapter.confirm_unresolved_absent(adm.run_id));
    assert_eq!(slot_held(&rig.store(), adm.run_id), 1, "slot stays held");
    let err = rig
        .client
        .retry_run(adm.run_id, &format!("{key}.blocked"))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "reconciliation_required");

    // A restart with the member still alive proves nothing: the effect stays held.
    rig.restart_bounded("unconfirmed_teardown.service_restart", X12_SERVICE_RESTART)
        .await;
    let shown = rig.client.get_run(adm.run_id).await.unwrap().data;
    assert_eq!(shown.state, RunState::Interrupted);
    assert!(reconciliation_required(&shown));
    assert_eq!(
        slot_held(&rig.store(), adm.run_id),
        1,
        "slot held across restart"
    );
    let err = rig
        .client
        .retry_run(adm.run_id, &format!("{key}.after_restart"))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "reconciliation_required");

    // Once the member is gone, only the adapter holding the job can prove absence; a new
    // instance that merely finds no members by name cannot.
    let mut child = late.lock().unwrap().take().unwrap();
    reap_child_bounded(&mut child, "late_member_reap", X12_CHILD_REAP).await;
    wait_all_dead(&[member]).await;
    let fresh = CodexCliAdapter::new(rig.fixture.config());
    assert!(!fresh.confirm_unresolved_absent(adm.run_id));
    assert_eq!(slot_held(&rig.store(), adm.run_id), 1);

    // The explicit retry reconciles on the same service, releases the slot and runs once.
    rig.fixture.scenario("ok");
    let retry = rig
        .client
        .retry_run(adm.run_id, &format!("{key}.retry"))
        .await
        .unwrap()
        .data;
    assert_eq!(slot_held(&rig.store(), adm.run_id), 0, "slot released");
    assert!(
        HeldJob::open(adm.run_id).is_none(),
        "the proven job handle was released"
    );
    let done = wait_for_run_bounded(
        &rig.client,
        retry.run_id,
        "unconfirmed_teardown_retry_complete",
        X12_WAIT_FOR_RUN,
    )
    .await;
    assert_eq!(done.state, RunState::Succeeded, "{key}: {done:?}");
    assert_eq!(rig.adapter.dispatch_count(), 2);
    rig.shutdown_bounded(
        "unconfirmed_teardown.fixture_teardown",
        X12_SERVICE_SHUTDOWN,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn x12_stop_with_unconfirmed_teardown_holds_slot_until_absence_is_proven() {
    unconfirmed_teardown_requires_reconciliation(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn x12_timeout_with_unconfirmed_teardown_holds_slot_until_absence_is_proven() {
    unconfirmed_teardown_requires_reconciliation(false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn x12_z_owned_fixture_stall_deadline_then_fresh_profile_succeeds() {
    let rig = CodexRig::start(None).await;
    rig.ready(PROFILE, None).await;
    rig.fixture.scenario("hold");
    let adm = rig
        .submit("x12.stall.qualification", PROFILE)
        .await
        .expect("submit stall qualification run");
    wait_until("stall qual exec started", || {
        rig.fixture.exec_for(adm.run_id).len() == 1
    })
    .await;
    let exec = exec_pid(&rig.fixture, adm.run_id);

    match probe_wait_for_run_deadline(
        &rig.client,
        adm.run_id,
        "x12_owned_fixture_stall",
        X12_STALL_QUAL,
    )
    .await
    {
        WaitForRunDeadline::TimedOut { phase, timeout } => {
            assert_eq!(phase, "x12_owned_fixture_stall");
            assert_eq!(timeout, X12_STALL_QUAL);
        }
        other => panic!("owned fixture stall expected TimedOut, got {other:?}"),
    }

    let _ = rig.client.stop_run(adm.run_id).await;
    let _ = wait_for_run_bounded(
        &rig.client,
        adm.run_id,
        "x12_stall_qual_stop_settled",
        X12_WAIT_FOR_RUN,
    )
    .await;
    wait_all_dead(&[exec]).await;
    assert!(rig.adapter.active_pids(adm.run_id).is_empty());
    rig.shutdown_bounded("x12_stall_qual.teardown", X12_SERVICE_SHUTDOWN)
        .await;

    let rig2 = CodexRig::start(None).await;
    rig2.ready(PROFILE, None).await;
    rig2.fixture.scenario("ok");
    let adm2 = rig2
        .submit("x12.stall.qualification.recovery", PROFILE)
        .await
        .expect("recovery submit");
    let done = wait_for_run_bounded(
        &rig2.client,
        adm2.run_id,
        "x12_stall_qualification_recovery",
        X12_WAIT_FOR_RUN,
    )
    .await;
    assert_eq!(done.state, RunState::Succeeded, "{done:?}");
    rig2.shutdown().await;
}

// ---------------------------------------------------------------------------------------------
// X1.2 Live, offline: the compiled-in qualified-build table for real `codex-cli` builds
// ---------------------------------------------------------------------------------------------

const REAL_VERSION: &str = "codex-cli 0.172.0";

/// A synthetic table entry for the installed fixture image, with both evidence fields accepted.
fn live_entry(rig: &CodexRig) -> QualifiedBuild {
    QualifiedBuild {
        adapter_kind: CODEX,
        version: "0.172.0".to_string(),
        image_sha256: rig.fixture.pin.clone(),
        boundary_revision: BOUNDARY_REVISION.to_string(),
        host_class: HOST_CLASS.to_string(),
        account_class: ACCOUNT_CLASS.to_string(),
        evidence_record: SYNTHETIC_FIXTURE_EVIDENCE.to_string(),
        model: String::new(),
        probe_to_spawn_binding_accepted: Some(true),
        server_managed_excluded: Some(true),
    }
}

/// The fixture reports a real version; test wiring pins its image and installs `entry`.
fn qualify_real(rig: &CodexRig, scenario: &str, entry: Option<QualifiedBuild>) {
    rig.fixture
        .configure(scenario, true, Some(ACCOUNT_A), REAL_VERSION);
    rig.adapter.set_synthetic_provenance(&rig.fixture.pin);
    rig.adapter
        .table()
        .replace_fixture_entries(entry.into_iter().collect());
}

fn all_verified(status: &ProfileStatus) -> bool {
    let c = &status.required_controls;
    [
        c.non_interactive,
        c.structured_output,
        c.tool_disable_verified,
        c.skill_disable_verified,
        c.sign_in_probe_readonly,
        c.process_tree_kill_verified,
    ]
    .iter()
    .all(|v| *v == ControlVerification::Verified)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn x12_live_table_entry_qualifies_a_real_version_and_tears_down_the_tree() {
    let rig = CodexRig::start(None).await;
    let home_before = rig.fixture.home_digest();
    qualify_real(&rig, "ok", Some(live_entry(&rig)));
    let status = rig.ready(PROFILE, None).await;
    assert_eq!(status.capability_state, CapabilityState::Ready);
    assert!(all_verified(&status), "{status:?}");
    assert!(!status.unknown_fields.iter().any(|f| f == "qualified_build"));
    // Only the pinned fixture image attests; the real-version path never trusts `doctor`
    // for controls, it only checks the identity line.
    let snap = rig.run("x12.live.ok", PROFILE).await;
    assert_eq!(snap.state, RunState::Succeeded, "{snap:?}");
    assert_eq!(rig.fixture.invocations("exec").len(), 1);
    let exec = rig.fixture.invocations("exec").remove(0);
    assert_minimal_env(&exec);
    assert!(exec.violations.is_empty(), "{exec:?}");

    // Teardown on the table path: Stop ends the whole tree, breakaway denied.
    qualify_real(&rig, "grandchild", Some(live_entry(&rig)));
    rig.client.probe_profile(PROFILE).await.unwrap();
    let adm = rig.submit("x12.live.stop", PROFILE).await.unwrap();
    wait_until("grandchild spawned", || {
        rig.fixture.grandchildren().len() == 1 && rig.fixture.exec_for(adm.run_id).len() == 1
    })
    .await;
    let (breakaway, grandchild) = rig.fixture.grandchildren().remove(0);
    assert_eq!(breakaway, "denied");
    let pids = [exec_pid(&rig.fixture, adm.run_id), grandchild];
    rig.client.stop_run(adm.run_id).await.unwrap();
    let snap = rig.client.wait_for_run(adm.run_id).await.unwrap();
    assert_eq!(snap.state, RunState::Cancelled);
    wait_all_dead(&pids).await;
    assert!(rig.adapter.confirm_absent(adm.run_id));
    wait_until("per-run dir removed", || rig.per_run_dirs().is_empty()).await;
    assert_eq!(
        rig.fixture.home_digest(),
        home_before,
        "CODEX_HOME unchanged"
    );
    rig.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn x12_live_any_key_mismatch_or_missing_evidence_stays_unverified() {
    let rig = CodexRig::start(None).await;
    rig.ready(PROFILE, None).await;
    let base = live_entry(&rig);
    let check = |key: &'static str, entry: Option<QualifiedBuild>| {
        let rig = &rig;
        async move {
            qualify_real(rig, "ok", entry);
            let status = rig.client.probe_profile(PROFILE).await.unwrap().data;
            assert_eq!(status.capability_state, CapabilityState::Ready, "{key}");
            assert_eq!(
                status.required_controls.non_interactive,
                ControlVerification::Unverified,
                "{key}"
            );
            assert!(
                status.unknown_fields.iter().any(|f| f == "qualified_build"),
                "{key}: {status:?}"
            );
            let err = rig.submit(key, PROFILE).await.unwrap_err();
            assert_eq!(err.code(), "control_unverified", "{key}");
            assert!(rig.fixture.invocations("exec").is_empty(), "{key}: no exec");
            assert_eq!(rig.adapter.dispatch_count(), 0, "{key}");
        }
    };
    check("x12.live.empty", None).await;
    let mut e = base.clone();
    e.version = "0.172.1".to_string();
    check("x12.live.version", Some(e)).await;
    let mut e = base.clone();
    e.image_sha256 = "0".repeat(64);
    check("x12.live.image", Some(e)).await;
    let mut e = base.clone();
    e.boundary_revision = "codex-x1.2-r0".to_string();
    check("x12.live.boundary", Some(e)).await;
    let mut e = base.clone();
    e.host_class = "windows/msix".to_string();
    check("x12.live.host", Some(e)).await;
    let mut e = base.clone();
    e.account_class = "chatgpt-enterprise".to_string();
    check("x12.live.account", Some(e)).await;
    let mut e = base.clone();
    e.evidence_record = String::new();
    check("x12.live.no_evidence", Some(e)).await;

    // An API-key sign-in never matches, even with an entry naming that class.
    let mut e = base.clone();
    e.account_class = "api_key".to_string();
    qualify_real(&rig, "ok", Some(e));
    rig.fixture.append_conf("login_mode=api_key");
    let status = rig.client.probe_profile(PROFILE).await.unwrap().data;
    assert_eq!(status.sign_in_state, SignInState::SignedIn);
    assert_eq!(
        status.required_controls.non_interactive,
        ControlVerification::Unverified
    );
    // The same with the base entry: the observed class is `api_key`, not `chatgpt`.
    rig.adapter
        .table()
        .replace_fixture_entries(vec![base.clone()]);
    let status = rig.client.probe_profile(PROFILE).await.unwrap().data;
    assert_eq!(
        status.required_controls.non_interactive,
        ControlVerification::Unverified
    );

    // Local managed policy, present in any source, blocks.
    for (key, path) in [
        (
            "x12.live.requirements",
            rig.fixture.policy_dir.join("requirements.toml"),
        ),
        (
            "x12.live.legacy",
            rig.fixture.codex_home.join("managed_config.toml"),
        ),
    ] {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"# synthetic policy\n").unwrap();
        check(key, Some(base.clone())).await;
        std::fs::remove_file(&path).unwrap();
    }
    let _ = std::fs::remove_dir_all(&rig.fixture.policy_dir);

    // Without trusted provenance the synthetic entry never applies, and no doctor runs:
    // neither the image pin nor the self-report can qualify a real-version build.
    let doctors = rig.fixture.invocations("doctor").len();
    rig.fixture
        .configure("ok", true, Some(ACCOUNT_A), REAL_VERSION);
    rig.adapter.set_synthetic_provenance(&"0".repeat(64));
    rig.adapter
        .table()
        .replace_fixture_entries(vec![base.clone()]);
    let status = rig.client.probe_profile(PROFILE).await.unwrap().data;
    assert_eq!(
        status.required_controls.non_interactive,
        ControlVerification::Unverified
    );
    assert_eq!(rig.fixture.invocations("doctor").len(), doctors);

    // Under the personal-use profile (4.3.9a) the Claude-only binding and server-managed
    // fields play no part for Codex: an entry without them still qualifies.
    let mut personal = base.clone();
    personal.probe_to_spawn_binding_accepted = None;
    personal.server_managed_excluded = Some(false);
    qualify_real(&rig, "ok", Some(personal));
    let status = rig.client.probe_profile(PROFILE).await.unwrap().data;
    assert!(all_verified(&status), "{status:?}");

    // Restored, the same profile qualifies and runs once.
    qualify_real(&rig, "ok", Some(base));
    let status = rig.client.probe_profile(PROFILE).await.unwrap().data;
    assert!(all_verified(&status), "{status:?}");
    let snap = rig.run("x12.live.restored", PROFILE).await;
    assert_eq!(snap.state, RunState::Succeeded, "{snap:?}");
    assert_eq!(rig.fixture.invocations("exec").len(), 1);
    rig.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn x12_live_gate_requalifies_and_refuses_drift_with_zero_spawns() {
    let mut rig = CodexRig::start(None).await;
    rig.ready(PROFILE, None).await;
    let entry = live_entry(&rig);
    qualify_real(&rig, "ok", Some(entry.clone()));

    // Policy appears after readiness.
    assert!(all_verified(
        &rig.client.probe_profile(PROFILE).await.unwrap().data
    ));
    std::fs::create_dir_all(&rig.fixture.policy_dir).unwrap();
    std::fs::write(rig.fixture.policy_dir.join("requirements.toml"), b"x = 1\n").unwrap();
    assert_refused_at_gate(&rig, "x12.live.gate.policy").await;
    std::fs::remove_dir_all(&rig.fixture.policy_dir).unwrap();

    // Credential metadata changes after readiness (contents are never read).
    assert!(all_verified(
        &rig.client.probe_profile(PROFILE).await.unwrap().data
    ));
    std::fs::write(rig.fixture.codex_home.join("auth.json"), b"{}").unwrap();
    assert_refused_at_gate(&rig, "x12.live.gate.credential").await;

    // The boundary bundle changes after readiness.
    assert!(all_verified(
        &rig.client.probe_profile(PROFILE).await.unwrap().data
    ));
    rig.adapter.set_boundary_revision("codex-x1.2-r2");
    assert_refused_at_gate(&rig, "x12.live.gate.boundary").await;
    rig.adapter.set_boundary_revision(BOUNDARY_REVISION);

    // The entry is withdrawn after readiness: the gate re-looks it up.
    assert!(all_verified(
        &rig.client.probe_profile(PROFILE).await.unwrap().data
    ));
    rig.adapter.table().replace_fixture_entries(Vec::new());
    assert_refused_at_gate_with(&rig, "x12.live.gate.withdrawn", "control_unverified").await;

    // Provenance is revoked after readiness: no attestation child, zero spawns.
    rig.adapter
        .table()
        .replace_fixture_entries(vec![entry.clone()]);
    assert!(all_verified(
        &rig.client.probe_profile(PROFILE).await.unwrap().data
    ));
    rig.adapter.set_synthetic_provenance(&"0".repeat(64));
    assert_refused_at_gate_with(&rig, "x12.live.gate.provenance", "control_unverified").await;

    // A restarted service keeps the pinned binding; the same adapter still knows the class.
    qualify_real(&rig, "ok", Some(entry));
    assert!(all_verified(
        &rig.client.probe_profile(PROFILE).await.unwrap().data
    ));
    rig.restart().await;
    let snap = rig.run("x12.live.gate.after_restart", PROFILE).await;
    assert_eq!(snap.state, RunState::Succeeded, "{snap:?}");
    assert_eq!(rig.fixture.invocations("exec").len(), 1);
    rig.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn x12_live_a_fresh_adapter_does_not_inherit_the_probed_account_class() {
    // A new adapter instance over the same profile has no probe record for the pinned binding,
    // so the gate reads the account class as unknown and refuses with zero spawns.
    let mut rig = CodexRig::start(None).await;
    rig.ready(PROFILE, None).await;
    qualify_real(&rig, "ok", Some(live_entry(&rig)));
    assert!(all_verified(
        &rig.client.probe_profile(PROFILE).await.unwrap().data
    ));
    let fresh = Arc::new(CodexCliAdapter::new(rig.fixture.config()));
    fresh.set_synthetic_provenance(&rig.fixture.pin);
    fresh
        .table()
        .replace_fixture_entries(vec![live_entry(&rig)]);
    rig.adapter = fresh;
    rig.restart().await;
    assert_refused_at_gate_with(&rig, "x12.live.fresh_adapter", "control_unverified").await;
    rig.shutdown().await;
}

/// §4.3.9a Entry: an entry that names its qualified model admits only a profile pinned to it.
/// Neither the CLI default (no `-m`) nor another model runs on it, and nothing is spawned.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn x12_live_entry_runs_only_its_pinned_model() {
    let rig = CodexRig::start(None).await;
    rig.ready(PROFILE, None).await;
    let mut pinned = live_entry(&rig);
    pinned.model = "gpt-6-luna".to_string();
    for (key, model) in [
        ("x12.model.default", None),
        ("x12.model.other", Some("gpt-6-mini")),
    ] {
        let mut profile = codex_profile(None);
        profile.requested_model = model.map(str::to_string);
        rig.client
            .put_execution_profile(PROFILE, &profile)
            .await
            .unwrap();
        qualify_real(&rig, "ok", Some(pinned.clone()));
        let status = rig.client.probe_profile(PROFILE).await.unwrap().data;
        assert_eq!(
            status.required_controls.non_interactive,
            ControlVerification::Unverified,
            "{key}"
        );
        assert!(
            status.unknown_fields.iter().any(|f| f == "qualified_build"),
            "{key}: {status:?}"
        );
        let err = rig.submit(key, PROFILE).await.unwrap_err();
        assert_eq!(err.code(), "control_unverified", "{key}");
        assert!(rig.fixture.invocations("exec").is_empty(), "{key}: no exec");
        assert_eq!(rig.adapter.dispatch_count(), 0, "{key}");
    }
    let mut profile = codex_profile(None);
    profile.requested_model = Some("gpt-6-luna".to_string());
    rig.client
        .put_execution_profile(PROFILE, &profile)
        .await
        .unwrap();
    qualify_real(&rig, "ok", Some(pinned));
    let status = rig.client.probe_profile(PROFILE).await.unwrap().data;
    assert!(all_verified(&status), "{status:?}");
    let snap = rig.run("x12.model.qualified", PROFILE).await;
    assert_eq!(snap.state, RunState::Succeeded, "{snap:?}");
    let exec = rig.fixture.invocations("exec").remove(0);
    assert!(exec.args.windows(2).any(|w| w == ["-m", "gpt-6-luna"]));

    // A model edit without a new probe expires readiness: nothing is admitted or spawned.
    profile.requested_model = None;
    rig.client
        .put_execution_profile(PROFILE, &profile)
        .await
        .unwrap();
    let err = rig.submit("x12.model.unprobed", PROFILE).await.unwrap_err();
    assert_eq!(err.code(), "readiness_stale");
    assert_eq!(rig.fixture.invocations("exec").len(), 1, "no second exec");
    rig.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn x12_requested_model_is_one_pinned_flag_and_a_flag_like_model_starts_nothing() {
    let rig = CodexRig::start(None).await;
    rig.ready(PROFILE, None).await;
    let mut profile = codex_profile(None);
    profile.requested_model = Some("gpt-6-luna".to_string());
    rig.client
        .put_execution_profile(PROFILE, &profile)
        .await
        .unwrap();
    rig.client.probe_profile(PROFILE).await.unwrap();
    let snap = rig.run("x12.model.pinned", PROFILE).await;
    assert_eq!(snap.state, RunState::Succeeded, "{snap:?}");
    let exec = rig.fixture.invocations("exec").remove(0);
    let at: Vec<usize> = exec
        .args
        .iter()
        .enumerate()
        .filter(|(_, a)| *a == "-m")
        .map(|(i, _)| i)
        .collect();
    assert_eq!(at.len(), 1, "{:?}", exec.args);
    assert_eq!(exec.args[at[0] + 1], "gpt-6-luna");
    assert_eq!(exec.args.last().map(String::as_str), Some("-"));
    assert!(exec.violations.is_empty(), "{exec:?}");

    // A value that could read as a flag is refused at the gate: no child, no per-run input.
    profile.requested_model = Some("--dangerously-bypass-approvals-and-sandbox".to_string());
    rig.client
        .put_execution_profile(PROFILE, &profile)
        .await
        .unwrap();
    rig.client.probe_profile(PROFILE).await.unwrap();
    assert_refused_at_gate_with(&rig, "x12.model.flag", "provider_error").await;
    rig.shutdown().await;
}
