//! Service-owned Codex CLI adapter (`cli:codex`, X1.2).
//!
//! The executable comes from `APOLLO_CODEX_CLI_EXECUTABLE` or `codex.exe` on `PATH`. Probes run
//! only `--version` and `login status` (plus `doctor --json` for a pinned fixture) in an empty
//! scratch directory, all against one locked image. Dispatch runs no diagnostic: before any
//! per-run input exists, the dispatch gate locks the image, re-derives the pinned readiness
//! binding from its bytes and the current config, and the lock is held until `exec` exits. The
//! CLI gets the per-run directory as `cwd`, a cleared environment, the goal and pinned sources
//! on stdin, and lives in a per-run Job Object. Required controls stay `unverified` unless the
//! exact build is qualified. A `codex-cli` build without a table entry is blocked with
//! `control_unverified` at the probe and at the gate. A version Apollo does not recognize (including
//! the offline fixture in a build without `qualification-fixture`) is `unsupported_version`, listed
//! as `capability_unavailable`.
//!
//! A real `codex-cli` build is qualified only by a compiled-in qualified-build entry (contract
//! §4.3.9) with a non-empty evidence record, a `chatgpt` sign-in and every local managed-policy
//! source absent. The personal-use profile (§4.3.9a) settles account class, server-managed
//! exclusion and the probe-to-spawn binding. The production table is empty until CX-Q0 and
//! CX-Q1 are accepted, so production builds stay blocked. The dispatch gate
//! repeats the lookup. The same adapter runs reviewed report steps (workflows 6.1a).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use apollo_core::comparison::parse_json_strict_no_duplicate_keys;
use apollo_core::execution::{
    AccountIdentity, AdapterKind, CapabilityState, ControlVerification, MeasurementStatus,
    RequiredControls, ResolvedIdentity, SignInState, UsageAmounts, UsageObservation,
};
use apollo_core::sources::{sha256_hex, validate_markdown_bytes};
use apollo_core::workflows::{review_verdict_schema, step_prompt, writer_draft_schema, StepName};
use serde_json::Value;
use uuid::Uuid;

use super::cli_boundary::{
    attribute_metadata, content_state, fixture_attestation_valid, registry_key_state,
    BoundaryObservation, BuildKey, BuildTable, FixturePin, RegistryHive, RegistryKey,
};
use super::cli_supervision::{
    named_job_state, run_in_job, run_job_name, tree_kill_supported, Captured, Ended, JobTree,
    NamedJob, RunSpec,
};
use super::{
    binding_fingerprint, DispatchError, DispatchGate, DispatchGateRequest, DispatchOutput,
    DispatchRequest, ExecutionAdapter, ProbeInput, ProbeObservation,
};
use crate::provider::{comparison_output_schema, render_structured_comparison};

/// Service environment variable naming an explicit Codex CLI executable.
pub const EXECUTABLE_ENV: &str = "APOLLO_CODEX_CLI_EXECUTABLE";
/// Oldest Codex CLI whose `exec` flags match the contract hint table.
pub const MIN_CODEX_VERSION: (u64, u64, u64) = (0, 172, 0);
/// Synthetic offline fixture build. Its controls hold by construction; never a vendor binary.
pub const FIXTURE_BUILD: &str = "apollo-codex-fixture";
/// Test-only service variable carrying the SHA-256 of the one fixture image whose self-report
/// may be trusted. Only builds with the `qualification-fixture` feature read it.
#[cfg(feature = "qualification-fixture")]
pub const FIXTURE_PIN_ENV: &str = "APOLLO_CODEX_QUALIFIED_FIXTURE_SHA256";
/// Largest executable image whose bytes readiness can bind.
const MAX_IMAGE_HASH: u64 = 1024 * 1024 * 1024;
/// Identity the pinned fixture's `doctor --json` must report in addition to the image pin.
pub const FIXTURE_IDENTITY: &str =
    "d2dab5b4e3567ad69fb476000f3c38fb9fa5e9f0634a51672af2c710cbf5fe5c";
const QUALIFIED_FIXTURE_MAJOR: u64 = 1;
/// Names the `exec` flag bundle, `ALLOWED_ENV_KEYS`, the `CODEX_HOME`/`USERPROFILE` policy and
/// the managed-policy sources (§4.3.9). Any change to them changes this value.
pub const BOUNDARY_REVISION: &str = "codex-x1.2-r1";
/// The only sign-in mode a qualified-build entry can name.
pub const ACCOUNT_CLASS: &str = "chatgpt";
/// Registry key of Codex managed policy, observed under HKLM and HKCU.
pub const POLICY_REGISTRY_KEY: &str = r"SOFTWARE\Policies\OpenAI\Codex";
/// The only environment variables a Codex child process can receive.
pub const ALLOWED_ENV_KEYS: [&str; 9] = [
    "SystemRoot",
    "SystemDrive",
    "windir",
    "PATH",
    "PATHEXT",
    "TEMP",
    "TMP",
    "USERPROFILE",
    "CODEX_HOME",
];

const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_PROBE_OUTPUT: usize = 64 * 1024;
const MAX_EVENT_STREAM: usize = 4 * 1024 * 1024;
const MAX_FINAL_MESSAGE: u64 = 256 * 1024;
const SCHEMA_FILE: &str = "apollo-output-schema.json";
const OUTPUT_FILE: &str = "apollo-last-message.json";
const PROMPT_INSTRUCTIONS: &str = "Compare the two pinned Markdown revisions below for the goal. \
Reply with exactly one JSON object conforming to the provided output schema (apollo_comparison_v1). \
Do not run commands, read or write files, browse, or call any tool.";
const ALLOWED_ITEM_TYPES: [&str; 2] = ["agent_message", "reasoning"];
const TOOL_ITEM_TYPES: [&str; 6] = [
    "command_execution",
    "file_change",
    "mcp_tool_call",
    "web_search",
    "todo_list",
    "collab_tool_call",
];

/// Host configuration for the Codex child: the executable and read-only auth-home paths.
#[derive(Debug, Clone, Default)]
pub struct CodexCliConfig {
    /// Explicit executable; `None` searches `PATH` for `codex.exe`.
    pub executable: Option<PathBuf>,
    /// Passed as `CODEX_HOME` when set.
    pub codex_home: Option<PathBuf>,
    /// Passed as `USERPROFILE` (Codex's default auth-home parent) when set.
    pub user_profile: Option<PathBuf>,
    /// Directory of the file managed-policy sources (`requirements.toml`).
    pub managed_policy_dir: Option<PathBuf>,
    /// Registry managed-policy keys.
    pub policy_registry: Vec<RegistryKey>,
    /// SHA-256 of the exact offline fixture image whose `doctor` self-report is trusted. Only
    /// test wiring sets it, and only a `qualification-fixture` build has the field, so no
    /// production build can trust a fixture self-report.
    #[cfg(feature = "qualification-fixture")]
    #[doc(hidden)]
    pub qualified_fixture_image_sha256: Option<String>,
}

impl CodexCliConfig {
    pub fn from_env() -> Self {
        let non_empty = |key: &str| std::env::var_os(key).filter(|v| !v.is_empty());
        let program_data = non_empty("ProgramData")
            .map_or_else(|| PathBuf::from(r"C:\ProgramData"), PathBuf::from);
        let policy = |hive| RegistryKey {
            hive,
            subkey: POLICY_REGISTRY_KEY.to_string(),
        };
        Self {
            executable: non_empty(EXECUTABLE_ENV).map(PathBuf::from),
            codex_home: non_empty("CODEX_HOME").map(PathBuf::from),
            user_profile: non_empty("USERPROFILE").map(PathBuf::from),
            managed_policy_dir: Some(program_data.join("OpenAI").join("Codex")),
            policy_registry: vec![
                policy(RegistryHive::LocalMachine),
                policy(RegistryHive::CurrentUser),
            ],
            #[cfg(feature = "qualification-fixture")]
            qualified_fixture_image_sha256: fixture_pin_from_env(),
        }
    }

    fn auth_home(&self) -> Option<PathBuf> {
        self.codex_home
            .clone()
            .or_else(|| self.user_profile.as_ref().map(|p| p.join(".codex")))
    }
}

#[cfg(feature = "qualification-fixture")]
fn fixture_pin_from_env() -> Option<String> {
    std::env::var(FIXTURE_PIN_ENV)
        .ok()
        .filter(|pin| pin.len() == 64 && pin.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(|pin| pin.to_ascii_lowercase())
}

/// Called with the run id after the exec job is terminated and before absence is checked.
pub type TeardownObserver = Arc<dyn Fn(Uuid) + Send + Sync>;

pub struct CodexCliAdapter {
    config: CodexCliConfig,
    /// PIDs started per in-flight run (this service instance only).
    active: Mutex<HashMap<Uuid, Vec<u32>>>,
    /// Per-run jobs whose teardown was not proven. They stay open: closing the last handle
    /// would remove the job's name and hide any member that survived.
    unresolved: Mutex<HashMap<Uuid, JobTree>>,
    /// Runs whose retained job later reported zero members.
    proven_absent: Mutex<HashSet<Uuid>>,
    dispatches: AtomicUsize,
    teardown_observer: Mutex<Option<TeardownObserver>>,
    table: BuildTable,
    /// Synthetic-fixture image approved by trusted test wiring for a table entry.
    synthetic_pin: Mutex<FixturePin>,
    boundary_revision: Mutex<String>,
    /// Account class each readiness probe observed, by the binding it produced. The dispatch
    /// gate reads it for the pinned binding; a missing record is `unknown`.
    probed_class: Mutex<HashMap<String, &'static str>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Build {
    Codex((u64, u64, u64)),
    Fixture((u64, u64, u64)),
    Unrecognized,
}

enum Unresolved {
    Missing,
    Unsupported,
}

#[derive(Default)]
struct EventSummary {
    tool_call: bool,
    /// §4.3.9a: the turn reported managed requirements (any key naming them, at any depth).
    managed: bool,
    /// §4.3.9a: the turn reported an effective model other than the pinned `-m`.
    model_changed: bool,
    failed: bool,
    invalid: bool,
    completed: bool,
    usage: UsageAmounts,
}

impl CodexCliAdapter {
    pub fn new(config: CodexCliConfig) -> Self {
        Self {
            config,
            active: Mutex::new(HashMap::new()),
            unresolved: Mutex::new(HashMap::new()),
            proven_absent: Mutex::new(HashSet::new()),
            dispatches: AtomicUsize::new(0),
            teardown_observer: Mutex::new(None),
            table: BuildTable::production(AdapterKind::CliCodex),
            synthetic_pin: Mutex::new(FixturePin::default()),
            boundary_revision: Mutex::new(BOUNDARY_REVISION.to_string()),
            probed_class: Mutex::new(HashMap::new()),
        }
    }

    /// Test-only: the qualified-build table's fixture entries.
    #[cfg(feature = "qualification-fixture")]
    pub fn table(&self) -> &BuildTable {
        &self.table
    }

    /// Test-only: models a rebuilt adapter whose boundary bundle changed.
    #[cfg(feature = "qualification-fixture")]
    pub fn set_boundary_revision(&self, revision: &str) {
        *self.boundary_revision.lock().unwrap() = revision.to_string();
    }

    /// Test-only: approves `image_sha256` as the synthetic fixture image for table entries.
    #[cfg(feature = "qualification-fixture")]
    pub fn set_synthetic_provenance(&self, image_sha256: &str) {
        *self.synthetic_pin.lock().unwrap() = FixturePin {
            image_sha256: Some(image_sha256.to_ascii_lowercase()),
            identity: Some(FIXTURE_IDENTITY.to_string()),
        };
    }

    fn revision(&self) -> String {
        self.boundary_revision.lock().unwrap().clone()
    }

    fn fixture_provenance(&self, image: &LockedImage) -> bool {
        self.synthetic_pin
            .lock()
            .unwrap()
            .provenance(FIXTURE_IDENTITY, image)
    }

    /// The live boundary observations (§4.3.9): credential metadata and managed policy.
    fn boundary_observation(&self) -> BoundaryObservation {
        let mut observation = BoundaryObservation::default();
        let home = self.config.auth_home();
        let in_home = |name: &str, observe: fn(&Path) -> String| {
            home.as_ref()
                .map_or_else(|| "unresolved".to_string(), |dir| observe(&dir.join(name)))
        };
        observation.record("credential", in_home("auth.json", attribute_metadata));
        observation.record(
            "policy_legacy",
            in_home("managed_config.toml", content_state),
        );
        observation.record(
            "policy_dir",
            self.config
                .managed_policy_dir
                .as_deref()
                .map_or_else(|| "unresolved".to_string(), content_state),
        );
        for (i, source) in self.config.policy_registry.iter().enumerate() {
            observation.record(&format!("policy_registry:{i}"), registry_key_state(source));
        }
        observation
    }

    /// Re-runs `doctor --json` on the locked image and checks it attests the synthetic fixture
    /// identity. Without fixture provenance no child starts.
    fn attest(&self, image: &LockedImage) -> bool {
        if !self.fixture_provenance(image) {
            return false;
        }
        let Some(scratch) = ScratchDir::create() else {
            return false;
        };
        self.run_probe(&image.launch_path, &["doctor", "--json"], scratch.path())
            .is_some_and(|c| {
                c.ended == Ended::Exited(Some(0))
                    && fixture_attestation_valid(&c.stdout, FIXTURE_BUILD, FIXTURE_IDENTITY)
            })
    }

    /// Qualified only by a table entry for this exact image, boundary and account class with a
    /// non-empty evidence record, with local policy absent, for a profile pinned to the entry's
    /// model (§4.3.9a). An unpinned profile never runs on a reviewed entry: the CLI's configured
    /// default was not qualified.
    fn table_qualified(
        &self,
        version: &str,
        image: &LockedImage,
        observation: &BoundaryObservation,
        account_class: &str,
        model: Option<&str>,
        attested: impl FnOnce() -> bool,
    ) -> bool {
        let Some(semver) = version.split_whitespace().nth(1) else {
            return false;
        };
        if account_class != ACCOUNT_CLASS || !policy_absent(observation) {
            return false;
        }
        let Some(entry) = self.table.lookup(&BuildKey {
            version: semver,
            image_sha256: &image.image_sha256,
            boundary_revision: &self.revision(),
            account_class,
        }) else {
            return false;
        };
        !entry.evidence_record.is_empty()
            && entry.admits_model(model)
            && (!entry.synthetic() || (self.fixture_provenance(image) && attested()))
    }

    pub fn from_env() -> Self {
        Self::new(CodexCliConfig::from_env())
    }

    /// Number of attempts that reached `execute` (each one starts at most one `exec`).
    pub fn dispatch_count(&self) -> usize {
        self.dispatches.load(Ordering::SeqCst)
    }

    /// PIDs this instance started for an in-flight run.
    /// Qualification fault injection: the observer runs between job termination and the
    /// absence proof. It cannot skip either, so it can only make an outcome more conservative.
    #[doc(hidden)]
    pub fn set_teardown_observer(&self, observer: Option<TeardownObserver>) {
        *self.teardown_observer.lock().unwrap() = observer;
    }

    pub fn active_pids(&self, run_id: Uuid) -> Vec<u32> {
        self.active
            .lock()
            .unwrap()
            .get(&run_id)
            .cloned()
            .unwrap_or_default()
    }

    fn resolve_executable(&self) -> Result<PathBuf, Unresolved> {
        if let Some(path) = &self.config.executable {
            if !path.is_absolute() || !path.is_file() {
                return Err(Unresolved::Missing);
            }
            return if is_exe(path) {
                Ok(path.clone())
            } else {
                Err(Unresolved::Unsupported)
            };
        }
        let search = std::env::var_os("PATH").unwrap_or_default();
        let mut launcher_only = false;
        for dir in std::env::split_paths(&search) {
            let exe = dir.join("codex.exe");
            if exe.is_absolute() && exe.is_file() {
                return Ok(exe);
            }
            launcher_only |= ["codex.cmd", "codex.ps1", "codex"]
                .iter()
                .any(|name| dir.join(name).is_file());
        }
        Err(if launcher_only {
            Unresolved::Unsupported
        } else {
            Unresolved::Missing
        })
    }

    fn child_env(&self, exe: &Path, temp: &Path) -> Vec<(OsString, OsString)> {
        let mut env = Vec::new();
        let system_root = std::env::var_os("SystemRoot");
        for key in ["SystemRoot", "SystemDrive", "windir"] {
            if let Some(value) = std::env::var_os(key) {
                env.push((OsString::from(key), value));
            }
        }
        let mut path_dirs = Vec::new();
        if let Some(root) = &system_root {
            path_dirs.push(Path::new(root).join("System32"));
            path_dirs.push(PathBuf::from(root));
        }
        if let Some(dir) = exe.parent() {
            path_dirs.push(dir.to_path_buf());
        }
        if let Ok(path) = std::env::join_paths(path_dirs) {
            env.push((OsString::from("PATH"), path));
        }
        env.push((OsString::from("PATHEXT"), OsString::from(".EXE")));
        env.push((OsString::from("TEMP"), temp.as_os_str().to_owned()));
        env.push((OsString::from("TMP"), temp.as_os_str().to_owned()));
        if let Some(profile) = &self.config.user_profile {
            env.push((
                OsString::from("USERPROFILE"),
                profile.as_os_str().to_owned(),
            ));
        }
        if let Some(home) = &self.config.codex_home {
            env.push((OsString::from("CODEX_HOME"), home.as_os_str().to_owned()));
        }
        env
    }

    fn command(&self, exe: &Path, args: &[&OsStr], cwd: &Path) -> Command {
        let mut cmd = Command::new(exe);
        cmd.args(args)
            .current_dir(cwd)
            .env_clear()
            .envs(self.child_env(exe, cwd));
        cmd
    }

    /// Input-free probe in its own unnamed job: no stdin, no per-run paths.
    fn run_probe(&self, exe: &Path, args: &[&str], cwd: &Path) -> Option<Captured> {
        let job = JobTree::create(None).ok()?;
        let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        run_in_job(
            &job,
            self.command(exe, &args, cwd),
            RunSpec {
                stdin: None,
                timeout: PROBE_TIMEOUT,
                max_stdout: MAX_PROBE_OUTPUT,
                after_terminate: None,
            },
            &|| false,
            &mut |_| {},
        )
        .ok()
    }

    /// The build `version` names on this exact image. A fixture build is recognized only when
    /// the image bytes match the test-only pin; its self-report alone never qualifies it.
    fn build_of(&self, image: &LockedImage, version: &str) -> Build {
        match classify(version) {
            Build::Fixture(_) if !self.fixture_pinned(image) => Build::Unrecognized,
            other => other,
        }
    }

    #[cfg(feature = "qualification-fixture")]
    fn fixture_pinned(&self, image: &LockedImage) -> bool {
        self.config
            .qualified_fixture_image_sha256
            .as_deref()
            .is_some_and(|pin| pin.eq_ignore_ascii_case(&image.image_sha256))
    }

    #[cfg(not(feature = "qualification-fixture"))]
    fn fixture_pinned(&self, _image: &LockedImage) -> bool {
        false
    }

    /// Binds `config.toml` content, the boundary revision and every boundary observation.
    fn config_fingerprint(&self, observation: &BoundaryObservation) -> String {
        let config = self.config.auth_home().map_or_else(
            || "unresolved".to_string(),
            |home| content_state(&home.join("config.toml")),
        );
        sha256_hex(
            format!(
                "codex|{}|{config}|{}",
                self.revision(),
                observation.digest()
            )
            .as_bytes(),
        )
    }

    fn observation(
        &self,
        capability_state: CapabilityState,
        unknown: &[&str],
        tree_kill: ControlVerification,
    ) -> ProbeObservation {
        ProbeObservation {
            adapter_version: None,
            executable_path_hash: None,
            config_fingerprint: None,
            account_identity: AccountIdentity::unknown(),
            capability_state,
            sign_in_state: SignInState::AuthUnknown,
            required_controls: controls(ControlVerification::Unverified, tree_kill),
            unknown_fields: unknown.iter().map(|s| s.to_string()).collect(),
            cost_rates: None,
        }
    }

    /// `Some` when this instance retained the run's job after unproven teardown: absence is
    /// proven only once that job reports zero members.
    fn retained_absence(&self, run_id: Uuid) -> Option<bool> {
        if self.proven_absent.lock().unwrap().contains(&run_id) {
            return Some(true);
        }
        let mut jobs = self.unresolved.lock().unwrap();
        let job = jobs.get(&run_id)?;
        if job.active_processes().ok() != Some(0) {
            return Some(false);
        }
        jobs.remove(&run_id);
        self.proven_absent.lock().unwrap().insert(run_id);
        Some(true)
    }

    fn track(&self, run_id: Uuid, pid: u32) {
        self.active
            .lock()
            .unwrap()
            .entry(run_id)
            .or_default()
            .push(pid);
    }

    /// One `codex exec` turn under the pinned bundle: the prompt on stdin, `schema` as the
    /// strict output schema, the run's isolated directory as `cwd` and a per-run Job Object.
    /// Returns the final message bytes. Used by comparison and by both report steps.
    #[allow(clippy::result_large_err, clippy::too_many_arguments)]
    fn exec_turn(
        &self,
        run_id: Uuid,
        gate: &GatedImage,
        work_dir: &Path,
        profile: &super::ProfileRecord,
        prompt: &str,
        schema: &Value,
        deadline: Instant,
        cancel: &dyn Fn() -> bool,
    ) -> Result<TurnOutput, DispatchError> {
        let refused = |reason: &'static str| DispatchError::Refused { reason };
        if !work_dir_is_isolated(work_dir, run_id) {
            return Err(refused("provider_error"));
        }
        // The gate's handle still locks the image; neither the config nor the launch path may
        // drift before the child starts.
        if self.config_fingerprint(&self.boundary_observation()) != gate.config_fingerprint
            || !gate.image.launch_path_intact()
        {
            return Err(refused("readiness_stale"));
        }
        let resolved = ResolvedIdentity::from_evidence(
            AdapterKind::CliCodex,
            profile.destination_id.as_str(),
            Some(gate.version.clone()),
            None,
            None,
            None,
        );
        let exe = gate.image.launch_path.as_path();

        // A pinned model is one `-m` value; the gate already refused anything that could read as
        // a flag, and this repeats the check before the child starts.
        let model = profile.requested_model.as_deref();
        if model.is_some_and(|m| !model_name_ok(m)) {
            return Err(refused("provider_error"));
        }
        let schema = serde_json::to_vec_pretty(schema).map_err(|_| refused("provider_error"))?;
        std::fs::write(work_dir.join(SCHEMA_FILE), schema)
            .map_err(|_| refused("provider_error"))?;

        let job =
            JobTree::create(Some(&run_job_name(run_id))).map_err(|_| refused("provider_error"))?;
        self.active.lock().unwrap().insert(run_id, Vec::new());
        let _active = ActiveRun {
            adapter: self,
            run_id,
        };
        let mut on_spawn = |pid| self.track(run_id, pid);
        let observer = self.teardown_observer.lock().unwrap().clone();
        let after_terminate = observer.map(|observe| move || observe(run_id));

        let schema_path = work_dir.join(SCHEMA_FILE);
        let output_path = work_dir.join(OUTPUT_FILE);
        let exec_owned = exec_argv(&schema_path, &output_path, work_dir, model);
        let exec_args: Vec<&OsStr> = exec_owned.iter().map(OsString::as_os_str).collect();
        let run = run_in_job(
            &job,
            self.command(exe, &exec_args, work_dir),
            RunSpec {
                stdin: Some(prompt.as_bytes()),
                timeout: deadline.saturating_duration_since(Instant::now()),
                max_stdout: MAX_EVENT_STREAM,
                after_terminate: after_terminate.as_ref().map(|f| f as &dyn Fn()),
            },
            cancel,
            &mut on_spawn,
        )
        .map_err(|_| refused("provider_error"))?;
        if !run.tree_cleared {
            self.unresolved.lock().unwrap().insert(run_id, job);
        }

        let events = summarize_events(&run.stdout, model);
        let usage = events.completed.then(|| UsageObservation {
            measurement: MeasurementStatus::Reported,
            amounts: UsageAmounts {
                requests: Some(1),
                ..events.usage.clone()
            },
        });
        dispatch_ended(run.ended, run.tree_cleared, usage.clone(), &resolved)?;
        let exit_code = match run.ended {
            Ended::Exited(code) => code,
            _ => None,
        };
        let fail_with = |reason: &'static str| DispatchError::Failed {
            reason,
            usage: usage.clone(),
            resolved: Some(resolved.clone()),
        };
        if events.tool_call {
            return Err(fail_with("tool_call_rejected"));
        }
        // §4.3.9a: managed requirements or a changed effective model void the qualified controls.
        if events.managed || events.model_changed {
            return Err(fail_with("control_unverified"));
        }
        if exit_code != Some(0) || events.failed {
            return Err(fail_with("provider_error"));
        }
        if events.invalid || !events.completed {
            return Err(fail_with("output_invalid"));
        }
        let message = read_bounded_file(&output_path).ok_or_else(|| fail_with("output_invalid"))?;
        Ok(TurnOutput {
            message,
            usage,
            resolved,
        })
    }
}

/// The `exec` flag bundle of `boundary_revision`, in order. A pinned model is exactly one
/// `-m <model>` after it, and the stdin marker `-` is always the last argument (§4.3.9 Model).
pub const EXEC_FLAGS: [&str; 12] = [
    "--json",
    "--output-schema",
    "-o",
    "-s",
    "-a",
    "--ephemeral",
    "--ignore-user-config",
    "--ignore-rules",
    "--skip-git-repo-check",
    "-C",
    "-m",
    "-",
];

/// The exact `exec` argv of one turn. Shared by the dispatch path and the test-only launcher.
fn exec_argv(schema: &Path, output: &Path, work_dir: &Path, model: Option<&str>) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec![
        "exec".into(),
        "--json".into(),
        "--output-schema".into(),
        schema.as_os_str().to_owned(),
        "-o".into(),
        output.as_os_str().to_owned(),
        "-s".into(),
        "read-only".into(),
        "-a".into(),
        "never".into(),
        "--ephemeral".into(),
        "--ignore-user-config".into(),
        "--ignore-rules".into(),
        "--skip-git-repo-check".into(),
        "-C".into(),
        work_dir.as_os_str().to_owned(),
    ];
    if let Some(model) = model {
        args.extend(["-m".into(), model.into()]);
    }
    args.push("-".into());
    args
}

/// The narrow surface of the test-only qualification launcher (§4.3.9 Qualification launcher).
/// It exposes the production primitives the launcher must reuse, never a way to qualify a build:
/// nothing here reads or writes the table, constructs an entry or starts a turn on its own.
#[doc(hidden)]
pub mod qualification {
    use super::*;

    /// The production locked image: writers and rename/delete denied, hashed through the handle,
    /// launched from the handle's final path.
    pub struct Image(LockedImage);

    impl Image {
        pub fn open(exe: &Path) -> Option<Self> {
            LockedImage::open(exe).map(Self)
        }
        pub fn sha256(&self) -> &str {
            &self.0.image_sha256
        }
        pub fn launch_path(&self) -> &Path {
            &self.0.launch_path
        }
        /// The launch path still names the locked file.
        pub fn intact(&self) -> bool {
            self.0.launch_path_intact()
        }
    }

    /// The production child command: cleared environment, the `ALLOWED_ENV_KEYS` set, the
    /// configured `CODEX_HOME` and `USERPROFILE`, `cwd` as its temp folder.
    pub fn command(config: &CodexCliConfig, image: &Image, args: &[&OsStr], cwd: &Path) -> Command {
        CodexCliAdapter::new(config.clone()).command(image.launch_path(), args, cwd)
    }

    /// The executable production resolves for `config`: the explicit path, else the first
    /// `codex.exe` on `PATH`. `None` when production would not start one.
    pub fn resolve_executable(config: &CodexCliConfig) -> Option<PathBuf> {
        CodexCliAdapter::new(config.clone())
            .resolve_executable()
            .ok()
    }

    /// The production `exec` argv of one turn.
    pub fn exec_argv(
        schema: &Path,
        output: &Path,
        work_dir: &Path,
        model: Option<&str>,
    ) -> Vec<OsString> {
        super::exec_argv(schema, output, work_dir, model)
    }

    /// What the production reader concludes from one turn's event stream (§4.3.9a).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct TurnFacts {
        pub completed: bool,
        pub tool_call: bool,
        pub managed: bool,
        pub model_changed: bool,
        pub failed: bool,
        pub invalid: bool,
        pub input_tokens: Option<i64>,
        pub output_tokens: Option<i64>,
    }

    pub fn turn_facts(stdout: &[u8], pinned_model: Option<&str>) -> TurnFacts {
        let s = summarize_events(stdout, pinned_model);
        TurnFacts {
            completed: s.completed,
            tool_call: s.tool_call,
            managed: s.managed,
            model_changed: s.model_changed,
            failed: s.failed,
            invalid: s.invalid,
            input_tokens: s.usage.input_tokens,
            output_tokens: s.usage.output_tokens,
        }
    }

    /// The first `--version` line when it is short plain ASCII.
    pub fn version(stdout: &[u8]) -> Option<String> {
        parse_version_line(stdout)
    }

    /// `chatgpt`, `api_key` or `unknown`, as the production probe classifies `login status`.
    pub fn account_class(captured: &Captured) -> &'static str {
        account_class_from(captured)
    }

    /// The production comparison prompt of two pinned sources, as one CX-Q1 turn sends it.
    pub fn comparison_prompt(
        goal: &str,
        left: &apollo_core::sources::PinnedSource,
        right: &apollo_core::sources::PinnedSource,
    ) -> Option<String> {
        build_prompt(goal, left, right)
    }

    /// The production structured-output schema of a comparison turn.
    pub fn comparison_schema() -> Value {
        comparison_output_schema()
    }

    /// Every local managed-policy source of §4.3.9 is absent for this configuration.
    pub fn local_policy_absent(config: &CodexCliConfig) -> bool {
        policy_absent(&CodexCliAdapter::new(config.clone()).boundary_observation())
    }
}

/// The final message of one `exec` turn with its usage and resolved identity.
struct TurnOutput {
    message: Vec<u8>,
    usage: Option<UsageObservation>,
    resolved: ResolvedIdentity,
}

impl crate::reviewed_report::ReportStepAdapter for CodexCliAdapter {
    fn adapter_kind(&self) -> AdapterKind {
        AdapterKind::CliCodex
    }

    /// One report step (workflows 6.1a): the same dispatch gate as a comparison attempt, then
    /// one `exec` turn with the step's role instructions and strict output schema.
    #[allow(clippy::result_large_err)]
    fn run_step(
        &self,
        request: &crate::reviewed_report::StepRequest<'_>,
        cancel: &dyn Fn() -> bool,
    ) -> Result<crate::reviewed_report::StepOutput, DispatchError> {
        self.dispatches.fetch_add(1, Ordering::SeqCst);
        let deadline = Instant::now() + request.timeout;
        let refused = |reason: &'static str| DispatchError::Refused { reason };
        if cancel() {
            return Err(DispatchError::Cancelled { usage: None });
        }
        let binding = request.binding;
        let gate = ExecutionAdapter::verify_dispatch_gate(
            self,
            &DispatchGateRequest {
                run_id: request.run_id,
                profile: &binding.profile,
                pinned_readiness_fingerprint: &binding.readiness_fingerprint,
                pinned_adapter_version: binding.adapter_version.as_deref(),
            },
        )
        .map_err(refused)?;
        let gate = gate
            .downcast_ref::<GatedImage>()
            .filter(|gate| gate.run_id == request.run_id)
            .ok_or(refused("readiness_stale"))?;
        let prompt = step_prompt(
            request.step,
            &binding.profile.role_label,
            request.sources,
            request.input,
        )
        .ok_or(refused("output_invalid"))?;
        let schema = match request.step {
            StepName::Write => writer_draft_schema(),
            StepName::Review => review_verdict_schema(),
        };
        let turn = self.exec_turn(
            request.run_id,
            gate,
            request.work_dir,
            &binding.profile,
            &prompt,
            &schema,
            deadline,
            cancel,
        )?;
        if cancel() {
            return Err(DispatchError::Cancelled { usage: turn.usage });
        }
        Ok(crate::reviewed_report::StepOutput {
            body: turn.message,
            resolved: turn.resolved,
            usage: turn.usage.unwrap_or(UsageObservation {
                measurement: MeasurementStatus::Missing,
                amounts: UsageAmounts::default(),
            }),
            provider_request_id: None,
        })
    }
}

impl ExecutionAdapter for CodexCliAdapter {
    fn adapter_kind(&self) -> AdapterKind {
        AdapterKind::CliCodex
    }

    fn probe(&self, input: &ProbeInput) -> ProbeObservation {
        let tree_kill = if tree_kill_supported() {
            ControlVerification::Verified
        } else {
            ControlVerification::Unverified
        };
        let exe = match self.resolve_executable() {
            Ok(exe) => exe,
            Err(Unresolved::Missing) => {
                return self.observation(CapabilityState::NotInstalled, &["executable"], tree_kill)
            }
            Err(Unresolved::Unsupported) => {
                return self.observation(
                    CapabilityState::UnsupportedVersion,
                    &["executable_launcher"],
                    tree_kill,
                )
            }
        };
        // Every sub-probe and the recorded binding use this one locked image.
        let Some(image) = LockedImage::open(&exe) else {
            return self.observation(
                CapabilityState::CapabilityUnknown,
                &["executable_image"],
                tree_kill,
            );
        };
        let Some(scratch) = ScratchDir::create() else {
            return self.observation(CapabilityState::CapabilityUnknown, &["scratch"], tree_kill);
        };
        let launch = image.launch_path.as_path();
        let boundary = self.boundary_observation();
        let config_fingerprint = self.config_fingerprint(&boundary);

        let version = self
            .run_probe(launch, &["--version"], scratch.path())
            .filter(|c| c.ended == Ended::Exited(Some(0)))
            .and_then(|c| parse_version_line(&c.stdout));
        let Some(version) = version else {
            let mut obs = self.observation(
                CapabilityState::CapabilityUnknown,
                &["adapter_version"],
                tree_kill,
            );
            obs.executable_path_hash = Some(image.fingerprint.clone());
            return obs;
        };
        let build = self.build_of(&image, &version);
        let capability_state = if qualified(build) {
            CapabilityState::Ready
        } else {
            CapabilityState::UnsupportedVersion
        };
        let login = self.run_probe(launch, &["login", "status"], scratch.path());
        let sign_in_state = login
            .as_ref()
            .map(sign_in_from)
            .unwrap_or(SignInState::AuthUnknown);
        let account_class = login.as_ref().map_or("unknown", account_class_from);

        let mut unknown_fields = Vec::new();
        let mut required_controls = controls(ControlVerification::Unverified, tree_kill);
        let mut account_identity = AccountIdentity::unknown();
        // Only the pinned fixture image's self-report is trusted; other builds stay unverified.
        if matches!(build, Build::Fixture(_)) && qualified(build) {
            match self
                .run_probe(launch, &["doctor", "--json"], scratch.path())
                .filter(|c| c.ended == Ended::Exited(Some(0)))
                .and_then(|c| parse_fixture_doctor(&c.stdout))
            {
                Some((reported, account)) => {
                    required_controls = RequiredControls {
                        process_tree_kill_verified: tree_kill,
                        ..reported
                    };
                    if let Some(account) = account {
                        account_identity =
                            AccountIdentity::verified(sha256_hex(account.as_bytes()));
                    }
                }
                None => unknown_fields.push("doctor".to_string()),
            }
        }
        if matches!(build, Build::Codex(_)) && qualified(build) {
            let model = input.profile.requested_model.as_deref();
            let table_qualified =
                self.table_qualified(&version, &image, &boundary, account_class, model, || {
                    self.attest(&image)
                });
            if table_qualified {
                required_controls = controls(ControlVerification::Verified, tree_kill);
            } else {
                unknown_fields.push("qualified_build".to_string());
            }
        }
        if account_identity.fingerprint.is_none() {
            unknown_fields.push("account_identity".to_string());
        }
        // Observations bind only the image and config they were taken against.
        let drifted = self.config_fingerprint(&self.boundary_observation()) != config_fingerprint;
        if !image.launch_path_intact() || drifted {
            return self.observation(
                CapabilityState::CapabilityUnknown,
                &["readiness_binding"],
                tree_kill,
            );
        }

        let binding = binding_fingerprint(
            Some(&image.fingerprint),
            Some(&version),
            Some(&config_fingerprint),
        );
        self.probed_class
            .lock()
            .unwrap()
            .insert(binding, account_class);
        ProbeObservation {
            adapter_version: Some(version),
            executable_path_hash: Some(image.fingerprint.clone()),
            config_fingerprint: Some(config_fingerprint),
            account_identity,
            capability_state,
            sign_in_state,
            required_controls,
            unknown_fields,
            cost_rates: None,
        }
    }

    fn verify_dispatch_gate(
        &self,
        request: &DispatchGateRequest<'_>,
    ) -> Result<DispatchGate, &'static str> {
        let stale = "readiness_stale";
        let exe = self.resolve_executable().map_err(|_| stale)?;
        let image = LockedImage::open(&exe).ok_or(stale)?;
        let version = request.pinned_adapter_version.ok_or(stale)?;
        let build = self.build_of(&image, version);
        if !qualified(build) {
            return Err(stale);
        }
        let observation = self.boundary_observation();
        let config_fingerprint = self.config_fingerprint(&observation);
        let observed = binding_fingerprint(
            Some(&image.fingerprint),
            Some(version),
            Some(&config_fingerprint),
        );
        if observed != request.pinned_readiness_fingerprint {
            return Err(stale);
        }
        // A real build re-qualifies against the table with the account class its readiness
        // probe observed and a fresh policy observation; fresh readiness never stands in.
        if matches!(build, Build::Codex(_)) {
            let account_class = self
                .probed_class
                .lock()
                .unwrap()
                .get(request.pinned_readiness_fingerprint)
                .copied()
                .unwrap_or("unknown");
            let model = request.profile.requested_model.as_deref();
            if !self.table_qualified(version, &image, &observation, account_class, model, || {
                self.attest(&image)
            }) {
                return Err("control_unverified");
            }
        }
        // Refused before the service writes any per-run input (§4.3.9).
        if request
            .profile
            .requested_model
            .as_deref()
            .is_some_and(|m| !model_name_ok(m))
        {
            return Err("provider_error");
        }
        Ok(Box::new(GatedImage {
            run_id: request.run_id,
            version: version.to_string(),
            config_fingerprint,
            image,
        }))
    }

    #[allow(clippy::result_large_err)]
    fn execute(
        &self,
        request: &DispatchRequest<'_>,
        cancel: &dyn Fn() -> bool,
    ) -> Result<DispatchOutput, DispatchError> {
        self.dispatches.fetch_add(1, Ordering::SeqCst);
        let deadline = Instant::now() + request.timeout;
        let refused = |reason: &'static str| DispatchError::Refused { reason };
        if cancel() {
            return Err(DispatchError::Cancelled { usage: None });
        }
        let gate = request
            .gate
            .downcast_ref::<GatedImage>()
            .filter(|gate| gate.run_id == request.run_id)
            .ok_or(refused("readiness_stale"))?;
        let [left, right] = request.inputs;
        let prompt = build_prompt(request.goal, left, right).ok_or(refused("output_invalid"))?;
        let turn = self.exec_turn(
            request.run_id,
            gate,
            request.work_dir,
            request.profile,
            &prompt,
            &comparison_output_schema(),
            deadline,
            cancel,
        )?;
        let TurnOutput {
            message,
            usage,
            resolved,
        } = turn;
        let fail_with = |reason: &'static str| DispatchError::Failed {
            reason,
            usage: usage.clone(),
            resolved: Some(resolved.clone()),
        };
        let staged = render_structured_comparison(request.goal, left, right, &message)
            .map_err(|_| fail_with("output_invalid"))?;
        if cancel() {
            return Err(DispatchError::Cancelled { usage });
        }
        Ok(DispatchOutput {
            staged,
            resolved,
            usage: usage.unwrap_or(UsageObservation {
                measurement: MeasurementStatus::Missing,
                amounts: UsageAmounts::default(),
            }),
            provider_request_id: None,
            working_dir_isolated: ControlVerification::Verified,
            env_minimized: ControlVerification::Verified,
        })
    }

    fn read_quota(&self) -> apollo_core::quota::QuotaObservation {
        // The App Server read ships only after its auth and distribution model is qualified.
        apollo_core::quota::QuotaObservation::unknown(
            AdapterKind::CliCodex.as_str(),
            "codex_read_unqualified",
        )
    }

    fn confirm_absent(&self, run_id: Uuid) -> bool {
        if self.active.lock().unwrap().contains_key(&run_id) {
            return false;
        }
        if let Some(proven) = self.retained_absence(run_id) {
            return proven;
        }
        matches!(
            named_job_state(&run_job_name(run_id)),
            NamedJob::Absent
                | NamedJob::Present {
                    active_processes: 0
                }
        )
    }

    fn confirm_unresolved_absent(&self, run_id: Uuid) -> bool {
        !self.active.lock().unwrap().contains_key(&run_id)
            && self.retained_absence(run_id).unwrap_or(false)
    }
}

/// Dispatch gate evidence: the locked image, the pinned version and the config digest it
/// matched. The service holds it until `execute` returns, so the image stays locked through
/// process creation.
struct GatedImage {
    run_id: Uuid,
    version: String,
    config_fingerprint: String,
    image: LockedImage,
}

struct ActiveRun<'a> {
    adapter: &'a CodexCliAdapter,
    run_id: Uuid,
}

impl Drop for ActiveRun<'_> {
    fn drop(&mut self) {
        self.adapter.active.lock().unwrap().remove(&self.run_id);
    }
}

/// Empty probe working directory outside any project; removed on drop.
pub(super) struct ScratchDir(PathBuf);

impl ScratchDir {
    fn create() -> Option<Self> {
        Self::create_with("apollo-codex-probe")
    }

    pub(super) fn create_with(prefix: &str) -> Option<Self> {
        let dir = std::env::temp_dir().join(format!("{prefix}-{}", Uuid::new_v4()));
        std::fs::create_dir(&dir).ok()?;
        Some(Self(dir))
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(super) fn controls(
    reported: ControlVerification,
    tree_kill: ControlVerification,
) -> RequiredControls {
    RequiredControls {
        non_interactive: reported,
        structured_output: reported,
        tool_disable_verified: reported,
        skill_disable_verified: reported,
        process_tree_kill_verified: tree_kill,
        sign_in_probe_readonly: reported,
    }
}

pub(super) fn is_exe(path: &Path) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
}

/// Builds Apollo may dispatch: a supported Codex CLI or the pinned fixture's major version.
fn qualified(build: Build) -> bool {
    match build {
        Build::Codex(v) => v >= MIN_CODEX_VERSION,
        Build::Fixture(v) => v.0 == QUALIFIED_FIXTURE_MAJOR,
        Build::Unrecognized => false,
    }
}

/// The selected executable, opened once with writers and rename/delete denied. Its bytes are
/// hashed through this handle and it launches from the handle's final path, which must still
/// name the same file, so neither a replaced file nor a retargeted link changes the image.
pub(super) struct LockedImage {
    file: File,
    pub(super) launch_path: PathBuf,
    pub(super) image_sha256: String,
    /// Readiness binding of the launch path and the exact image bytes.
    pub(super) fingerprint: String,
}

impl LockedImage {
    pub(super) fn open(exe: &Path) -> Option<Self> {
        let file = open_locked(exe)?;
        let launch_path = final_path(&file)?;
        if !same_file(&file, &launch_path) {
            return None;
        }
        let mut image = Vec::new();
        (&file)
            .take(MAX_IMAGE_HASH + 1)
            .read_to_end(&mut image)
            .ok()?;
        if image.len() as u64 > MAX_IMAGE_HASH {
            return None;
        }
        let image_sha256 = sha256_hex(&image);
        let fingerprint = sha256_hex(
            format!("{}|{}|{}", launch_path.display(), image.len(), image_sha256).as_bytes(),
        );
        Some(Self {
            file,
            launch_path,
            image_sha256,
            fingerprint,
        })
    }

    /// The launch path still resolves to the locked file.
    pub(super) fn launch_path_intact(&self) -> bool {
        same_file(&self.file, &self.launch_path)
    }
}

#[cfg(windows)]
fn open_locked(exe: &Path) -> Option<File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 0x1;
    std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(exe)
        .ok()
}

/// The handle's normalized final path, every link resolved, as a launchable DOS path.
#[cfg(windows)]
fn final_path(file: &File) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFinalPathNameByHandleW, FILE_NAME_NORMALIZED, VOLUME_NAME_DOS,
    };
    let mut buf = vec![0u16; 512];
    loop {
        // SAFETY: `buf` is writable for its full length and the handle is open for the call.
        let len = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                buf.as_mut_ptr(),
                buf.len() as u32,
                FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
            )
        } as usize;
        if len == 0 {
            return None;
        }
        if len < buf.len() {
            buf.truncate(len);
            break;
        }
        buf.resize(len, 0);
    }
    let path = OsString::from_wide(&buf).into_string().ok()?;
    Some(PathBuf::from(dos_path(&path)))
}

/// Drops the `\\?\` prefix that `GetFinalPathNameByHandleW` adds.
fn dos_path(path: &str) -> String {
    match path.strip_prefix(r"\\?\UNC\") {
        Some(unc) => format!(r"\\{unc}"),
        None => path.strip_prefix(r"\\?\").unwrap_or(path).to_string(),
    }
}

#[cfg(windows)]
fn file_id(file: &File) -> Option<(u32, u32, u32)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };
    // SAFETY: plain-old-data out-buffer; zero is a valid initial value.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: the handle is open for the call and `info` outlives it.
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) };
    (ok != 0).then_some((
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
    ))
}

/// True when `path` currently resolves to the same file as `locked`.
#[cfg(windows)]
fn same_file(locked: &File, path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_READ_ATTRIBUTES: u32 = 0x80;
    const FILE_SHARE_ALL: u32 = 0x7;
    let Ok(other) = std::fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_ALL)
        .open(path)
    else {
        return false;
    };
    matches!((file_id(locked), file_id(&other)), (Some(a), Some(b)) if a == b)
}

#[cfg(not(windows))]
fn open_locked(exe: &Path) -> Option<File> {
    File::open(exe).ok()
}

#[cfg(not(windows))]
fn final_path(_file: &File) -> Option<PathBuf> {
    None
}

#[cfg(not(windows))]
fn same_file(_locked: &File, _path: &Path) -> bool {
    false
}

/// Maps how `exec` stopped. Without proof that the whole tree exited, the effect is unresolved
/// regardless of why supervision ended.
#[allow(clippy::result_large_err)]
pub(super) fn dispatch_ended(
    ended: Ended,
    tree_cleared: bool,
    usage: Option<UsageObservation>,
    resolved: &ResolvedIdentity,
) -> Result<(), DispatchError> {
    let reason = match ended {
        Ended::Exited(_) if tree_cleared => return Ok(()),
        Ended::Cancelled if tree_cleared => return Err(DispatchError::Cancelled { usage }),
        Ended::Cancelled => "stop_requested",
        Ended::TimedOut => "execution_timeout",
        Ended::OutputOverflow => "output_invalid",
        Ended::Exited(_) => "provider_error",
    };
    if tree_cleared {
        return Err(DispatchError::Failed {
            reason,
            usage,
            resolved: Some(resolved.clone()),
        });
    }
    Err(DispatchError::EffectUnresolved {
        reason,
        usage,
        resolved: Some(resolved.clone()),
    })
}

pub(super) fn work_dir_is_isolated(work_dir: &Path, run_id: Uuid) -> bool {
    let expected = format!("exec-{run_id}");
    work_dir.is_absolute()
        && work_dir.is_dir()
        && work_dir.file_name() == Some(OsStr::new(&expected))
        && work_dir.parent().and_then(Path::file_name) == Some(OsStr::new("tmp"))
}

pub(super) fn build_prompt(
    goal: &str,
    left: &apollo_core::sources::PinnedSource,
    right: &apollo_core::sources::PinnedSource,
) -> Option<String> {
    let left_text = validate_markdown_bytes(&left.bytes).ok()?;
    let right_text = validate_markdown_bytes(&right.bytes).ok()?;
    Some(format!(
        "{PROMPT_INSTRUCTIONS}\n\nGoal: {goal}\n\nSource 1 ({}, sha256={}):\n{left_text}\nSource 2 ({}, sha256={}):\n{right_text}",
        left.source_id, left.sha256, right.source_id, right.sha256
    ))
}

fn parse_version_line(stdout: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(stdout).ok()?;
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    (line.len() <= 128 && line.chars().all(|c| c.is_ascii_graphic() || c == ' '))
        .then(|| line.to_string())
}

fn classify(version: &str) -> Build {
    let mut parts = version.split_whitespace();
    let (Some(name), Some(raw), None) = (parts.next(), parts.next(), parts.next()) else {
        return Build::Unrecognized;
    };
    let Some(semver) = parse_semver(raw) else {
        return Build::Unrecognized;
    };
    match name {
        "codex-cli" => Build::Codex(semver),
        FIXTURE_BUILD => Build::Fixture(semver),
        _ => Build::Unrecognized,
    }
}

pub(super) fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let core = raw.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let parsed = (
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    );
    parts.next().is_none().then_some(parsed)
}

fn sign_in_from(captured: &Captured) -> SignInState {
    let mut text = String::from_utf8_lossy(&captured.stdout).to_string();
    text.push_str(&String::from_utf8_lossy(&captured.stderr));
    if text.contains("Not logged in") {
        SignInState::NotSignedIn
    } else if captured.ended == Ended::Exited(Some(0)) && text.contains("Logged in") {
        SignInState::SignedIn
    } else {
        SignInState::AuthUnknown
    }
}

/// A model name Codex can take as one `-m` value: no leading dash, no space or control text.
fn model_name_ok(model: &str) -> bool {
    !model.is_empty()
        && model.len() <= 128
        && model.as_bytes()[0].is_ascii_alphanumeric()
        && model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':'))
}

/// Sign-in mode from `login status`: only a ChatGPT sign-in can match a table entry.
fn account_class_from(captured: &Captured) -> &'static str {
    let text = String::from_utf8_lossy(&captured.stdout);
    if captured.ended != Ended::Exited(Some(0)) {
        "unknown"
    } else if text.lines().any(|l| l.trim() == "Logged in using ChatGPT") {
        ACCOUNT_CLASS
    } else if text.contains("API key") {
        "api_key"
    } else {
        "unknown"
    }
}

/// Every local managed-policy source is absent (§4.3.9).
fn policy_absent(observation: &BoundaryObservation) -> bool {
    let absent = |key: &str| observation.get(key) == Some("absent");
    absent("policy_legacy")
        && absent("policy_dir")
        && (0..)
            .map(|i| observation.get(&format!("policy_registry:{i}")))
            .take_while(Option::is_some)
            .all(|state| state == Some("absent"))
}

/// Reads the qualified fixture's doctor report: proven controls and an optional account id.
fn parse_fixture_doctor(stdout: &[u8]) -> Option<(RequiredControls, Option<String>)> {
    let value = parse_json_strict_no_duplicate_keys(stdout).ok()?;
    let object = value.as_object()?;
    if object.get("fixture").and_then(Value::as_str) != Some(FIXTURE_BUILD)
        || object.get("fixture_identity").and_then(Value::as_str) != Some(FIXTURE_IDENTITY)
    {
        return None;
    }
    let reported = object.get("controls")?.as_object()?;
    let flag = |key: &str| match reported.get(key).and_then(Value::as_bool) {
        Some(true) => ControlVerification::Verified,
        _ => ControlVerification::Unverified,
    };
    let required = RequiredControls {
        non_interactive: flag("non_interactive"),
        structured_output: flag("structured_output"),
        tool_disable_verified: flag("tool_disable"),
        skill_disable_verified: flag("skill_disable"),
        process_tree_kill_verified: ControlVerification::Unverified,
        sign_in_probe_readonly: flag("sign_in_probe_readonly"),
    };
    let account = match object.get("account_fingerprint") {
        Some(Value::String(s)) if !s.is_empty() && s.len() <= 256 => Some(s.clone()),
        Some(Value::Null) | None => None,
        _ => return None,
    };
    Some((required, account))
}

/// A value that says something: not `null`, `false`, `0`, `""`, `[]` or `{}`.
fn substantive(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => false,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
        Value::Bool(true) => true,
    }
}

/// A key naming managed requirements or policy with a substantive value, at any depth of an
/// event, item metadata included. Keys only: string values such as an agent message's text are
/// model output and never matched.
fn names_managed(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.iter().any(|(key, inner)| {
            let key = key.to_ascii_lowercase();
            ((key.contains("requirement") || key.contains("managed")) && substantive(inner))
                || names_managed(inner)
        }),
        Value::Array(items) => items.iter().any(names_managed),
        _ => false,
    }
}

/// A key that names a model: `model`, or one ending in `_model` or `model` (`effective_model`,
/// `resolvedModel`), in any case. `model_provider` does not.
fn model_key(key: &str) -> bool {
    key.to_ascii_lowercase().ends_with("model")
}

/// Every model string the event reports, at any depth, item metadata and arrays included.
fn reported_models(value: &Value, out: &mut BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            for (key, inner) in map {
                match inner {
                    Value::String(s) if model_key(key) => {
                        out.insert(s.clone());
                    }
                    _ => reported_models(inner, out),
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|v| reported_models(v, out)),
        _ => {}
    }
}

/// Fail-closed reading of the `exec --json` event stream (§4.3.9a turn checks). With a pinned
/// `-m` value, any other reported model marks the turn. Without one, the CLI default applies and
/// the turn is marked only when it reports more than one model.
fn summarize_events(stdout: &[u8], pinned_model: Option<&str>) -> EventSummary {
    let mut summary = EventSummary::default();
    let mut models = BTreeSet::new();
    for raw in stdout.split(|b| *b == b'\n') {
        let Ok(line) = std::str::from_utf8(raw) else {
            summary.invalid = true;
            continue;
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(event) = parse_json_strict_no_duplicate_keys(line.as_bytes()) else {
            summary.invalid = true;
            continue;
        };
        if names_managed(&event) {
            summary.managed = true;
        }
        reported_models(&event, &mut models);
        match event.get("type").and_then(Value::as_str) {
            Some("thread.started" | "turn.started") => {}
            Some("item.started" | "item.updated" | "item.completed") => {
                match event
                    .get("item")
                    .and_then(|item| item.get("type"))
                    .and_then(Value::as_str)
                {
                    Some(kind) if ALLOWED_ITEM_TYPES.contains(&kind) => {}
                    Some(kind) if TOOL_ITEM_TYPES.contains(&kind) => summary.tool_call = true,
                    _ => summary.invalid = true,
                }
            }
            Some("turn.completed") => {
                if summary.completed {
                    summary.invalid = true;
                }
                summary.completed = true;
                let count = |key: &str| {
                    event
                        .get("usage")
                        .and_then(|u| u.get(key))
                        .and_then(Value::as_i64)
                        .filter(|n| *n >= 0)
                };
                let input = count("input_tokens");
                let output = count("output_tokens");
                let total = match input.zip(output) {
                    Some((i, o)) => match i.checked_add(o) {
                        Some(total) => Some(total),
                        None => {
                            summary.invalid = true;
                            None
                        }
                    },
                    None => None,
                };
                summary.usage = UsageAmounts {
                    input_tokens: input,
                    output_tokens: output,
                    cached_tokens: count("cached_input_tokens"),
                    total_tokens: total,
                    ..UsageAmounts::default()
                };
            }
            Some("turn.failed" | "error") => summary.failed = true,
            _ => summary.invalid = true,
        }
    }
    summary.model_changed = match pinned_model {
        Some(pinned) => models.iter().any(|m| m != pinned),
        None => models.len() > 1,
    };
    summary
}

fn read_bounded_file(path: &Path) -> Option<Vec<u8>> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_FINAL_MESSAGE {
        return None;
    }
    std::fs::read(path).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_classify_and_gate() {
        assert_eq!(classify("codex-cli 0.172.0"), Build::Codex((0, 172, 0)));
        assert_eq!(
            classify("apollo-codex-fixture 1.0.0"),
            Build::Fixture((1, 0, 0))
        );
        assert_eq!(classify("codex-cli 0.172"), Build::Unrecognized);
        assert_eq!(classify("something 1.0.0"), Build::Unrecognized);
        assert!((0, 171, 9) < MIN_CODEX_VERSION);
    }

    #[test]
    fn final_paths_launch_without_verbatim_prefix() {
        assert_eq!(dos_path(r"\\?\C:\Tools\codex.exe"), r"C:\Tools\codex.exe");
        assert_eq!(
            dos_path(r"\\?\UNC\host\share\codex.exe"),
            r"\\host\share\codex.exe"
        );
        assert_eq!(dos_path(r"C:\codex.exe"), r"C:\codex.exe");
    }

    #[test]
    fn unproven_teardown_is_always_unresolved() {
        let resolved = ResolvedIdentity::from_evidence(
            AdapterKind::CliCodex,
            "codex",
            Some(FIXTURE_BUILD.to_string()),
            None,
            None,
            None,
        );
        for ended in [
            Ended::Cancelled,
            Ended::TimedOut,
            Ended::OutputOverflow,
            Ended::Exited(Some(0)),
        ] {
            assert!(matches!(
                dispatch_ended(ended, false, None, &resolved),
                Err(DispatchError::EffectUnresolved { .. })
            ));
        }
        assert!(dispatch_ended(Ended::Exited(Some(0)), true, None, &resolved).is_ok());
        assert!(matches!(
            dispatch_ended(Ended::Cancelled, true, None, &resolved),
            Err(DispatchError::Cancelled { .. })
        ));
    }

    #[test]
    fn event_stream_fails_closed() {
        let ok = br#"{"type":"thread.started","thread_id":"t"}
{"type":"item.completed","item":{"id":"i","type":"agent_message","text":"{}"}}
{"type":"turn.completed","usage":{"input_tokens":10,"cached_input_tokens":2,"output_tokens":5}}
"#;
        let s = summarize_events(ok, None);
        assert!(s.completed && !s.invalid && !s.tool_call && !s.failed);
        assert_eq!(s.usage.total_tokens, Some(15));

        let tool = br#"{"type":"item.started","item":{"id":"i","type":"command_execution"}}"#;
        assert!(summarize_events(tool, None).tool_call);
        assert!(summarize_events(b"not json\n", None).invalid);
        assert!(summarize_events(br#"{"type":"surprise"}"#, None).invalid);
        let dup = br#"{"type":"turn.completed","type":"turn.completed"}"#;
        assert!(summarize_events(dup, None).invalid);
        let overflow = format!(
            r#"{{"type":"turn.completed","usage":{{"input_tokens":{},"output_tokens":1}}}}"#,
            i64::MAX
        );
        let s = summarize_events(overflow.as_bytes(), None);
        assert!(s.invalid && s.usage.total_tokens.is_none());
        assert!(summarize_events(b"{\"type\":\"turn.started\",\"x\":\"\xff\"}\n", None).invalid);
    }

    #[test]
    fn a_turn_with_managed_requirements_or_another_model_is_marked() {
        let pinned = Some("gpt-6-luna");
        let same = br#"{"type":"thread.started","thread_id":"t","model":"gpt-6-luna"}"#;
        let s = summarize_events(same, pinned);
        assert!(!s.model_changed && !s.managed);
        let swapped = br#"{"type":"thread.started","thread_id":"t","model":"gpt-6-mini"}"#;
        assert!(summarize_events(swapped, pinned).model_changed);
        let nested = br#"{"type":"turn.started","session":{"config":{"model":"other"}}}"#;
        assert!(summarize_events(nested, pinned).model_changed);
        // Without a pinned model the CLI default stands; only two models in one turn are a change.
        assert!(!summarize_events(same, None).model_changed);
        let two = b"{\"type\":\"thread.started\",\"model\":\"a\"}\n{\"type\":\"turn.completed\",\"effective_model\":\"b\"}\n";
        assert!(summarize_events(two, None).model_changed);
        // Every report counts: a later or deeper model, an array, any casing, item metadata.
        for raw in [
            &br#"{"type":"turn.started","model":"gpt-6-luna","effective":{"model":"gpt-6-mini"}}"#[..],
            br#"{"type":"turn.started","requested":{"model":"gpt-6-luna"},"resolved":{"model":"gpt-6-mini"}}"#,
            br#"{"type":"turn.started","routes":[{"model":"gpt-6-mini"}]}"#,
            br#"{"type":"turn.started","Model":"gpt-6-mini"}"#,
            br#"{"type":"turn.started","resolvedModel":"gpt-6-mini"}"#,
            br#"{"type":"item.completed","item":{"id":"i","type":"agent_message","model":"gpt-6-mini","text":"{}"}}"#,
        ] {
            assert!(summarize_events(raw, pinned).model_changed, "{}", String::from_utf8_lossy(raw));
        }
        let provider = br#"{"type":"turn.started","model_provider":"openai","model":"gpt-6-luna"}"#;
        assert!(!summarize_events(provider, pinned).model_changed);
        let managed = br#"{"type":"turn.started","managed_requirements":{"sandbox":"x"}}"#;
        assert!(summarize_events(managed, pinned).managed);
        let deep = br#"{"type":"thread.started","thread_id":"t","policy":[{"RequirementsSource":"cloud"}]}"#;
        assert!(summarize_events(deep, pinned).managed);
        let item = br#"{"type":"item.completed","item":{"id":"i","type":"agent_message","managed_policy":{"a":1},"text":"{}"}}"#;
        assert!(summarize_events(item, pinned).managed);
        // A benign value is not a report.
        for benign in [
            &br#"{"type":"turn.started","managed":false}"#[..],
            br#"{"type":"turn.started","managed_requirements":null}"#,
            br#"{"type":"turn.started","requirements":[]}"#,
            br#"{"type":"turn.started","requirements":{}}"#,
        ] {
            assert!(
                !summarize_events(benign, pinned).managed,
                "{}",
                String::from_utf8_lossy(benign)
            );
        }
        // Model output is never matched: an agent message may name either word.
        let text = br#"{"type":"item.completed","item":{"id":"i","type":"agent_message","text":"managed requirements model"}}"#;
        let s = summarize_events(text, pinned);
        assert!(!s.managed && !s.model_changed && !s.invalid);
    }
}
