//! Service-owned execution boundary (contract v1.1, C6.2): adapter trait, readiness
//! observations, dispatch barriers and offline fake adapters.
//!
//! Vendor wire formats stay inside adapter implementations. Core types and the Apollo wire
//! never carry raw vendor payloads. The service drives adapters only after the durable
//! `may_dispatch` marker commits; probes are explicit, local-only and take no project input.

use std::any::Any;
use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use apollo_core::comparison::{compare_pinned_sources, StagedComparison};
use apollo_core::execution::{
    AccountIdentity, AdapterKind, CapabilityState, ControlVerification, MeasurementStatus,
    RequiredControls, ResolvedIdentity, SignInState, UsageAmounts, UsageObservation,
};
use apollo_core::sources::PinnedSource;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub use apollo_core::execution::{ProfileBounds, ProfileSubCaps};

pub mod agy;
pub mod claude;
pub mod cli_boundary;
pub mod cli_supervision;
pub mod codex;
pub mod openai;
#[cfg(feature = "qualification-fixture")]
pub mod preservation;

/// Readiness records are valid for this long after an explicit probe.
pub const READINESS_TTL_SECS: i64 = 900;

/// One immutable revision of a service-managed execution profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileRecord {
    pub profile_id: String,
    pub profile_revision: i64,
    pub display_name: String,
    pub role_label: String,
    pub adapter_kind: AdapterKind,
    pub destination_id: String,
    pub connection_id: Option<String>,
    pub requested_model: Option<String>,
    pub budget_scope: String,
    pub tool_policy: String,
    pub bounds: ProfileBounds,
    pub enabled: bool,
}

impl ProfileRecord {
    pub fn material_binding(&self) -> apollo_core::execution::MaterialBinding {
        apollo_core::execution::MaterialBinding {
            adapter_kind: self.adapter_kind.as_str().to_string(),
            destination_id: self.destination_id.clone(),
            connection_id: self.connection_id.clone(),
            requested_model: self.requested_model.clone(),
            tool_policy: self.tool_policy.clone(),
        }
    }
}

/// Input to an explicit readiness probe: a profile and local credential presence only.
#[derive(Debug, Clone)]
pub struct ProbeInput {
    pub profile: ProfileRecord,
    pub credential_configured: bool,
}

/// Local-only readiness evidence reported by an adapter (zero project inputs).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeObservation {
    pub adapter_version: Option<String>,
    pub executable_path_hash: Option<String>,
    pub config_fingerprint: Option<String>,
    pub account_identity: AccountIdentity,
    pub capability_state: CapabilityState,
    pub sign_in_state: SignInState,
    pub required_controls: RequiredControls,
    pub unknown_fields: Vec<String>,
    /// Adapter-declared USD estimate rates for admission caps; `None` means cost is unknown.
    #[serde(default)]
    pub cost_rates: Option<apollo_core::execution::CostRates>,
}

impl ProbeObservation {
    /// Stable digest of the executable/config binding; drift invalidates readiness.
    pub fn fingerprint(&self) -> String {
        binding_fingerprint(
            self.executable_path_hash.as_deref(),
            self.adapter_version.as_deref(),
            self.config_fingerprint.as_deref(),
        )
    }
}

/// The readiness digest over an executable/config binding, shared by probe and dispatch checks.
pub fn binding_fingerprint(
    executable_path_hash: Option<&str>,
    adapter_version: Option<&str>,
    config_fingerprint: Option<&str>,
) -> String {
    apollo_core::sources::sha256_hex(
        format!(
            "{}|{}|{}",
            executable_path_hash.unwrap_or("-"),
            adapter_version.unwrap_or("-"),
            config_fingerprint.unwrap_or("-"),
        )
        .as_bytes(),
    )
}

/// The readiness an attempt was admitted under, checked at the dispatch gate.
pub struct DispatchGateRequest<'a> {
    pub run_id: Uuid,
    pub profile: &'a ProfileRecord,
    /// Readiness digest pinned at admission.
    pub pinned_readiness_fingerprint: &'a str,
    /// Adapter version of the readiness record that matched the pinned digest.
    pub pinned_adapter_version: Option<&'a str>,
}

/// Adapter-owned evidence from the dispatch gate. The service holds it until `execute`
/// returns; dropping it releases whatever the adapter locked.
pub type DispatchGate = Box<dyn Any + Send + Sync>;

pub struct DispatchRequest<'a> {
    pub run_id: Uuid,
    pub profile: &'a ProfileRecord,
    pub goal: &'a str,
    pub inputs: [&'a PinnedSource; 2],
    /// Fresh per-run directory materialized only after `may_dispatch` committed.
    pub work_dir: &'a Path,
    pub timeout: Duration,
    /// This attempt's dispatch gate evidence.
    pub gate: &'a (dyn Any + Send + Sync),
    /// Credential resolved for the pinned connection, only for adapters that require one.
    pub credential: Option<&'a crate::credentials::Credential>,
}

#[derive(Debug, Clone)]
pub struct DispatchOutput {
    pub staged: StagedComparison,
    pub resolved: ResolvedIdentity,
    pub usage: UsageObservation,
    pub provider_request_id: Option<String>,
    pub working_dir_isolated: ControlVerification,
    pub env_minimized: ControlVerification,
}

#[derive(Debug, Clone)]
pub enum DispatchError {
    /// The cancel signal won; no output is usable. Usage observed so far (if any) is kept.
    Cancelled { usage: Option<UsageObservation> },
    /// `reason` is a contract outcome reason (`execution_timeout`, `tool_call_rejected`,
    /// `output_invalid`, `provider_error`).
    Failed {
        reason: &'static str,
        usage: Option<UsageObservation>,
        resolved: Option<ResolvedIdentity>,
    },
    /// Refused before any per-run input reached a process: the dispatch is aborted, usage is
    /// released and the run settles `failed` with `reason`.
    Refused { reason: &'static str },
    /// Post-`may_dispatch` teardown could not prove the whole tree exited; holds the budget slot.
    /// `reason` is the outcome the attempt would have had if absence were proven.
    EffectUnresolved {
        reason: &'static str,
        usage: Option<UsageObservation>,
        resolved: Option<ResolvedIdentity>,
    },
}

/// Result of an adapter's post-run boundary comparison (contract §4.3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoundaryCheck {
    /// The adapter observes no post-run boundary, or holds no record for the run.
    NotApplicable,
    Unchanged,
    /// A boundary observation differs from the dispatch gate's.
    Changed,
}

pub trait ExecutionAdapter: Send + Sync {
    fn adapter_kind(&self) -> AdapterKind;
    /// Whether dispatch needs the pinned connection's private credential. When true, the probe
    /// sees the stored credential's local presence and the executor resolves it after
    /// `may_dispatch`, refusing with `not_signed_in` before any per-run input exists.
    fn requires_credential(&self) -> bool {
        false
    }
    /// Explicit local readiness refresh. Never receives project or source data.
    fn probe(&self, input: &ProbeInput) -> ProbeObservation;
    /// Re-checks the pinned readiness binding after `may_dispatch` and before any per-run input
    /// exists. Starts no process and opens no connection. A refusal is a contract outcome
    /// reason; the service then aborts the dispatch with zero effect.
    fn verify_dispatch_gate(
        &self,
        _request: &DispatchGateRequest<'_>,
    ) -> Result<DispatchGate, &'static str> {
        Ok(Box::new(()))
    }
    /// Runs one attempt. Called at most once per `run_id`, only after `may_dispatch` commits.
    /// Must poll `cancel` and tear down promptly when it returns `true`.
    #[allow(clippy::result_large_err)]
    fn execute(
        &self,
        request: &DispatchRequest<'_>,
        cancel: &dyn Fn() -> bool,
    ) -> Result<DispatchOutput, DispatchError>;
    /// Positive proof that no process or socket for `run_id` survives (restart recovery).
    fn confirm_absent(&self, run_id: Uuid) -> bool;
    /// Proof for a run whose teardown already failed to prove absence. Only evidence the
    /// adapter still holds counts; a missing name or record does not.
    fn confirm_unresolved_absent(&self, _run_id: Uuid) -> bool {
        false
    }
    /// Compares the boundary observations recorded at the dispatch gate with the current ones,
    /// once per dispatched attempt after `execute` returned. The service calls it in
    /// `verifying` for an attempt with output and otherwise only to invalidate readiness.
    fn post_run_boundary_check(&self, _run_id: Uuid) -> BoundaryCheck {
        BoundaryCheck::NotApplicable
    }
    /// Read-only quota observation (X1.5a). Starts no model turn and never changes readiness,
    /// admission or dispatch. The default reports that the adapter has no quota read.
    fn read_quota(&self) -> apollo_core::quota::QuotaObservation {
        apollo_core::quota::QuotaObservation::unknown(self.adapter_kind().as_str(), "no_quota_read")
    }
}

/// Recovery proof that a post-`may_dispatch` effect no longer exists.
pub trait EffectProbe: Send + Sync {
    fn confirm_absent(&self, adapter_kind: AdapterKind, run_id: Uuid) -> bool;
    /// See [`ExecutionAdapter::confirm_unresolved_absent`].
    fn confirm_unresolved_absent(&self, adapter_kind: AdapterKind, run_id: Uuid) -> bool;
}

#[derive(Clone, Default)]
pub struct AdapterRegistry {
    adapters: Vec<Arc<dyn ExecutionAdapter>>,
}

impl AdapterRegistry {
    pub fn register(&mut self, adapter: Arc<dyn ExecutionAdapter>) {
        self.adapters
            .retain(|existing| existing.adapter_kind() != adapter.adapter_kind());
        self.adapters.push(adapter);
    }

    pub fn get(&self, kind: AdapterKind) -> Option<Arc<dyn ExecutionAdapter>> {
        self.adapters
            .iter()
            .find(|adapter| adapter.adapter_kind() == kind)
            .cloned()
    }
}

/// Registers the service's production adapters for every kind the registry does not already
/// serve, so an explicitly configured adapter (e.g. an offline fixture) keeps precedence.
pub fn register_production_adapters(registry: &mut AdapterRegistry) {
    register_production(
        registry,
        &mut crate::reviewed_report::ReportStepRegistry::default(),
    );
}

/// [`register_production_adapters`], and the same `cli:codex` instance as the reviewed report
/// step adapter (workflows 6.1a) when the registry serves no step adapter of that kind. A
/// configured Codex execution adapter keeps precedence and then no production step adapter is
/// added, so recovery and teardown always reach the instance that ran the step.
pub fn register_production(
    registry: &mut AdapterRegistry,
    report_steps: &mut crate::reviewed_report::ReportStepRegistry,
) {
    if registry.get(AdapterKind::CliCodex).is_none() {
        let codex = Arc::new(codex::CodexCliAdapter::from_env());
        registry.register(codex.clone());
        if report_steps.get(AdapterKind::CliCodex).is_none() {
            report_steps.register(codex);
        }
    }
    let openai: Arc<dyn ExecutionAdapter> = Arc::new(openai::OpenAiHttpsAdapter::from_env());
    if registry.get(openai.adapter_kind()).is_none() {
        registry.register(openai);
    }
    let agy: Arc<dyn ExecutionAdapter> = Arc::new(agy::AgyCliAdapter::from_env());
    if registry.get(agy.adapter_kind()).is_none() {
        registry.register(agy);
    }
    let claude: Arc<dyn ExecutionAdapter> = Arc::new(claude::ClaudeCliAdapter::from_env());
    if registry.get(claude.adapter_kind()).is_none() {
        registry.register(claude);
    }
}

impl EffectProbe for AdapterRegistry {
    fn confirm_absent(&self, adapter_kind: AdapterKind, run_id: Uuid) -> bool {
        self.get(adapter_kind)
            .is_some_and(|adapter| adapter.confirm_absent(run_id))
    }

    fn confirm_unresolved_absent(&self, adapter_kind: AdapterKind, run_id: Uuid) -> bool {
        self.get(adapter_kind)
            .is_some_and(|adapter| adapter.confirm_unresolved_absent(run_id))
    }
}

/// Deterministic fixture barriers around the dispatch linearization point. Never exposed
/// over HTTP or CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchPoint {
    /// Worker is about to enter the authority + `may_dispatch` transaction.
    BeforeDispatchCommit,
    /// Inside the open SQLite writer transaction, after authority reads, before the marker.
    InsideDispatchTx,
    /// `may_dispatch` committed; no per-run input exists yet.
    AfterDispatchCommit,
    /// Per-run directory and prompt files exist; adapter has not been started.
    AfterMaterialization,
    /// Adapter returned and its usage observation is durable; run is still `running`.
    AfterUsageObserved,
    /// Run entered `verifying`; whole process tree exit is proven; nothing is published yet.
    AfterVerifyingEntered,
}

pub trait ExecutionBarriers: Send + Sync {
    fn reach(&self, _run_id: Uuid, _point: DispatchPoint) {}
}

#[derive(Clone, Default)]
pub struct ExecutionRuntime {
    pub adapters: AdapterRegistry,
    pub barriers: Option<Arc<dyn ExecutionBarriers>>,
}

impl ExecutionRuntime {
    /// The quota observation for a profile's adapter (X1.5a). Advisory: nothing is persisted and
    /// readiness, admission and dispatch are unchanged.
    pub fn read_quota(
        &self,
        store: &crate::store::StateStore,
        profile_id: &str,
    ) -> Result<apollo_core::quota::QuotaObservation, apollo_core::runs::RunError> {
        use apollo_core::execution::ExecutionError;
        let profile = store.exec_get_profile(profile_id, None)?.ok_or_else(|| {
            apollo_core::runs::RunError::Execution(ExecutionError::ProfileNotFound(
                profile_id.to_string(),
            ))
        })?;
        let mut observation = match self.adapters.get(profile.adapter_kind) {
            Some(adapter) => adapter.read_quota(),
            None => apollo_core::quota::QuotaObservation::unknown(
                profile.adapter_kind.as_str(),
                "adapter_unavailable",
            ),
        };
        observation.observed_at = store
            .clock_now()
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        Ok(observation)
    }

    pub fn reach(&self, run_id: Uuid, point: DispatchPoint) {
        if let Some(barriers) = &self.barriers {
            barriers.reach(run_id, point);
        }
    }

    /// Explicit local readiness refresh for the profile's current revision. Takes no project
    /// or source input; an unregistered adapter is recorded as `not_installed`.
    pub fn probe_profile(
        &self,
        store: &crate::store::StateStore,
        data_root: &Path,
        profile_id: &str,
    ) -> Result<apollo_core::execution::ProfileStatus, apollo_core::runs::RunError> {
        use apollo_core::execution::ExecutionError;
        let profile = store.exec_get_profile(profile_id, None)?.ok_or_else(|| {
            apollo_core::runs::RunError::Execution(ExecutionError::ProfileNotFound(
                profile_id.to_string(),
            ))
        })?;
        let adapter = self.adapters.get(profile.adapter_kind);
        let credential_configured = match &profile.connection_id {
            Some(id) => match store.exec_credential_binding(id)? {
                Some(binding) if adapter.as_ref().is_some_and(|a| a.requires_credential()) => {
                    crate::credentials::credential_present(data_root, &binding)
                }
                Some(binding) => binding.configured,
                None => false,
            },
            None => false,
        };
        let observation = match adapter {
            Some(adapter) => adapter.probe(&ProbeInput {
                profile,
                credential_configured,
            }),
            None => ProbeObservation {
                adapter_version: None,
                executable_path_hash: None,
                config_fingerprint: None,
                account_identity: AccountIdentity::unknown(),
                capability_state: CapabilityState::NotInstalled,
                sign_in_state: SignInState::AuthUnknown,
                required_controls: RequiredControls {
                    non_interactive: ControlVerification::Unverified,
                    structured_output: ControlVerification::Unverified,
                    tool_disable_verified: ControlVerification::Unverified,
                    skill_disable_verified: ControlVerification::Unverified,
                    process_tree_kill_verified: ControlVerification::Unverified,
                    sign_in_probe_readonly: ControlVerification::Unverified,
                },
                unknown_fields: vec!["adapter".to_string()],
                cost_rates: None,
            },
        };
        store.exec_record_probe(profile_id, &observation)
    }
}

pub fn all_verified_controls() -> RequiredControls {
    RequiredControls {
        non_interactive: ControlVerification::Verified,
        structured_output: ControlVerification::Verified,
        tool_disable_verified: ControlVerification::Verified,
        skill_disable_verified: ControlVerification::Verified,
        process_tree_kill_verified: ControlVerification::Verified,
        sign_in_probe_readonly: ControlVerification::Verified,
    }
}

// ---------------------------------------------------------------------------------------------
// Offline fake adapters (C6.2 acceptance). Real CLI and cloud adapters are X1.2–X1.4 and C5.3a.
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FakeOutput {
    Valid,
    ToolCall,
    Malformed,
    /// Block until the cancel signal fires (used for Stop/revocation teardown).
    Hold,
    Timeout,
}

#[derive(Debug, Clone)]
pub enum FakeUsage {
    Reported {
        total_tokens: i64,
    },
    /// Reported tokens plus an authoritative actual cost.
    ReportedCost {
        total_tokens: i64,
        cost_micros_usd: i64,
    },
    /// Partial observation that knows a cost but not the full token count.
    PartialCost {
        cost_micros_usd: i64,
    },
    ReportedRequests {
        requests: i64,
    },
    Partial {
        input_tokens: i64,
    },
    Missing,
}

#[derive(Debug, Clone)]
pub struct FakeBehavior {
    pub probe: ProbeObservation,
    pub output: FakeOutput,
    pub usage: FakeUsage,
    pub model: Option<String>,
    pub model_version: Option<String>,
    pub adapter_version: Option<String>,
    pub endpoint: Option<String>,
    pub provider_request_id: Option<String>,
}

/// Deterministic fake CLI/cloud adapter. Counts every `execute` (the stand-in for a process
/// spawn or an HTTP request) and records the per-run files visible when it started.
pub struct FakeAdapter {
    kind: AdapterKind,
    behavior: Mutex<FakeBehavior>,
    executions: AtomicUsize,
    log: Mutex<Vec<FakeExecution>>,
    absent: AtomicBool,
    confirmed_absent_runs: Mutex<HashSet<Uuid>>,
}

#[derive(Debug, Clone)]
pub struct FakeExecution {
    pub run_id: Uuid,
    pub work_dir_files: Vec<String>,
    pub goal: String,
    pub timeout: Duration,
}

impl FakeAdapter {
    pub fn new(kind: AdapterKind) -> Arc<Self> {
        let account_identity = AccountIdentity::unknown();
        let sign_in_state = SignInState::SignedIn;
        Arc::new(Self {
            kind,
            behavior: Mutex::new(FakeBehavior {
                probe: ProbeObservation {
                    adapter_version: Some(format!("fake-{}-1.0", kind.as_str())),
                    executable_path_hash: Some(format!("{:0>64}", "ab12")),
                    config_fingerprint: Some(format!("{:0>64}", "cd34")),
                    account_identity,
                    capability_state: CapabilityState::Ready,
                    sign_in_state,
                    required_controls: all_verified_controls(),
                    unknown_fields: Vec::new(),
                    // Synthetic offline rates; never a live provider price.
                    cost_rates: kind
                        .is_cloud()
                        .then_some(apollo_core::execution::CostRates {
                            input_micros_per_mtok: 1_000_000,
                            output_micros_per_mtok: 4_000_000,
                        }),
                },
                output: FakeOutput::Valid,
                usage: if kind.is_cloud() {
                    FakeUsage::Reported { total_tokens: 1200 }
                } else {
                    FakeUsage::ReportedRequests { requests: 1 }
                },
                model: if kind.is_cloud() {
                    Some("fake-model".to_string())
                } else {
                    None
                },
                model_version: None,
                adapter_version: Some(format!("fake-{}-1.0", kind.as_str())),
                endpoint: if kind.is_cloud() {
                    Some("https://fake.invalid/v1".to_string())
                } else {
                    None
                },
                provider_request_id: if kind.is_cloud() {
                    Some("req-fake-0001".to_string())
                } else {
                    None
                },
            }),
            executions: AtomicUsize::new(0),
            log: Mutex::new(Vec::new()),
            absent: AtomicBool::new(true),
            confirmed_absent_runs: Mutex::new(HashSet::new()),
        })
    }

    pub fn configure(&self, f: impl FnOnce(&mut FakeBehavior)) {
        f(&mut self.behavior.lock().unwrap());
    }

    /// Number of times the adapter was started (a spawn or an HTTP request).
    pub fn executions(&self) -> usize {
        self.executions.load(Ordering::SeqCst)
    }

    pub fn execution_log(&self) -> Vec<FakeExecution> {
        self.log.lock().unwrap().clone()
    }

    /// Controls whether restart recovery can positively prove process/socket absence.
    pub fn set_absence_provable(&self, provable: bool) {
        self.absent.store(provable, Ordering::SeqCst);
    }

    pub fn absence_confirmations(&self) -> Vec<Uuid> {
        self.confirmed_absent_runs
            .lock()
            .unwrap()
            .iter()
            .copied()
            .collect()
    }

    fn observation(behavior: &FakeBehavior, kind: AdapterKind) -> UsageObservation {
        match &behavior.usage {
            FakeUsage::Reported { total_tokens } => UsageObservation {
                measurement: MeasurementStatus::Reported,
                amounts: UsageAmounts {
                    requests: Some(1),
                    input_tokens: Some(total_tokens / 2),
                    output_tokens: Some(total_tokens - total_tokens / 2),
                    total_tokens: Some(*total_tokens),
                    ..UsageAmounts::default()
                },
            },
            FakeUsage::ReportedCost {
                total_tokens,
                cost_micros_usd,
            } => UsageObservation {
                measurement: MeasurementStatus::Reported,
                amounts: UsageAmounts {
                    requests: Some(1),
                    input_tokens: Some(total_tokens / 2),
                    output_tokens: Some(total_tokens - total_tokens / 2),
                    total_tokens: Some(*total_tokens),
                    cost_micros_usd: Some(*cost_micros_usd),
                    ..UsageAmounts::default()
                },
            },
            FakeUsage::PartialCost { cost_micros_usd } => UsageObservation {
                measurement: MeasurementStatus::Partial,
                amounts: UsageAmounts {
                    requests: Some(1),
                    cost_micros_usd: Some(*cost_micros_usd),
                    ..UsageAmounts::default()
                },
            },
            FakeUsage::ReportedRequests { requests } => UsageObservation {
                measurement: MeasurementStatus::Reported,
                amounts: UsageAmounts {
                    requests: Some(*requests),
                    ..UsageAmounts::default()
                },
            },
            FakeUsage::Partial { input_tokens } => UsageObservation {
                measurement: MeasurementStatus::Partial,
                amounts: UsageAmounts {
                    input_tokens: Some(*input_tokens),
                    requests: if kind.is_cloud() { Some(1) } else { None },
                    ..UsageAmounts::default()
                },
            },
            FakeUsage::Missing => UsageObservation {
                measurement: MeasurementStatus::Missing,
                amounts: UsageAmounts::default(),
            },
        }
    }
}

impl ExecutionAdapter for FakeAdapter {
    fn adapter_kind(&self) -> AdapterKind {
        self.kind
    }

    fn probe(&self, input: &ProbeInput) -> ProbeObservation {
        let mut observation = self.behavior.lock().unwrap().probe.clone();
        if self.kind.is_cloud() {
            // Cloud probes check local private credential presence only.
            observation.sign_in_state = if input.credential_configured {
                SignInState::SignedIn
            } else {
                SignInState::NotSignedIn
            };
        }
        observation
    }

    #[allow(clippy::result_large_err)]
    fn execute(
        &self,
        request: &DispatchRequest<'_>,
        cancel: &dyn Fn() -> bool,
    ) -> Result<DispatchOutput, DispatchError> {
        self.executions.fetch_add(1, Ordering::SeqCst);
        let behavior = self.behavior.lock().unwrap().clone();
        let mut files: Vec<String> = std::fs::read_dir(request.work_dir)
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().to_string())
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        self.log.lock().unwrap().push(FakeExecution {
            run_id: request.run_id,
            work_dir_files: files,
            goal: request.goal.to_string(),
            timeout: request.timeout,
        });

        let usage = Self::observation(&behavior, self.kind);
        let resolved = ResolvedIdentity::from_evidence(
            self.kind,
            request.profile.destination_id.as_str(),
            behavior.adapter_version.clone(),
            behavior.endpoint.clone(),
            behavior.model.clone(),
            behavior.model_version.clone(),
        );
        match behavior.output {
            FakeOutput::Hold => {
                while !cancel() {
                    std::thread::sleep(Duration::from_millis(5));
                }
                return Err(DispatchError::Cancelled { usage: None });
            }
            FakeOutput::Timeout => {
                return Err(DispatchError::Failed {
                    reason: "execution_timeout",
                    usage: Some(usage),
                    resolved: Some(resolved),
                });
            }
            FakeOutput::ToolCall => {
                return Err(DispatchError::Failed {
                    reason: "tool_call_rejected",
                    usage: Some(usage),
                    resolved: Some(resolved),
                });
            }
            FakeOutput::Malformed => {
                return Err(DispatchError::Failed {
                    reason: "output_invalid",
                    usage: Some(usage),
                    resolved: Some(resolved),
                });
            }
            FakeOutput::Valid => {}
        }
        if cancel() {
            return Err(DispatchError::Cancelled { usage: Some(usage) });
        }
        let staged = compare_pinned_sources(request.goal, request.inputs[0], request.inputs[1])
            .map_err(|_| DispatchError::Failed {
                reason: "output_invalid",
                usage: Some(usage.clone()),
                resolved: Some(resolved.clone()),
            })?;
        Ok(DispatchOutput {
            staged,
            resolved,
            usage,
            provider_request_id: behavior.provider_request_id.clone(),
            working_dir_isolated: if self.kind.is_cloud() {
                ControlVerification::NotApplicable
            } else {
                ControlVerification::Verified
            },
            env_minimized: if self.kind.is_cloud() {
                ControlVerification::NotApplicable
            } else {
                ControlVerification::Verified
            },
        })
    }

    fn confirm_absent(&self, run_id: Uuid) -> bool {
        let provable = self.absent.load(Ordering::SeqCst);
        if provable {
            self.confirmed_absent_runs.lock().unwrap().insert(run_id);
        }
        provable
    }
}
