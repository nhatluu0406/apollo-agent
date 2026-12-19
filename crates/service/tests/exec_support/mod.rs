#![allow(dead_code)]
//! Shared offline harness for C6.2 execution tests: fake adapters, dispatch barriers and a
//! restartable service rig. No real process, network or provider is ever started.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use apollo_client::{ApiClient, ClientError};
use apollo_core::admission::CallerContext;
use apollo_core::execution::{
    execution_from_snapshot, AdapterKind, ExecutionReceipt, ExecutionSelection,
};
use apollo_core::wire::{Admission, Snapshot, Submit};
use apollo_service::bootstrap::{start_service_with_metrics, ListenerMetrics, RunningService};
use apollo_service::execution::{
    AdapterRegistry, DispatchPoint, ExecutionBarriers, ExecutionRuntime, FakeAdapter,
};
use apollo_service::executor::{ExecutionHooks, ExecutorConfig};
use apollo_service::runtime::{Clock, ManualClock};
use apollo_service::store::exec::ProfileInput;
use tempfile::TempDir;
use uuid::Uuid;

pub const PROJECT: &str = "policies";
pub const OLD: &str = "policy-old";
pub const NEW: &str = "policy-new";

type BarrierFn = Arc<dyn Fn(Uuid) + Send + Sync>;

#[derive(Default)]
pub struct Barrier {
    points: Mutex<Vec<(DispatchPoint, BarrierFn)>>,
}

impl Barrier {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn on(&self, point: DispatchPoint, f: impl Fn(Uuid) + Send + Sync + 'static) {
        self.points.lock().unwrap().push((point, Arc::new(f)));
    }

    pub fn clear(&self) {
        self.points.lock().unwrap().clear();
    }
}

impl ExecutionBarriers for Barrier {
    fn reach(&self, run_id: Uuid, point: DispatchPoint) {
        let hooks: Vec<BarrierFn> = self
            .points
            .lock()
            .unwrap()
            .iter()
            .filter(|(p, _)| *p == point)
            .map(|(_, f)| Arc::clone(f))
            .collect();
        for hook in hooks {
            hook(run_id);
        }
    }
}

/// Executor hook that runs one closure at `before_final_receipt` (a durable crash boundary).
pub struct FinalReceiptHook(pub Box<dyn Fn(Uuid) + Send + Sync>);

impl ExecutionHooks for FinalReceiptHook {
    fn before_final_receipt(&self, run_id: Uuid) {
        (self.0)(run_id);
    }
}

pub struct Rig {
    pub dir: TempDir,
    pub root: PathBuf,
    pub scope: PathBuf,
    pub svc: Option<RunningService>,
    pub client: ApiClient,
    pub adapters: Vec<Arc<FakeAdapter>>,
    pub barrier: Arc<Barrier>,
    pub clock: Option<ManualClock>,
    hooks: Option<Arc<dyn ExecutionHooks>>,
}

fn build_runtime(
    kinds: &[AdapterKind],
    barrier: &Arc<Barrier>,
) -> (ExecutionRuntime, Vec<Arc<FakeAdapter>>) {
    let mut registry = AdapterRegistry::default();
    let mut adapters = Vec::new();
    for kind in kinds {
        let adapter = FakeAdapter::new(*kind);
        registry.register(adapter.clone());
        adapters.push(adapter);
    }
    (
        ExecutionRuntime {
            adapters: registry,
            barriers: Some(barrier.clone() as Arc<dyn ExecutionBarriers>),
        },
        adapters,
    )
}

impl Rig {
    pub async fn start(kinds: &[AdapterKind]) -> Self {
        Self::start_with(kinds, None, None).await
    }

    pub async fn start_with(
        kinds: &[AdapterKind],
        clock: Option<ManualClock>,
        hooks: Option<Arc<dyn ExecutionHooks>>,
    ) -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("data");
        let scope = dir.path().join("scope");
        std::fs::create_dir_all(&scope).unwrap();
        std::fs::write(
            scope.join("old.md"),
            b"# Policy v1\n\nRetention: 30 days\nTransport: TLS 1.2\n",
        )
        .unwrap();
        std::fs::write(
            scope.join("new.md"),
            b"# Policy v2\n\nRetention: 90 days\nTransport: TLS 1.3\n",
        )
        .unwrap();
        let barrier = Barrier::new();
        let (runtime, adapters) = build_runtime(kinds, &barrier);
        let svc = start_service_with_metrics(&root, metrics(&runtime, &clock, &hooks))
            .await
            .expect("start service");
        svc.store
            .register_fixture_project_with_scope(PROJECT, &scope)
            .unwrap();
        for (id, file) in [(OLD, "old.md"), (NEW, "new.md")] {
            svc.store
                .register_fixture_source(PROJECT, id, Some(file))
                .unwrap();
        }
        let client = ApiClient::connect(&root).await.expect("connect");
        Self {
            dir,
            root,
            scope,
            svc: Some(svc),
            client,
            adapters,
            barrier,
            clock,
            hooks,
        }
    }

    /// Stops the service and starts a new one on the same data root with fresh fake adapters
    /// (startup recovery runs before any mutation is accepted).
    pub async fn restart(&mut self, kinds: &[AdapterKind]) {
        self.stop().await;
        self.start_again_with(kinds, |_| {}).await;
    }

    pub async fn stop(&mut self) {
        if let Some(svc) = self.svc.take() {
            svc.shutdown().await.expect("shutdown");
        }
    }

    /// Starts a new service on the same data root; `configure` runs on the fresh adapters
    /// BEFORE startup recovery so recovery proofs (absence) can be controlled.
    pub async fn start_again_with(
        &mut self,
        kinds: &[AdapterKind],
        configure: impl FnOnce(&[Arc<FakeAdapter>]),
    ) {
        self.barrier = Barrier::new();
        let (runtime, adapters) = build_runtime(kinds, &self.barrier);
        configure(&adapters);
        self.adapters = adapters;
        let svc =
            start_service_with_metrics(&self.root, metrics(&runtime, &self.clock, &self.hooks))
                .await
                .expect("restart service");
        self.svc = Some(svc);
        self.client = ApiClient::connect(&self.root).await.expect("reconnect");
    }

    pub async fn shutdown(mut self) {
        if let Some(svc) = self.svc.take() {
            svc.shutdown().await.expect("shutdown");
        }
    }

    pub fn store(&self) -> apollo_service::store::StateStore {
        self.svc.as_ref().expect("service").store.clone()
    }

    pub fn adapter(&self, kind: AdapterKind) -> Arc<FakeAdapter> {
        self.adapters
            .iter()
            .find(|a| apollo_service::execution::ExecutionAdapter::adapter_kind(a.as_ref()) == kind)
            .cloned()
            .expect("adapter registered")
    }

    pub fn caller(&self) -> CallerContext {
        CallerContext {
            profile_id: self.svc.as_ref().unwrap().profile_id,
            can_read_history: true,
        }
    }

    /// Defines a CLI profile, approves its destination for the project and probes it.
    pub async fn ready_cli(&self, profile_id: &str, kind: AdapterKind) {
        self.store()
            .exec_put_profile(&ProfileInput::new(profile_id, kind))
            .expect("put profile");
        self.approve(kind, true);
        self.client.probe_profile(profile_id).await.expect("probe");
    }

    pub fn approve(&self, kind: AdapterKind, approved: bool) {
        self.store()
            .exec_set_destination_approval(PROJECT, kind.canonical_destination(), approved, None)
            .expect("approval");
    }

    /// Defines a cloud profile on a fresh connection/scope, approves and probes it.
    pub async fn ready_cloud(&self, profile_id: &str, kind: AdapterKind, connection: &str) {
        let store = self.store();
        let scope = format!("scope-{connection}");
        if store.exec_get_connection(connection).unwrap().is_none() {
            store
                .exec_put_budget_scope(&scope, 4, None, None, None)
                .unwrap();
            store
                .exec_put_connection(connection, kind.canonical_destination(), &scope, true)
                .unwrap();
        }
        let mut input = ProfileInput::new(profile_id, kind);
        input.connection_id = Some(connection.to_string());
        input.requested_model = Some("fake-model".to_string());
        store.exec_put_profile(&input).expect("put cloud profile");
        self.approve(kind, true);
        self.client.probe_profile(profile_id).await.expect("probe");
    }

    pub fn submit_body(&self) -> Submit {
        Submit {
            project_id: PROJECT.to_string(),
            goal: "Compare policy revisions".to_string(),
            source_ids: vec![OLD.to_string(), NEW.to_string()],
        }
    }

    pub async fn submit(
        &self,
        key: &str,
        profile: Option<(&str, Option<i64>)>,
    ) -> Result<Admission, ClientError> {
        let submit = self.submit_body();
        match profile {
            None => self.client.submit_task(key, &submit).await.map(|e| e.data),
            Some((profile_id, revision)) => self
                .client
                .submit_task_selected(
                    key,
                    &submit,
                    &ExecutionSelection {
                        profile_id: profile_id.to_string(),
                        profile_revision: revision,
                    },
                )
                .await
                .map(|e| e.data),
        }
    }

    pub async fn run_to_terminal(&self, key: &str, profile: &str) -> Snapshot {
        let adm = self
            .submit(key, Some((profile, None)))
            .await
            .expect("admit");
        self.client.wait_for_run(adm.run_id).await.expect("wait")
    }

    pub fn per_run_dirs(&self) -> Vec<String> {
        let tmp = self.root.join("tmp");
        std::fs::read_dir(tmp)
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().to_string())
                    .filter(|n| n.starts_with("exec-"))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn row_counts(&self) -> (i64, i64) {
        self.store()
            .with_connection(|c| {
                Ok((
                    c.query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))?,
                    c.query_row("SELECT COUNT(*) FROM exec_usage_reservations", [], |r| {
                        r.get(0)
                    })?,
                ))
            })
            .unwrap()
    }
}

fn metrics(
    runtime: &ExecutionRuntime,
    clock: &Option<ManualClock>,
    hooks: &Option<Arc<dyn ExecutionHooks>>,
) -> ListenerMetrics {
    ListenerMetrics {
        clock: clock.clone().map(|c| Arc::new(c) as Arc<dyn Clock>),
        executor_config: ExecutorConfig {
            execution: runtime.clone(),
            hooks: hooks.clone(),
            ..ExecutorConfig::default()
        },
        ..ListenerMetrics::default()
    }
}

pub fn receipt(snapshot: &Snapshot) -> Option<ExecutionReceipt> {
    execution_from_snapshot(snapshot).expect("receipt decodes strictly")
}

pub fn outcome_reason(snapshot: &Snapshot) -> Option<String> {
    snapshot.outcome.as_ref().and_then(|o| o.reason.clone())
}

const DEFAULT_WAIT: Duration = Duration::from_millis(600 * 25);

pub async fn wait_until(what: &str, f: impl FnMut() -> bool) {
    wait_until_for(what, DEFAULT_WAIT, f).await;
}

pub async fn wait_until_for(what: &str, timeout: Duration, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!(
        "target=exec_support::wait_until phase={what} timed out after {:?}",
        timeout
    );
}

pub async fn shutdown_service_bounded(svc: RunningService, phase: &str, timeout: Duration) {
    match tokio::time::timeout(timeout, svc.shutdown()).await {
        Ok(Ok(())) => {}
        Ok(Err(err)) => panic!("target=CodexRig::shutdown phase={phase}: {err:?}"),
        Err(_) => panic!(
            "target=CodexRig::shutdown phase={phase} timed out after {:?}",
            timeout
        ),
    }
}

#[derive(Debug)]
// A test helper: the snapshot is returned by value and never stored in bulk.
#[allow(clippy::large_enum_variant)]
pub enum WaitForRunDeadline {
    Ready(Snapshot),
    TimedOut {
        phase: &'static str,
        timeout: Duration,
    },
    Client {
        phase: &'static str,
        error: ClientError,
    },
}

pub async fn probe_wait_for_run_deadline(
    client: &ApiClient,
    run_id: uuid::Uuid,
    phase: &'static str,
    timeout: Duration,
) -> WaitForRunDeadline {
    match tokio::time::timeout(timeout, client.wait_for_run(run_id)).await {
        Ok(Ok(snap)) => WaitForRunDeadline::Ready(snap),
        Ok(Err(error)) => WaitForRunDeadline::Client { phase, error },
        Err(_) => WaitForRunDeadline::TimedOut { phase, timeout },
    }
}

pub async fn wait_for_run_bounded(
    client: &ApiClient,
    run_id: uuid::Uuid,
    phase: &'static str,
    timeout: Duration,
) -> Snapshot {
    match probe_wait_for_run_deadline(client, run_id, phase, timeout).await {
        WaitForRunDeadline::Ready(snap) => snap,
        WaitForRunDeadline::Client { phase, error } => panic!(
            "target=wait_for_run phase={phase} run_id={run_id} client error after {:?}: {error}",
            timeout
        ),
        WaitForRunDeadline::TimedOut { phase, timeout } => panic!(
            "target=wait_for_run phase={phase} run_id={run_id} timed out after {:?}",
            timeout
        ),
    }
}

pub fn path_exists(root: &Path, rel: &str) -> bool {
    root.join(rel).exists()
}
