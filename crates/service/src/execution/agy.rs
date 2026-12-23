//! Service-owned Antigravity CLI adapter (`cli:agy`, X1.3b).
//!
//! The executable comes from `APOLLO_AGY_CLI_EXECUTABLE` or `agy.exe` on `PATH`. Probes run
//! only `--version` and `login --status`, in an empty scratch directory whose `home` is the
//! probe's relocated home, against one locked image the production table lists or the
//! synthetic-fixture wiring pins; any other image starts no diagnostic child. A build
//! dispatches only when its locked image matches the compiled-in qualified-build table (§4.3.1)
//! and host `useG1Credits` is not `true`; the production table is empty, so production builds
//! start no child and are never admitted.
//!
//! A run gets print mode with the pinned flag bundle, a per-run settings overlay, a relocated
//! home inside the per-run directory, a cleared environment, the goal and pinned sources on
//! stdin as `stream-json`, and a per-run Job Object. After confirmed tree exit the relocated
//! home may hold only the named scratch classes.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use apollo_core::comparison::parse_json_strict_no_duplicate_keys;
use apollo_core::execution::{
    AccountIdentity, AdapterKind, CapabilityState, ControlVerification, MeasurementStatus,
    ResolvedIdentity, SignInState, UsageAmounts, UsageObservation,
};
use apollo_core::quota::{agy_version, normalize_agy_usage, QuotaObservation, QuotaStatus};
use apollo_core::sources::sha256_hex;
use serde_json::{json, Value};
use uuid::Uuid;

use super::cli_boundary::{
    attribute_metadata, base_env, classify_home, content_state, fixture_attestation_valid,
    parse_version, production_image_listed, resolve_executable, run_probe, BoundaryObservation,
    BuildKey, BuildTable, CliRuns, FixturePin, HomeClass, PostRun, Unresolved,
};
use super::cli_supervision::{tree_kill_supported, Captured, Ended};
use super::codex::{
    build_prompt, controls, dispatch_ended, work_dir_is_isolated, LockedImage, ScratchDir,
    TeardownObserver,
};
use super::{
    binding_fingerprint, BoundaryCheck, DispatchError, DispatchGate, DispatchGateRequest,
    DispatchOutput, DispatchRequest, ExecutionAdapter, ProbeInput, ProbeObservation,
};
use crate::provider::{comparison_output_schema, render_structured_comparison};

/// Service environment variable naming an explicit Antigravity CLI executable.
pub const EXECUTABLE_ENV: &str = "APOLLO_AGY_CLI_EXECUTABLE";
/// Oldest build whose print-mode flags match the contract boundary.
pub const MIN_AGY_VERSION: (u64, u64, u64) = (1, 6, 1);
/// Names this adapter's flag bundle, settings overlay, environment allowlist and scratch
/// classes. A table entry applies only to the same revision.
pub const BOUNDARY_REVISION: &str = "agy-x1.3b-r1";
/// The only sign-in mode the boundary admits.
pub const ACCOUNT_CLASS: &str = "google-oauth";
/// Build name the synthetic fixture attests on its `--version` output.
pub const FIXTURE_BUILD: &str = "apollo-agy-fixture";
/// SHA-256 of `apollo-agy-fixture:v1:offline`. A synthetic table entry applies only to an
/// image that attests this identity; a matching digest alone is not enough.
pub const FIXTURE_IDENTITY: &str =
    "1f4ee0aeb4788d1058b0b41f960d8b8424c230dc07770f24a81f899e0ffdfc12";
/// The only environment variables an Antigravity child process can receive. `USERPROFILE` is
/// always the Apollo-owned relocated home.
pub const ALLOWED_ENV_KEYS: [&str; 8] = [
    "SystemRoot",
    "SystemDrive",
    "windir",
    "PATH",
    "PATHEXT",
    "TEMP",
    "TMP",
    "USERPROFILE",
];
/// The run's `--log-file`, inside the relocated home.
pub const RUN_LOG_FILE: &str = "apollo-run.log";
/// Scratch classes a relocated home may hold after a run; anything else fails the run.
pub const SCRATCH_CLASSES: [&str; 5] = [
    "runtime/",
    "locks/",
    "last_check.timestamp",
    "updater/",
    RUN_LOG_FILE,
];
/// Per-run relocated home, inside the per-run directory.
pub const HOME_DIR: &str = "agy-home";

const MAX_EVENT_STREAM: usize = 4 * 1024 * 1024;
const SCHEMA_FILE: &str = "apollo-output-schema.json";
const OVERLAY_FILE: &str = "apollo-agy-settings.json";
const NEUTRAL_EVENTS: [&str; 3] = ["init", "message", "thinking"];
const TOOL_EVENTS: [&str; 9] = [
    "tool_use",
    "tool_call",
    "tool_result",
    "tool_denied",
    "permission_denied",
    "soft_deny",
    "subagent",
    "subagent_start",
    "subagent_result",
];
/// Status-text markers of a sign-in mode other than Google account OAuth.
const NON_OAUTH_HINTS: [&str; 6] = [
    "api key",
    "api_key",
    "application default",
    "adc",
    "service account",
    "vertex",
];

/// Host configuration: the executable and the host home whose settings are observed. The host
/// home is never passed to a child.
#[derive(Debug, Clone, Default)]
pub struct AgyCliConfig {
    /// Explicit executable; `None` searches `PATH` for `agy.exe`.
    pub executable: Option<PathBuf>,
    /// Host user profile whose `useG1Credits` setting is observed.
    pub user_profile: Option<PathBuf>,
    /// Credential files observed by metadata only. Credential Manager observation is a live
    /// qualification gate; the default observes none.
    pub credential_metadata_paths: Vec<PathBuf>,
}

impl AgyCliConfig {
    pub fn from_env() -> Self {
        let non_empty = |key: &str| std::env::var_os(key).filter(|v| !v.is_empty());
        Self {
            executable: non_empty(EXECUTABLE_ENV).map(PathBuf::from),
            user_profile: non_empty("USERPROFILE").map(PathBuf::from),
            credential_metadata_paths: Vec::new(),
        }
    }

    fn host_settings(&self) -> Option<PathBuf> {
        self.user_profile.as_ref().map(|p| {
            p.join(".gemini")
                .join("antigravity-cli")
                .join("settings.json")
        })
    }
}

pub struct AgyCliAdapter {
    config: AgyCliConfig,
    table: BuildTable,
    /// Synthetic-fixture image approved by trusted wiring; the only basis for starting a
    /// diagnostic child on an image the production table does not list.
    synthetic_pin: Mutex<FixturePin>,
    boundary_revision: Mutex<String>,
    runs: CliRuns,
}

impl AgyCliAdapter {
    pub fn new(config: AgyCliConfig) -> Self {
        let table = BuildTable::production(AdapterKind::CliAgy);
        Self {
            config,
            table,
            synthetic_pin: Mutex::new(FixturePin::default()),
            boundary_revision: Mutex::new(BOUNDARY_REVISION.to_string()),
            runs: CliRuns::default(),
        }
    }

    pub fn from_env() -> Self {
        Self::new(AgyCliConfig::from_env())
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

    /// Test-only: approves `image_sha256` as the synthetic fixture image, as the pin and
    /// identity wiring would.
    #[cfg(feature = "qualification-fixture")]
    pub fn set_synthetic_provenance(&self, image_sha256: &str) {
        *self.synthetic_pin.lock().unwrap() = FixturePin {
            image_sha256: Some(image_sha256.to_ascii_lowercase()),
            identity: Some(FIXTURE_IDENTITY.to_string()),
        };
    }

    fn fixture_provenance(&self, image: &LockedImage) -> bool {
        self.synthetic_pin
            .lock()
            .unwrap()
            .provenance(FIXTURE_IDENTITY, image)
    }

    /// Number of attempts that reached `execute` (each one starts at most one print run).
    pub fn dispatch_count(&self) -> usize {
        self.runs.dispatch_count()
    }

    /// Qualification fault injection; see `CodexCliAdapter::set_teardown_observer`.
    #[doc(hidden)]
    pub fn set_teardown_observer(&self, observer: Option<TeardownObserver>) {
        self.runs.set_teardown_observer(observer);
    }

    /// PIDs this instance started for an in-flight run.
    pub fn active_pids(&self, run_id: Uuid) -> Vec<u32> {
        self.runs.active_pids(run_id)
    }

    fn revision(&self) -> String {
        self.boundary_revision.lock().unwrap().clone()
    }

    /// Host `useG1Credits`: `false` only when the host settings say so or hold no such key.
    fn use_g1_credits(&self) -> &'static str {
        let Some(path) = self.config.host_settings() else {
            return "unknown";
        };
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return "false",
            Err(_) => return "unknown",
        };
        let Ok(value) = parse_json_strict_no_duplicate_keys(&bytes) else {
            return "unknown";
        };
        match value.as_object().map(|o| o.get("useG1Credits")) {
            Some(None) | Some(Some(Value::Bool(false))) => "false",
            Some(Some(Value::Bool(true))) => "true",
            _ => "unknown",
        }
    }

    /// The live boundary observations (§4.3.2). The relocated home is per-run and does not
    /// exist at the probe or the gate.
    fn boundary_observation(&self) -> BoundaryObservation {
        let mut observation = BoundaryObservation::default();
        for (i, path) in self.config.credential_metadata_paths.iter().enumerate() {
            observation.record(&format!("credential:{i}"), attribute_metadata(path));
        }
        observation.record("credential_manager", "unobserved".to_string());
        observation.record("host_use_g1_credits", self.use_g1_credits().to_string());
        observation.record("relocated_home_forbidden", "absent".to_string());
        observation
    }

    fn config_fingerprint(&self, observation: &BoundaryObservation) -> String {
        let settings = self
            .config
            .host_settings()
            .map_or_else(|| "unresolved".to_string(), |p| content_state(&p));
        sha256_hex(
            format!(
                "agy|{}|{settings}|{}",
                self.revision(),
                observation.digest()
            )
            .as_bytes(),
        )
    }

    fn command(&self, exe: &Path, args: &[&OsStr], cwd: &Path, home: &Path) -> Command {
        let mut env = base_env(exe, cwd);
        env.push((OsString::from("USERPROFILE"), home.as_os_str().to_owned()));
        let mut cmd = Command::new(exe);
        cmd.args(args).current_dir(cwd).env_clear().envs(env);
        cmd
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

    fn qualified(
        &self,
        version: &str,
        image: &LockedImage,
        attested: impl FnOnce() -> bool,
    ) -> bool {
        self.table
            .lookup(&BuildKey {
                version,
                image_sha256: &image.image_sha256,
                boundary_revision: &self.revision(),
                account_class: ACCOUNT_CLASS,
            })
            .is_some_and(|entry| {
                !entry.synthetic() || (self.fixture_provenance(image) && attested())
            })
    }

    /// Re-runs `--version` on the locked image and checks it still attests the synthetic
    /// fixture identity at `version`. Without fixture provenance no child starts.
    fn attest(&self, image: &LockedImage, version: &str) -> bool {
        if !self.fixture_provenance(image) {
            return false;
        }
        let Some(scratch) = ScratchDir::create_with("apollo-agy-probe") else {
            return false;
        };
        let home = scratch.path().join("home");
        if std::fs::create_dir(&home).is_err() {
            return false;
        }
        let cmd = self.command(
            &image.launch_path,
            &[OsStr::new("--version")],
            scratch.path(),
            &home,
        );
        run_probe(cmd)
            .filter(|c| c.ended == Ended::Exited(Some(0)))
            .is_some_and(|c| {
                parse_version(&c.stdout).is_some_and(|(v, _)| v == version)
                    && fixture_attestation_valid(&c.stdout, FIXTURE_BUILD, FIXTURE_IDENTITY)
            })
    }
}

impl ExecutionAdapter for AgyCliAdapter {
    fn adapter_kind(&self) -> AdapterKind {
        AdapterKind::CliAgy
    }

    fn probe(&self, _input: &ProbeInput) -> ProbeObservation {
        let tree_kill = if tree_kill_supported() {
            ControlVerification::Verified
        } else {
            ControlVerification::Unverified
        };
        let exe = match resolve_executable(self.config.executable.as_deref(), "agy") {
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
        let Some(image) = LockedImage::open(&exe) else {
            return self.observation(
                CapabilityState::CapabilityUnknown,
                &["executable_image"],
                tree_kill,
            );
        };
        // Diagnostics run only on an image trusted build inputs name; executable output never
        // establishes trust.
        if !self.fixture_provenance(&image) && !production_image_listed(AdapterKind::CliAgy, &image)
        {
            let mut obs = self.observation(
                CapabilityState::CapabilityUnknown,
                &["fixture_provenance", "qualified_build"],
                tree_kill,
            );
            obs.executable_path_hash = Some(image.fingerprint.clone());
            return obs;
        }
        let Some(scratch) = ScratchDir::create_with("apollo-agy-probe") else {
            return self.observation(CapabilityState::CapabilityUnknown, &["scratch"], tree_kill);
        };
        let probe_home = scratch.path().join("home");
        if std::fs::create_dir(&probe_home).is_err() {
            return self.observation(CapabilityState::CapabilityUnknown, &["scratch"], tree_kill);
        }
        let launch = image.launch_path.as_path();
        let boundary = self.boundary_observation();
        let config_fingerprint = self.config_fingerprint(&boundary);
        let run = |args: &[&str]| {
            let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
            run_probe(self.command(launch, &args, scratch.path(), &probe_home))
        };

        let version_out = run(&["--version"]).filter(|c| c.ended == Ended::Exited(Some(0)));
        let version = version_out.as_ref().and_then(|c| parse_version(&c.stdout));
        let Some((version, semver)) = version else {
            let mut obs = self.observation(
                CapabilityState::CapabilityUnknown,
                &["adapter_version"],
                tree_kill,
            );
            obs.executable_path_hash = Some(image.fingerprint.clone());
            return obs;
        };
        let (sign_in_state, oauth) = run(&["login", "--status"])
            .map(|c| login_state(&c))
            .unwrap_or((SignInState::AuthUnknown, true));
        let capability_state = if semver < MIN_AGY_VERSION || !oauth {
            CapabilityState::UnsupportedVersion
        } else {
            CapabilityState::Ready
        };

        let attested = || {
            version_out.as_ref().is_some_and(|c| {
                fixture_attestation_valid(&c.stdout, FIXTURE_BUILD, FIXTURE_IDENTITY)
            })
        };
        let qualified = boundary.get("host_use_g1_credits") == Some("false")
            && self.qualified(&version, &image, attested);
        let reported = if qualified {
            ControlVerification::Verified
        } else {
            ControlVerification::Unverified
        };
        let mut unknown_fields = vec!["account_identity".to_string()];
        if !qualified {
            unknown_fields.push("qualified_build".to_string());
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
        ProbeObservation {
            adapter_version: Some(version),
            executable_path_hash: Some(image.fingerprint.clone()),
            config_fingerprint: Some(config_fingerprint),
            account_identity: AccountIdentity::unknown(),
            capability_state,
            sign_in_state,
            required_controls: controls(reported, tree_kill),
            unknown_fields,
            cost_rates: None,
        }
    }

    fn verify_dispatch_gate(
        &self,
        request: &DispatchGateRequest<'_>,
    ) -> Result<DispatchGate, &'static str> {
        let stale = "readiness_stale";
        let exe =
            resolve_executable(self.config.executable.as_deref(), "agy").map_err(|_| stale)?;
        let image = LockedImage::open(&exe).ok_or(stale)?;
        let version = request.pinned_adapter_version.ok_or(stale)?;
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
        match super::codex::parse_semver(version) {
            Some(v) if v >= MIN_AGY_VERSION => {}
            _ => return Err("capability_unavailable"),
        }
        if observation.get("host_use_g1_credits") != Some("false")
            || !self.qualified(version, &image, || self.attest(&image, version))
        {
            return Err("control_unverified");
        }
        Ok(Box::new(AgyGate {
            run_id: request.run_id,
            version: version.to_string(),
            config_fingerprint,
            observation,
            image,
        }))
    }

    #[allow(clippy::result_large_err)]
    fn execute(
        &self,
        request: &DispatchRequest<'_>,
        cancel: &dyn Fn() -> bool,
    ) -> Result<DispatchOutput, DispatchError> {
        self.runs.count_dispatch();
        let deadline = Instant::now() + request.timeout;
        let refused = |reason: &'static str| DispatchError::Refused { reason };
        if cancel() {
            return Err(DispatchError::Cancelled { usage: None });
        }
        let gate = request
            .gate
            .downcast_ref::<AgyGate>()
            .filter(|gate| gate.run_id == request.run_id)
            .ok_or(refused("readiness_stale"))?;
        let work_dir = request.work_dir;
        if !work_dir_is_isolated(work_dir, request.run_id) {
            return Err(refused("provider_error"));
        }
        if self.config_fingerprint(&self.boundary_observation()) != gate.config_fingerprint
            || !gate.image.launch_path_intact()
        {
            return Err(refused("readiness_stale"));
        }
        let resolved = ResolvedIdentity::from_evidence(
            AdapterKind::CliAgy,
            request.profile.destination_id.as_str(),
            Some(gate.version.clone()),
            None,
            None,
            None,
        );
        let [left, right] = request.inputs;
        let prompt = build_prompt(request.goal, left, right).ok_or(refused("output_invalid"))?;
        let mut stdin = serde_json::to_vec(&json!({
            "type": "user",
            "message": { "role": "user", "content": prompt },
        }))
        .map_err(|_| refused("provider_error"))?;
        stdin.push(b'\n');
        let schema = serde_json::to_vec_pretty(&comparison_output_schema())
            .map_err(|_| refused("provider_error"))?;
        let overlay =
            serde_json::to_vec_pretty(&overlay()).map_err(|_| refused("provider_error"))?;
        let home = work_dir.join(HOME_DIR);
        let schema_path = work_dir.join(SCHEMA_FILE);
        let overlay_path = work_dir.join(OVERLAY_FILE);
        std::fs::write(&schema_path, schema)
            .and_then(|_| std::fs::write(&overlay_path, overlay))
            .and_then(|_| std::fs::create_dir(&home))
            .map_err(|_| refused("provider_error"))?;
        let log_path = home.join(RUN_LOG_FILE);
        let print_timeout = print_timeout_secs(request.timeout).to_string();
        let mut args: Vec<&OsStr> = vec![
            OsStr::new("-p"),
            OsStr::new("--input-format"),
            OsStr::new("stream-json"),
            OsStr::new("--output-format"),
            OsStr::new("stream-json"),
            OsStr::new("--json-schema"),
            schema_path.as_os_str(),
            OsStr::new("--no-server"),
            OsStr::new("--disable-slash-commands"),
            OsStr::new("--settings"),
            overlay_path.as_os_str(),
            OsStr::new("--log-file"),
            log_path.as_os_str(),
            OsStr::new("--print-timeout"),
            OsStr::new(&print_timeout),
        ];
        if let Some(model) = &request.profile.requested_model {
            args.push(OsStr::new("--model"));
            args.push(OsStr::new(model));
        }
        let cmd = self.command(gate.image.launch_path.as_path(), &args, work_dir, &home);
        let run = self
            .runs
            .supervise(
                request.run_id,
                cmd,
                &stdin,
                deadline.saturating_duration_since(Instant::now()),
                MAX_EVENT_STREAM,
                cancel,
            )
            .map_err(|_| refused("provider_error"))?;
        // Relocated-home classes are judged only after confirmed tree exit.
        let home_violation = run.tree_cleared
            && classify_home(&home, &SCRATCH_CLASSES)
                .iter()
                .any(|(_, class)| *class != HomeClass::Scratch);
        self.runs.record_post_run(
            request.run_id,
            PostRun {
                gate: gate.observation.clone(),
                home_violation,
            },
        );

        // Credit and request consumption are unobservable for this CLI.
        let usage = UsageObservation {
            measurement: MeasurementStatus::Unknown,
            amounts: UsageAmounts::default(),
        };
        dispatch_ended(run.ended, run.tree_cleared, Some(usage.clone()), &resolved)?;
        let fail_with = |reason: &'static str| DispatchError::Failed {
            reason,
            usage: Some(usage.clone()),
            resolved: Some(resolved.clone()),
        };
        let staged = outcome(&run, request.goal, left, right).map_err(fail_with)?;
        if cancel() {
            return Err(DispatchError::Cancelled { usage: Some(usage) });
        }
        Ok(DispatchOutput {
            staged,
            resolved,
            usage,
            provider_request_id: None,
            working_dir_isolated: ControlVerification::Verified,
            env_minimized: ControlVerification::Verified,
        })
    }

    fn confirm_absent(&self, run_id: Uuid) -> bool {
        self.runs.confirm_absent(run_id)
    }

    /// `--version`, then `usage --json`, each bounded and supervised in an empty scratch home.
    /// Only an image the synthetic-fixture wiring pins runs: a production read would use the
    /// host home, whose effects stay unproven until an approved read shows no host change.
    fn read_quota(&self) -> QuotaObservation {
        let kind = AdapterKind::CliAgy.as_str();
        let unknown = |reason| QuotaObservation::unknown(kind, reason);
        let Ok(exe) = resolve_executable(self.config.executable.as_deref(), "agy") else {
            return unknown("executable_missing");
        };
        let Some(image) = LockedImage::open(&exe) else {
            return unknown("executable_image");
        };
        if !self.fixture_provenance(&image) {
            return unknown(if production_image_listed(AdapterKind::CliAgy, &image) {
                "host_effects_unproven"
            } else {
                "qualified_build"
            });
        }
        let Some(scratch) = ScratchDir::create_with("apollo-agy-quota") else {
            return unknown("scratch");
        };
        let home = scratch.path().join("home");
        if std::fs::create_dir(&home).is_err() {
            return unknown("scratch");
        }
        let run = |args: &[&str]| {
            let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
            run_probe(self.command(image.launch_path.as_path(), &args, scratch.path(), &home))
        };
        let ended = |c: &Captured, source, version: Option<String>| {
            let reason = match c.ended {
                _ if !c.tree_cleared => "teardown_unproven",
                Ended::OutputOverflow => "output_overflow",
                Ended::Cancelled => "cancelled",
                _ => return None,
            };
            Some(QuotaObservation::status(
                kind,
                version,
                Some(source),
                QuotaStatus::Error,
                reason,
            ))
        };
        let Some(version) = run(&["--version"]) else {
            return QuotaObservation::status(
                kind,
                None,
                Some("agy --version"),
                QuotaStatus::Error,
                "spawn_failed",
            );
        };
        if let Some(obs) = ended(&version, "agy --version", None) {
            return obs;
        }
        let version = match agy_version(
            &String::from_utf8_lossy(&version.stdout),
            version.ended == Ended::TimedOut,
        ) {
            Ok(version) => version,
            Err(obs) => return *obs,
        };
        let Some(usage) = run(&["usage", "--json"]) else {
            return QuotaObservation::status(
                kind,
                Some(version),
                Some("agy usage --json"),
                QuotaStatus::Error,
                "spawn_failed",
            );
        };
        if let Some(obs) = ended(&usage, "agy usage --json", Some(version.clone())) {
            return obs;
        }
        let exit = match usage.ended {
            Ended::Exited(code) => code,
            _ => None,
        };
        normalize_agy_usage(
            &version,
            exit,
            &usage.stdout,
            &usage.stderr,
            usage.ended == Ended::TimedOut,
        )
    }

    fn confirm_unresolved_absent(&self, run_id: Uuid) -> bool {
        self.runs.confirm_unresolved_absent(run_id)
    }

    fn post_run_boundary_check(&self, run_id: Uuid) -> BoundaryCheck {
        let Some(post) = self.runs.take_post_run(run_id) else {
            return BoundaryCheck::NotApplicable;
        };
        if post.home_violation || self.boundary_observation() != post.gate {
            BoundaryCheck::Changed
        } else {
            BoundaryCheck::Unchanged
        }
    }
}

/// Dispatch gate evidence: the locked image, pinned version, config digest and boundary
/// observations it matched. Held until `execute` returns, so the image stays locked.
struct AgyGate {
    run_id: Uuid,
    version: String,
    config_fingerprint: String,
    observation: BoundaryObservation,
    image: LockedImage,
}

/// The per-run settings overlay (§4.3.3). `historySize` is never set.
pub fn overlay() -> Value {
    json!({
        "agentMode": "plan",
        "toolPermission": "strict",
        "useG1Credits": false,
        "disableSlashCommands": true,
        "permissions": { "allow": [], "deny": ["*"] },
    })
}

/// `--print-timeout` below the profile timeout; a defence only, Apollo's deadline governs.
fn print_timeout_secs(timeout: Duration) -> u64 {
    (timeout.as_millis() as u64 * 9 / 10 / 1000).max(1)
}

/// `login --status`: exit `0` signed in, `1` signed out, anything else unknown. The status
/// text is a mode hint only; the second value is `false` for a non-OAuth hint.
fn login_state(captured: &Captured) -> (SignInState, bool) {
    let mut text = String::from_utf8_lossy(&captured.stdout).to_ascii_lowercase();
    text.push_str(&String::from_utf8_lossy(&captured.stderr).to_ascii_lowercase());
    match captured.ended {
        Ended::Exited(Some(0)) => {
            if NON_OAUTH_HINTS.iter().any(|hint| text.contains(hint)) {
                (SignInState::AuthUnknown, false)
            } else if text.contains("google") || text.contains("oauth") {
                (SignInState::SignedIn, true)
            } else {
                (SignInState::AuthUnknown, true)
            }
        }
        Ended::Exited(Some(1)) => (SignInState::NotSignedIn, true),
        _ => (SignInState::AuthUnknown, true),
    }
}

#[derive(Default)]
struct StreamSummary {
    tool: bool,
    provider_error: bool,
    invalid: bool,
    results: usize,
    structured: Option<Value>,
}

/// Fail-closed reading of the print-mode `stream-json` output.
fn summarize(stdout: &[u8]) -> StreamSummary {
    let mut summary = StreamSummary::default();
    for raw in stdout.split(|b| *b == b'\n') {
        let Ok(line) = std::str::from_utf8(raw) else {
            summary.invalid = true;
            continue;
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if summary.results > 0 {
            // Nothing may follow the result event.
            summary.invalid = true;
        }
        let Ok(event) = parse_json_strict_no_duplicate_keys(line.as_bytes()) else {
            summary.invalid = true;
            continue;
        };
        match event.get("type").and_then(Value::as_str) {
            Some(kind) if NEUTRAL_EVENTS.contains(&kind) => {}
            Some(kind) if TOOL_EVENTS.contains(&kind) => summary.tool = true,
            Some("result") => {
                summary.results += 1;
                match event.get("status").and_then(Value::as_str) {
                    Some("SUCCESS") => match event.get("structured_output") {
                        Some(output @ Value::Object(_)) => {
                            summary.structured = Some(output.clone())
                        }
                        _ => summary.invalid = true,
                    },
                    Some("ERROR" | "INVALID") => summary.provider_error = true,
                    _ => summary.invalid = true,
                }
            }
            _ => summary.invalid = true,
        }
    }
    if summary.results != 1 {
        summary.invalid = true;
    }
    summary
}

/// Maps a finished print run whose tree exit is confirmed to staged output or an outcome.
fn outcome(
    run: &Captured,
    goal: &str,
    left: &apollo_core::sources::PinnedSource,
    right: &apollo_core::sources::PinnedSource,
) -> Result<apollo_core::comparison::StagedComparison, &'static str> {
    let summary = summarize(&run.stdout);
    if summary.tool {
        return Err("tool_call_rejected");
    }
    if run.ended != Ended::Exited(Some(0)) || summary.provider_error {
        return Err("provider_error");
    }
    let structured = summary
        .structured
        .filter(|_| !summary.invalid)
        .ok_or("output_invalid")?;
    let message = serde_json::to_vec(&structured).map_err(|_| "output_invalid")?;
    render_structured_comparison(goal, left, right, &message).map_err(|_| "output_invalid")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn captured(code: Option<i32>, stdout: &str) -> Captured {
        Captured {
            ended: Ended::Exited(code),
            stdout: stdout.as_bytes().to_vec(),
            stderr: Vec::new(),
            tree_cleared: true,
        }
    }

    #[test]
    fn login_status_maps_exit_codes_and_mode_hints() {
        let ok = captured(Some(0), "Signed in with Google account (OAuth)\n");
        assert_eq!(login_state(&ok), (SignInState::SignedIn, true));
        let out = captured(Some(1), "Not signed in\n");
        assert_eq!(login_state(&out).0, SignInState::NotSignedIn);
        let odd = captured(Some(2), "Signed in with Google\n");
        assert_eq!(login_state(&odd).0, SignInState::AuthUnknown);
        let garbage = captured(Some(0), "???\n");
        assert_eq!(login_state(&garbage), (SignInState::AuthUnknown, true));
        let key = captured(Some(0), "Signed in using an API key\n");
        assert_eq!(login_state(&key), (SignInState::AuthUnknown, false));
    }

    #[test]
    fn stream_fails_closed() {
        let ok = r#"{"type":"init","tools":["run_shell"]}
{"type":"message","text":"hi"}
{"type":"result","status":"SUCCESS","structured_output":{"a":1}}
"#;
        let s = summarize(ok.as_bytes());
        assert!(!s.invalid && !s.tool && s.structured.is_some());
        let trailing = format!("{ok}{{\"type\":\"message\",\"text\":\"late\"}}\n");
        assert!(summarize(trailing.as_bytes()).invalid);
        let two = format!(
            "{ok}{}",
            r#"{"type":"result","status":"SUCCESS","structured_output":{}}"#
        );
        assert!(summarize(two.as_bytes()).invalid);
        assert!(
            summarize(br#"{"type":"result","status":"SUCCESS","structured_output":{},"type":"x"}"#)
                .invalid
        );
        assert!(summarize(br#"{"type":"result","status":"CANCELLED"}"#).invalid);
        assert!(summarize(br#"{"type":"result","status":"ERROR"}"#).provider_error);
        assert!(summarize(br#"{"type":"tool_denied","name":"run_shell"}"#).tool);
        assert!(summarize(b"").invalid);
    }
}
