//! Service-owned Claude Code CLI adapter (`cli:claude`, X1.4b).
//!
//! The executable comes from `APOLLO_CLAUDE_CLI_EXECUTABLE` or `claude.exe` on `PATH`. Probes
//! run only `--version` and `auth status --json`, under the run's environment allowlist, in an
//! empty scratch directory, against one locked image the production table lists or the
//! synthetic-fixture wiring pins; any other image starts no diagnostic child. A build
//! dispatches only when its locked image matches a qualified-build entry (§4.3.1) that records
//! an accepted probe-to-spawn binding and server-managed exclusion, and no managed-policy source
//! or cache exists. The production table is empty, so production builds start no child and are
//! never admitted.
//!
//! The dispatch-gate fingerprint includes `.credentials.json` metadata read through an
//! attribute-only handle and the managed-policy observations, so any change is
//! `readiness_stale`; the same observations are compared again after confirmed tree exit.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::Instant;

use apollo_core::comparison::parse_json_strict_no_duplicate_keys;
use apollo_core::execution::{
    AccountIdentity, AdapterKind, CapabilityState, ControlVerification, MeasurementStatus,
    ResolvedIdentity, SignInState, UsageAmounts, UsageObservation,
};
use apollo_core::sources::sha256_hex;
use serde_json::{json, Value};
use uuid::Uuid;

use super::cli_boundary::{
    attribute_metadata, base_env, content_state, fixture_attestation_valid, parse_version,
    production_image_listed, registry_state, resolve_executable, run_probe, same_path,
    BoundaryObservation, BuildKey, BuildTable, CliRuns, FixturePin, PostRun, RegistryHive,
    RegistryValue, Unresolved,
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

/// Service environment variable naming an explicit Claude Code executable.
pub const EXECUTABLE_ENV: &str = "APOLLO_CLAUDE_CLI_EXECUTABLE";
/// Oldest build whose print-mode flags match the contract boundary.
pub const MIN_CLAUDE_VERSION: (u64, u64, u64) = (2, 1, 318);
/// Names this adapter's flag bundle, settings overlay, environment allowlist and allowances.
pub const BOUNDARY_REVISION: &str = "claude-x1.4b-r1";
/// The only sign-in mode the boundary admits.
pub const ACCOUNT_CLASS: &str = "claude.ai";
/// Build name the synthetic fixture attests in its `auth status --json` object.
pub const FIXTURE_BUILD: &str = "apollo-claude-fixture";
/// SHA-256 of `apollo-claude-fixture:v1:offline`. A synthetic table entry applies only to an
/// image that attests this identity; a matching digest alone is not enough.
pub const FIXTURE_IDENTITY: &str =
    "7649d3ac6db90a57cad156274dd817e0295a6c18a14af130a016b728621ddb25";
/// Domain separator of the account fingerprint.
pub const FINGERPRINT_DOMAIN: &str = "apollo:cli:claude:v1";
/// Fixed child variables added to the minimal OS environment.
pub const FIXED_ENV: [(&str, &str); 6] = [
    ("CLAUDE_CODE_MAX_RETRIES", "0"),
    ("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS", "1"),
    ("CLAUDE_CODE_PRINT_BG_WAIT_CEILING_MS", "1000"),
    ("CLAUDE_CODE_SKIP_PROMPT_HISTORY", "1"),
    ("DISABLE_UPDATES", "1"),
    ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
];
/// The only environment variables a Claude Code child process can receive.
pub const ALLOWED_ENV_KEYS: [&str; 15] = [
    "SystemRoot",
    "SystemDrive",
    "windir",
    "PATH",
    "PATHEXT",
    "TEMP",
    "TMP",
    "USERPROFILE",
    "CLAUDE_CONFIG_DIR",
    "CLAUDE_CODE_MAX_RETRIES",
    "CLAUDE_CODE_DISABLE_BACKGROUND_TASKS",
    "CLAUDE_CODE_PRINT_BG_WAIT_CEILING_MS",
    "CLAUDE_CODE_SKIP_PROMPT_HISTORY",
    "DISABLE_UPDATES",
    "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC",
];
/// Variables (or prefixes) never passed, whatever the service environment holds.
pub const STRIPPED_ENV: [&str; 7] = [
    "ANTHROPIC_",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_RETRY_WATCHDOG",
    "CLAUDE_CODE_RESUME_INTERRUPTED_TURN",
    "CLAUDE_CODE_MAX_TURNS",
    "CLAUDE_CODE_SIMPLE",
    "APOLLO_",
];
/// The `init` tool set of the boundary: `--tools ""` leaves none.
pub const PINNED_INIT_TOOLS: [&str; 0] = [];

const MAX_EVENT_STREAM: usize = 4 * 1024 * 1024;
const OVERLAY_FILE: &str = "apollo-claude-settings.json";

/// Host configuration: the executable, the sign-in home and the managed-policy sources.
#[derive(Debug, Clone, Default)]
pub struct ClaudeCliConfig {
    /// Explicit executable; `None` searches `PATH` for `claude.exe`.
    pub executable: Option<PathBuf>,
    /// Passed as `USERPROFILE`.
    pub user_profile: Option<PathBuf>,
    /// Passed as `CLAUDE_CONFIG_DIR` when set; otherwise `<USERPROFILE>\.claude` is resolved.
    pub config_dir: Option<PathBuf>,
    /// Directory of the file and directory managed-policy sources.
    pub managed_policy_dir: Option<PathBuf>,
    /// Registry managed-policy sources.
    pub policy_registry: Vec<RegistryValue>,
}

impl ClaudeCliConfig {
    pub fn from_env() -> Self {
        let non_empty = |key: &str| std::env::var_os(key).filter(|v| !v.is_empty());
        let program_files = non_empty("ProgramFiles")
            .map_or_else(|| PathBuf::from(r"C:\Program Files"), PathBuf::from);
        let policy = |hive| RegistryValue {
            hive,
            subkey: r"SOFTWARE\Policies\ClaudeCode".to_string(),
            value: "Settings".to_string(),
        };
        Self {
            executable: non_empty(EXECUTABLE_ENV).map(PathBuf::from),
            user_profile: non_empty("USERPROFILE").map(PathBuf::from),
            config_dir: non_empty("CLAUDE_CONFIG_DIR").map(PathBuf::from),
            managed_policy_dir: Some(program_files.join("ClaudeCode")),
            policy_registry: vec![
                policy(RegistryHive::LocalMachine),
                policy(RegistryHive::CurrentUser),
            ],
        }
    }

    /// The configuration directory the CLI must report from `auth status`.
    pub fn resolved_config_dir(&self) -> Option<PathBuf> {
        self.config_dir
            .clone()
            .or_else(|| self.user_profile.as_ref().map(|p| p.join(".claude")))
    }
}

pub struct ClaudeCliAdapter {
    config: ClaudeCliConfig,
    table: BuildTable,
    /// Synthetic-fixture image approved by trusted wiring; the only basis for starting a
    /// diagnostic child on an image the production table does not list.
    synthetic_pin: Mutex<FixturePin>,
    boundary_revision: Mutex<String>,
    runs: CliRuns,
}

struct AuthStatus {
    sign_in: SignInState,
    supported_mode: bool,
    account: AccountIdentity,
}

impl ClaudeCliAdapter {
    pub fn new(config: ClaudeCliConfig) -> Self {
        let table = BuildTable::production(AdapterKind::CliClaude);
        #[cfg(feature = "qualification-fixture")]
        super::cli_boundary::apply_qualification_fixture_pin(&table, AdapterKind::CliClaude);
        Self {
            config,
            table,
            synthetic_pin: Mutex::new(FixturePin::from_env(AdapterKind::CliClaude)),
            boundary_revision: Mutex::new(BOUNDARY_REVISION.to_string()),
            runs: CliRuns::default(),
        }
    }

    pub fn from_env() -> Self {
        Self::new(ClaudeCliConfig::from_env())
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

    /// The live boundary observations (§4.3.2, §4.3.4).
    fn boundary_observation(&self) -> BoundaryObservation {
        let mut observation = BoundaryObservation::default();
        let config_dir = self.config.resolved_config_dir();
        let in_config = |name: &str, observe: fn(&Path) -> String| {
            config_dir
                .as_ref()
                .map_or_else(|| "unresolved".to_string(), |dir| observe(&dir.join(name)))
        };
        observation.record(
            "credential",
            in_config(".credentials.json", attribute_metadata),
        );
        observation.record(
            "policy_cache",
            in_config("remote-settings.json", attribute_metadata),
        );
        let policy_dir = self.config.managed_policy_dir.as_ref();
        for (key, name) in [
            ("policy_file", "managed-settings.json"),
            ("policy_dir", "managed-settings.d"),
            ("policy_mcp", "managed-mcp.json"),
        ] {
            let state = policy_dir.map_or_else(
                || "unresolved".to_string(),
                |d| content_state(&d.join(name)),
            );
            observation.record(key, state);
        }
        for (i, source) in self.config.policy_registry.iter().enumerate() {
            observation.record(&format!("policy_registry:{i}"), registry_state(source));
        }
        observation
    }

    fn config_fingerprint(&self, observation: &BoundaryObservation) -> String {
        let settings = self.config.resolved_config_dir().map_or_else(
            || "unresolved".to_string(),
            |d| content_state(&d.join("settings.json")),
        );
        sha256_hex(
            format!(
                "claude|{}|{settings}|{}",
                self.revision(),
                observation.digest()
            )
            .as_bytes(),
        )
    }

    fn command(&self, exe: &Path, args: &[&OsStr], cwd: &Path) -> Command {
        let mut env = base_env(exe, cwd);
        if let Some(profile) = &self.config.user_profile {
            env.push((
                OsString::from("USERPROFILE"),
                profile.as_os_str().to_owned(),
            ));
        }
        if let Some(dir) = &self.config.config_dir {
            env.push((
                OsString::from("CLAUDE_CONFIG_DIR"),
                dir.as_os_str().to_owned(),
            ));
        }
        for (key, value) in FIXED_ENV {
            env.push((OsString::from(key), OsString::from(value)));
        }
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

    /// Qualified only with a table entry that records an accepted probe-to-spawn binding and
    /// server-managed exclusion, and with every observed managed-policy source and cache absent.
    fn qualified(
        &self,
        version: &str,
        image: &LockedImage,
        observation: &BoundaryObservation,
        attested: impl FnOnce() -> bool,
    ) -> bool {
        let Some(entry) = self.table.lookup(&BuildKey {
            version,
            image_sha256: &image.image_sha256,
            boundary_revision: &self.revision(),
            account_class: ACCOUNT_CLASS,
        }) else {
            return false;
        };
        entry.binding_accepted()
            && entry.server_managed_excluded()
            && policy_absent(observation)
            && (!entry.synthetic() || (self.fixture_provenance(image) && attested()))
    }

    /// Re-runs `auth status --json` on the locked image and checks it still attests the
    /// synthetic fixture identity. Without fixture provenance no child starts.
    fn attest(&self, image: &LockedImage) -> bool {
        if !self.fixture_provenance(image) {
            return false;
        }
        let Some(scratch) = ScratchDir::create_with("apollo-claude-probe") else {
            return false;
        };
        let args = ["auth", "status", "--json"].map(OsStr::new);
        run_probe(self.command(&image.launch_path, &args, scratch.path()))
            .is_some_and(|c| attests(&c))
    }

    fn auth_status(&self, captured: &Captured) -> AuthStatus {
        let unknown = AuthStatus {
            sign_in: SignInState::AuthUnknown,
            supported_mode: true,
            account: AccountIdentity::unknown(),
        };
        match captured.ended {
            Ended::Exited(Some(1)) => {
                return AuthStatus {
                    sign_in: SignInState::NotSignedIn,
                    ..unknown
                }
            }
            Ended::Exited(Some(0)) => {}
            _ => return unknown,
        }
        let Ok(value) = parse_json_strict_no_duplicate_keys(&captured.stdout) else {
            return unknown;
        };
        let Some(status) = value.as_object() else {
            return unknown;
        };
        let text = |key: &str| status.get(key).and_then(Value::as_str).unwrap_or("");
        match status.get("loggedIn") {
            Some(Value::Bool(true)) => {}
            Some(Value::Bool(false)) => {
                return AuthStatus {
                    sign_in: SignInState::NotSignedIn,
                    ..unknown
                }
            }
            _ => return unknown,
        }
        if text("authMethod") != ACCOUNT_CLASS {
            return AuthStatus {
                supported_mode: false,
                ..unknown
            };
        }
        let resolved = self.config.resolved_config_dir();
        let reported = status.get("configDirectory").and_then(Value::as_str);
        match (resolved, reported) {
            (Some(resolved), Some(reported)) if same_path(&resolved, Path::new(reported)) => {}
            _ => return unknown,
        }
        let (method, org, email) = (text("authMethod"), text("orgId"), text("email"));
        let account = if [method, org, email].iter().all(|v| !v.is_empty()) {
            AccountIdentity::verified(account_fingerprint(method, org, email))
        } else {
            AccountIdentity::unknown()
        };
        AuthStatus {
            sign_in: SignInState::SignedIn,
            supported_mode: true,
            account,
        }
    }
}

/// SHA-256 over the domain and the probed account fields. Raw values are never stored.
pub fn account_fingerprint(auth_method: &str, org_id: &str, email: &str) -> String {
    sha256_hex(format!("{FINGERPRINT_DOMAIN}\n{auth_method}\n{org_id}\n{email}").as_bytes())
}

/// The attestation binds the image, not the sign-in: both `auth status` outcomes carry it.
fn attests(captured: &Captured) -> bool {
    matches!(captured.ended, Ended::Exited(Some(0 | 1)))
        && fixture_attestation_valid(&captured.stdout, FIXTURE_BUILD, FIXTURE_IDENTITY)
}

fn policy_absent(observation: &BoundaryObservation) -> bool {
    let absent = |key: &str| observation.get(key) == Some("absent");
    absent("policy_cache")
        && absent("policy_file")
        && absent("policy_dir")
        && absent("policy_mcp")
        && (0..)
            .map(|i| observation.get(&format!("policy_registry:{i}")))
            .take_while(Option::is_some)
            .all(|state| state == Some("absent"))
}

impl ExecutionAdapter for ClaudeCliAdapter {
    fn adapter_kind(&self) -> AdapterKind {
        AdapterKind::CliClaude
    }

    fn probe(&self, _input: &ProbeInput) -> ProbeObservation {
        let tree_kill = if tree_kill_supported() {
            ControlVerification::Verified
        } else {
            ControlVerification::Unverified
        };
        let exe = match resolve_executable(self.config.executable.as_deref(), "claude") {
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
        if !self.fixture_provenance(&image)
            && !production_image_listed(AdapterKind::CliClaude, &image)
        {
            let mut obs = self.observation(
                CapabilityState::CapabilityUnknown,
                &["fixture_provenance", "qualified_build"],
                tree_kill,
            );
            obs.executable_path_hash = Some(image.fingerprint.clone());
            return obs;
        }
        let Some(scratch) = ScratchDir::create_with("apollo-claude-probe") else {
            return self.observation(CapabilityState::CapabilityUnknown, &["scratch"], tree_kill);
        };
        let launch = image.launch_path.as_path();
        let boundary = self.boundary_observation();
        let config_fingerprint = self.config_fingerprint(&boundary);
        let run = |args: &[&str]| {
            let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
            run_probe(self.command(launch, &args, scratch.path()))
        };

        let version = run(&["--version"])
            .filter(|c| c.ended == Ended::Exited(Some(0)))
            .and_then(|c| parse_version(&c.stdout));
        let Some((version, semver)) = version else {
            let mut obs = self.observation(
                CapabilityState::CapabilityUnknown,
                &["adapter_version"],
                tree_kill,
            );
            obs.executable_path_hash = Some(image.fingerprint.clone());
            return obs;
        };
        let auth_out = run(&["auth", "status", "--json"]);
        let auth = auth_out
            .as_ref()
            .map(|c| self.auth_status(c))
            .unwrap_or(AuthStatus {
                sign_in: SignInState::AuthUnknown,
                supported_mode: true,
                account: AccountIdentity::unknown(),
            });
        let capability_state = if semver < MIN_CLAUDE_VERSION || !auth.supported_mode {
            CapabilityState::UnsupportedVersion
        } else {
            CapabilityState::Ready
        };
        let qualified = self.qualified(&version, &image, &boundary, || {
            auth_out.as_ref().is_some_and(attests)
        });
        let reported = if qualified {
            ControlVerification::Verified
        } else {
            ControlVerification::Unverified
        };
        let mut unknown_fields = Vec::new();
        if auth.account.fingerprint.is_none() {
            unknown_fields.push("account_identity".to_string());
        }
        if !qualified {
            unknown_fields.push("qualified_build".to_string());
        }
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
            account_identity: auth.account,
            capability_state,
            sign_in_state: auth.sign_in,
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
            resolve_executable(self.config.executable.as_deref(), "claude").map_err(|_| stale)?;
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
            Some(v) if v >= MIN_CLAUDE_VERSION => {}
            _ => return Err("capability_unavailable"),
        }
        // Unchanged metadata and fresh readiness never stand in for a probe-to-spawn binding.
        if !self.qualified(version, &image, &observation, || self.attest(&image)) {
            return Err("control_unverified");
        }
        Ok(Box::new(ClaudeGate {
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
            .downcast_ref::<ClaudeGate>()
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
            AdapterKind::CliClaude,
            request.profile.destination_id.as_str(),
            Some(gate.version.clone()),
            None,
            None,
            None,
        );
        let [left, right] = request.inputs;
        let prompt = build_prompt(request.goal, left, right).ok_or(refused("output_invalid"))?;
        let schema = serde_json::to_string(&comparison_output_schema())
            .map_err(|_| refused("provider_error"))?;
        let overlay_path = work_dir.join(OVERLAY_FILE);
        let overlay =
            serde_json::to_vec_pretty(&overlay()).map_err(|_| refused("provider_error"))?;
        std::fs::write(&overlay_path, overlay).map_err(|_| refused("provider_error"))?;
        let mut args: Vec<&OsStr> = [
            "-p",
            "--input-format",
            "text",
            "--output-format",
            "stream-json",
            "--verbose",
            "--json-schema",
        ]
        .iter()
        .map(OsStr::new)
        .collect();
        args.push(OsStr::new(&schema));
        args.extend(
            [
                "--safe-mode",
                "--setting-sources",
                "",
                "--strict-mcp-config",
                "--tools",
                "",
                "--disallowedTools",
                "mcp__*",
                "--disable-slash-commands",
                "--no-chrome",
                "--no-session-persistence",
                "--permission-mode",
                "dontAsk",
                "--permission-prompts",
                "none",
                "--settings",
            ]
            .iter()
            .map(OsStr::new),
        );
        args.push(overlay_path.as_os_str());
        if let Some(model) = &request.profile.requested_model {
            args.push(OsStr::new("--model"));
            args.push(OsStr::new(model));
        }
        let cmd = self.command(gate.image.launch_path.as_path(), &args, work_dir);
        let run = self
            .runs
            .supervise(
                request.run_id,
                cmd,
                prompt.as_bytes(),
                deadline.saturating_duration_since(Instant::now()),
                MAX_EVENT_STREAM,
                cancel,
            )
            .map_err(|_| refused("provider_error"))?;
        self.runs.record_post_run(
            request.run_id,
            PostRun {
                gate: gate.observation.clone(),
                home_violation: false,
            },
        );

        let summary = summarize(&run.stdout);
        let usage = summary.usage.clone();
        dispatch_ended(run.ended, run.tree_cleared, Some(usage.clone()), &resolved)?;
        let fail_with = |reason: &'static str| DispatchError::Failed {
            reason,
            usage: Some(usage.clone()),
            resolved: Some(resolved.clone()),
        };
        let staged = outcome(&run, &summary, request.goal, left, right).map_err(fail_with)?;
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

    fn confirm_unresolved_absent(&self, run_id: Uuid) -> bool {
        self.runs.confirm_unresolved_absent(run_id)
    }

    fn post_run_boundary_check(&self, run_id: Uuid) -> BoundaryCheck {
        let Some(post) = self.runs.take_post_run(run_id) else {
            return BoundaryCheck::NotApplicable;
        };
        if self.boundary_observation() != post.gate {
            BoundaryCheck::Changed
        } else {
            BoundaryCheck::Unchanged
        }
    }
}

/// Dispatch gate evidence; see `AgyGate`.
struct ClaudeGate {
    run_id: Uuid,
    version: String,
    config_fingerprint: String,
    observation: BoundaryObservation,
    image: LockedImage,
}

/// The per-run settings overlay (§4.3.4).
pub fn overlay() -> Value {
    json!({ "autoContinueAtUsageLimit": false })
}

struct StreamSummary {
    tool: bool,
    provider_error: bool,
    invalid: bool,
    results: usize,
    structured: Option<Value>,
    usage: UsageObservation,
}

fn non_empty_array(value: Option<&Value>) -> Option<bool> {
    value.and_then(Value::as_array).map(|a| !a.is_empty())
}

/// Fail-closed reading of the `stream-json --verbose` output.
fn summarize(stdout: &[u8]) -> StreamSummary {
    let mut summary = StreamSummary {
        tool: false,
        provider_error: false,
        invalid: false,
        results: 0,
        structured: None,
        usage: UsageObservation {
            measurement: MeasurementStatus::Unknown,
            amounts: UsageAmounts::default(),
        },
    };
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
            summary.invalid = true;
        }
        let Ok(event) = parse_json_strict_no_duplicate_keys(line.as_bytes()) else {
            summary.invalid = true;
            continue;
        };
        let content = || {
            event
                .get("message")
                .and_then(|m| m.get("content"))
                .and_then(Value::as_array)
                .cloned()
        };
        match event.get("type").and_then(Value::as_str) {
            Some("system") if event.get("subtype").and_then(Value::as_str) == Some("init") => {
                let tools = event
                    .get("tools")
                    .and_then(Value::as_array)
                    .map(|tools| tools.iter().map(Value::as_str).collect::<Option<Vec<_>>>());
                match tools {
                    Some(Some(tools)) if tools == PINNED_INIT_TOOLS => {}
                    Some(Some(_)) => summary.tool = true,
                    _ => summary.invalid = true,
                }
                for key in ["mcp_servers", "plugins"] {
                    match event.get(key) {
                        None => {}
                        Some(Value::Array(items)) if items.is_empty() => {}
                        Some(Value::Array(_)) => summary.tool = true,
                        Some(_) => summary.invalid = true,
                    }
                }
            }
            Some("assistant") => match content() {
                Some(items) => {
                    for item in items {
                        match item.get("type").and_then(Value::as_str) {
                            Some("text" | "thinking" | "redacted_thinking") => {}
                            Some("tool_use" | "server_tool_use" | "mcp_tool_use") => {
                                summary.tool = true
                            }
                            _ => summary.invalid = true,
                        }
                    }
                }
                None => summary.invalid = true,
            },
            // User events carry only tool results in print mode.
            Some("user") | Some("permission_denied") => summary.tool = true,
            Some("result") => {
                summary.results += 1;
                if non_empty_array(event.get("permission_denials")) == Some(true) {
                    summary.tool = true;
                }
                let subtype = event.get("subtype").and_then(Value::as_str);
                match event.get("is_error") {
                    Some(Value::Bool(true)) => summary.provider_error = true,
                    Some(Value::Bool(false)) if subtype == Some("success") => {
                        match event.get("structured_output") {
                            Some(output @ Value::Object(_)) => {
                                summary.structured = Some(output.clone())
                            }
                            _ => summary.invalid = true,
                        }
                    }
                    _ => summary.invalid = true,
                }
                if let Some(usage) = event.get("usage") {
                    let count =
                        |key: &str| usage.get(key).and_then(Value::as_i64).filter(|n| *n >= 0);
                    if let (Some(input), Some(output)) =
                        (count("input_tokens"), count("output_tokens"))
                    {
                        summary.usage = UsageObservation {
                            measurement: MeasurementStatus::Reported,
                            amounts: UsageAmounts {
                                requests: Some(1),
                                input_tokens: Some(input),
                                output_tokens: Some(output),
                                total_tokens: input.checked_add(output),
                                ..UsageAmounts::default()
                            },
                        };
                    }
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

/// Maps a finished print run whose tree exit is confirmed to staged output or an outcome. A
/// non-zero exit and `is_error: true` win over any result; tool evidence wins over both.
fn outcome(
    run: &Captured,
    summary: &StreamSummary,
    goal: &str,
    left: &apollo_core::sources::PinnedSource,
    right: &apollo_core::sources::PinnedSource,
) -> Result<apollo_core::comparison::StagedComparison, &'static str> {
    if summary.tool {
        return Err("tool_call_rejected");
    }
    if run.ended != Ended::Exited(Some(0)) || summary.provider_error {
        return Err("provider_error");
    }
    let structured = summary
        .structured
        .as_ref()
        .filter(|_| !summary.invalid)
        .ok_or("output_invalid")?;
    let message = serde_json::to_vec(structured).map_err(|_| "output_invalid")?;
    render_structured_comparison(goal, left, right, &message).map_err(|_| "output_invalid")
}

#[cfg(test)]
mod tests {
    use super::*;

    const INIT: &str =
        r#"{"type":"system","subtype":"init","tools":[],"mcp_servers":[],"plugins":[]}"#;

    fn stream(lines: &[&str]) -> StreamSummary {
        summarize(lines.join("\n").as_bytes())
    }

    #[test]
    fn stream_maps_errors_tools_and_framing() {
        let ok = r#"{"type":"result","subtype":"success","is_error":false,"structured_output":{"a":1},"usage":{"input_tokens":3,"output_tokens":4}}"#;
        let s = stream(&[INIT, ok]);
        assert!(!s.invalid && !s.tool && !s.provider_error);
        assert_eq!(s.usage.measurement, MeasurementStatus::Reported);
        let err =
            r#"{"type":"result","subtype":"success","is_error":true,"structured_output":{"a":1}}"#;
        assert!(stream(&[INIT, err]).provider_error);
        let odd = r#"{"type":"result","subtype":"error_max_turns","is_error":false,"structured_output":{"a":1}}"#;
        assert!(stream(&[INIT, odd]).invalid);
        let tools =
            r#"{"type":"system","subtype":"init","tools":["Bash"],"mcp_servers":[],"plugins":[]}"#;
        assert!(stream(&[tools, ok]).tool);
        let mcp = r#"{"type":"system","subtype":"init","tools":[],"mcp_servers":[{"name":"x"}],"plugins":[]}"#;
        assert!(stream(&[mcp, ok]).tool);
        let tool_use =
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash"}]}}"#;
        assert!(stream(&[INIT, tool_use, ok]).tool);
        let denied = r#"{"type":"result","subtype":"success","is_error":false,"structured_output":{},"permission_denials":[{"tool":"Bash"}]}"#;
        assert!(stream(&[INIT, denied]).tool);
        let missing = r#"{"type":"result","subtype":"success","is_error":false}"#;
        assert!(stream(&[INIT, missing]).invalid);
        let no_usage =
            r#"{"type":"result","subtype":"success","is_error":false,"structured_output":{}}"#;
        assert_eq!(
            stream(&[INIT, no_usage]).usage.measurement,
            MeasurementStatus::Unknown
        );
        assert!(stream(&[INIT, ok, ok]).invalid);
        assert!(stream(&[INIT]).invalid);
    }

    #[test]
    fn account_fingerprint_is_domain_separated() {
        let a = account_fingerprint("claude.ai", "org", "a@example.invalid");
        assert_ne!(
            a,
            account_fingerprint("claude.ai", "org", "b@example.invalid")
        );
        assert_eq!(a.len(), 64);
    }
}
