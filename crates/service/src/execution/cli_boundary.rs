//! Shared boundary for the Antigravity (`cli:agy`), Claude Code (`cli:claude`) and Codex
//! (`cli:codex`) adapters (contract §4.3): compiled-in qualified-build tables, boundary
//! observations and per-run supervision bookkeeping.
//!
//! Every production table is empty, so a production build blocks these adapters with
//! `control_unverified` and never spawns their CLIs for a run. Only a build with the
//! `qualification-fixture` feature can hold a table entry, and only one that test wiring
//! supplies for a pinned fixture image.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use apollo_core::comparison::parse_json_strict_no_duplicate_keys;
use apollo_core::execution::AdapterKind;
use apollo_core::sources::sha256_hex;
use uuid::Uuid;

use super::cli_supervision::{
    named_job_state, run_in_job, run_job_name, Captured, JobTree, NamedJob, RunSpec,
};
use super::codex::{is_exe, parse_semver, LockedImage, TeardownObserver};

/// Bound on every readiness probe child.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
/// Bound on every readiness probe's captured stdout.
pub const MAX_PROBE_OUTPUT: usize = 64 * 1024;
/// Host class of this service build: Windows with a standalone executable install.
pub const HOST_CLASS: &str = "windows/standalone-exe";

/// One entry of a compiled-in qualified-build table (§4.3.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QualifiedBuild {
    pub adapter_kind: AdapterKind,
    pub version: String,
    pub image_sha256: String,
    pub boundary_revision: String,
    pub host_class: String,
    pub account_class: String,
    pub evidence_record: String,
    /// The pinned model the entry's [Q] evidence ran (§4.3.9a Entry). A profile qualifies under
    /// the entry only with exactly this `requested_model`, so neither the CLI's configured
    /// default nor another model can run on it. Empty only on a synthetic fixture entry, which
    /// then admits any model or none; an empty model on any other entry never matches.
    pub model: String,
    /// Test-only: an accepted probe-to-spawn account and policy binding (`cli:claude`).
    /// Production builds have no such field, so no production entry can carry one.
    #[cfg(feature = "qualification-fixture")]
    pub probe_to_spawn_binding_accepted: Option<bool>,
    /// Test-only: accepted evidence that server-managed settings are excluded for the
    /// account class (`cli:claude`).
    #[cfg(feature = "qualification-fixture")]
    pub server_managed_excluded: Option<bool>,
}

impl QualifiedBuild {
    /// Whether the entry records an accepted probe-to-spawn binding. Always `false` in
    /// production builds.
    pub fn binding_accepted(&self) -> bool {
        #[cfg(feature = "qualification-fixture")]
        {
            self.probe_to_spawn_binding_accepted == Some(true)
        }
        #[cfg(not(feature = "qualification-fixture"))]
        {
            false
        }
    }

    /// Whether the entry records accepted server-managed settings exclusion. Always `false`
    /// in production builds.
    pub fn server_managed_excluded(&self) -> bool {
        #[cfg(feature = "qualification-fixture")]
        {
            self.server_managed_excluded == Some(true)
        }
        #[cfg(not(feature = "qualification-fixture"))]
        {
            false
        }
    }

    /// Whether a profile with `requested` as its model may run under this entry.
    pub fn admits_model(&self, requested: Option<&str>) -> bool {
        if self.model.is_empty() {
            return self.synthetic();
        }
        requested == Some(self.model.as_str())
    }

    /// Whether the entry qualifies a synthetic fixture, which must also attest its identity
    /// from the locked image before the entry applies.
    pub fn synthetic(&self) -> bool {
        self.evidence_record == SYNTHETIC_FIXTURE_EVIDENCE
    }
}

/// Evidence record of every test-only fixture entry.
pub const SYNTHETIC_FIXTURE_EVIDENCE: &str = "synthetic-fixture";

/// Reads the single `{"fixture":..,"fixture_identity":..}` attestation a synthetic fixture
/// prints on one stdout line, as `(fixture, identity)`. More than one attestation is none.
pub fn parse_fixture_attestation(stdout: &[u8]) -> Option<(String, String)> {
    let text = std::str::from_utf8(stdout).ok()?;
    let mut found = None;
    for line in text.lines().map(str::trim).filter(|l| l.starts_with('{')) {
        let Ok(value) = parse_json_strict_no_duplicate_keys(line.as_bytes()) else {
            continue;
        };
        let (Some(fixture), Some(identity)) = (
            value.get("fixture").and_then(|v| v.as_str()),
            value.get("fixture_identity").and_then(|v| v.as_str()),
        ) else {
            continue;
        };
        if found.is_some() {
            return None;
        }
        found = Some((fixture.to_string(), identity.to_string()));
    }
    found
}

/// Whether `stdout` attests exactly the expected fixture build and identity.
pub fn fixture_attestation_valid(stdout: &[u8], build: &str, identity: &str) -> bool {
    parse_fixture_attestation(stdout).is_some_and(|(b, i)| b == build && i == identity)
}

/// Production `cli:agy` entries: none until an accepted plan commit adds one after reviewed
/// [Q] evidence.
const AGY_PRODUCTION_BUILDS: &[QualifiedBuild] = &[];
/// Production `cli:claude` entries: none until an accepted plan commit adds one after reviewed
/// [Q] evidence.
const CLAUDE_PRODUCTION_BUILDS: &[QualifiedBuild] = &[];
/// Production `cli:codex` entries (§4.3.9): none until an accepted plan commit adds one after
/// reviewed [Q] evidence.
const CODEX_PRODUCTION_BUILDS: &[QualifiedBuild] = &[];

/// The compiled-in production table for `kind`.
pub fn production_builds(kind: AdapterKind) -> &'static [QualifiedBuild] {
    match kind {
        AdapterKind::CliAgy => AGY_PRODUCTION_BUILDS,
        AdapterKind::CliClaude => CLAUDE_PRODUCTION_BUILDS,
        AdapterKind::CliCodex => CODEX_PRODUCTION_BUILDS,
        _ => &[],
    }
}

/// What a locked image and the adapter's current bundle present to a table lookup.
pub struct BuildKey<'a> {
    pub version: &'a str,
    pub image_sha256: &'a str,
    pub boundary_revision: &'a str,
    pub account_class: &'a str,
}

/// The adapter's qualified-build table: the compiled-in production entries plus, only in a
/// test build, fixture entries set by test wiring. Nothing read from configuration, the
/// environment, the registry or a CLI self-report can add an entry.
pub struct BuildTable {
    kind: AdapterKind,
    #[cfg(feature = "qualification-fixture")]
    fixture: Mutex<Vec<QualifiedBuild>>,
}

impl BuildTable {
    pub fn production(kind: AdapterKind) -> Self {
        Self {
            kind,
            #[cfg(feature = "qualification-fixture")]
            fixture: Mutex::new(Vec::new()),
        }
    }

    /// Test-only: replaces the fixture entries.
    #[cfg(feature = "qualification-fixture")]
    pub fn replace_fixture_entries(&self, entries: Vec<QualifiedBuild>) {
        *self.fixture.lock().unwrap() = entries;
    }

    pub fn lookup(&self, key: &BuildKey<'_>) -> Option<QualifiedBuild> {
        let kind = self.kind;
        let matches = move |entry: &QualifiedBuild| {
            entry.adapter_kind == kind
                && entry.version == key.version
                && entry.image_sha256.eq_ignore_ascii_case(key.image_sha256)
                && entry.boundary_revision == key.boundary_revision
                && entry.host_class == HOST_CLASS
                && entry.account_class == key.account_class
        };
        if let Some(entry) = production_builds(kind).iter().find(|e| matches(e)) {
            return Some(entry.clone());
        }
        #[cfg(feature = "qualification-fixture")]
        {
            self.fixture
                .lock()
                .unwrap()
                .iter()
                .find(|e| matches(e))
                .cloned()
        }
        #[cfg(not(feature = "qualification-fixture"))]
        {
            None
        }
    }
}

/// The fixed set of live boundary observations (§4.3.2). Values are presence markers,
/// metadata tuples and content digests; never credential contents.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BoundaryObservation(BTreeMap<String, String>);

impl BoundaryObservation {
    pub fn record(&mut self, name: &str, value: String) {
        self.0.insert(name.to_string(), value);
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(String::as_str)
    }

    pub fn digest(&self) -> String {
        let mut text = String::new();
        for (name, value) in &self.0 {
            text.push_str(name);
            text.push('=');
            text.push_str(value);
            text.push('\n');
        }
        sha256_hex(text.as_bytes())
    }
}

/// Presence and metadata (volume serial, file ID, size, last-write time) through an
/// attribute-only handle. The contents are never opened, read, copied or hashed.
pub fn attribute_metadata(path: &Path) -> String {
    match attributes(path) {
        Ok(Some((volume, high, low, size, written))) => {
            format!("present:{volume:08x}:{high:08x}{low:08x}:{size}:{written}")
        }
        Ok(None) => "absent".to_string(),
        Err(()) => "unreadable".to_string(),
    }
}

/// Volume serial, file index (high, low), size and last-write time.
type Attributes = (u32, u32, u32, u64, u64);

#[cfg(windows)]
fn attributes(path: &Path) -> Result<Option<Attributes>, ()> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };
    const FILE_READ_ATTRIBUTES: u32 = 0x80;
    const FILE_SHARE_ALL: u32 = 0x7;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let handle = match std::fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_ALL)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
    {
        Ok(handle) => handle,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    // SAFETY: plain-old-data out-buffer; zero is a valid initial value.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: the handle is open for the call and `info` outlives it.
    let ok = unsafe { GetFileInformationByHandle(handle.as_raw_handle(), &mut info) };
    if ok == 0 {
        return Err(());
    }
    let size = (u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow);
    let written = (u64::from(info.ftLastWriteTime.dwHighDateTime) << 32)
        | u64::from(info.ftLastWriteTime.dwLowDateTime);
    Ok(Some((
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
        size,
        written,
    )))
}

#[cfg(not(windows))]
fn attributes(path: &Path) -> Result<Option<Attributes>, ()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some((0, 0, 0, meta.len(), 0))),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(()),
    }
}

/// Presence and SHA-256 of a non-credential file, or of every file under a directory.
pub fn content_state(path: &Path) -> String {
    match std::fs::symlink_metadata(path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => "absent".to_string(),
        Err(_) => "unreadable".to_string(),
        Ok(meta) if meta.is_dir() => match tree_entries(path) {
            Some(entries) => format!("dir:{}", sha256_hex(entries.join("\n").as_bytes())),
            None => "unreadable".to_string(),
        },
        Ok(_) => match std::fs::read(path) {
            Ok(bytes) => format!("sha256:{}", sha256_hex(&bytes)),
            Err(_) => "unreadable".to_string(),
        },
    }
}

fn tree_entries(root: &Path) -> Option<Vec<String>> {
    let mut entries = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).ok()? {
            let path = entry.ok()?.path();
            let rel = path.strip_prefix(root).ok()?.to_string_lossy().to_string();
            if path.is_dir() {
                entries.push(format!("{rel}/"));
                stack.push(path);
            } else {
                entries.push(format!("{rel}:{}", sha256_hex(&std::fs::read(&path).ok()?)));
            }
        }
    }
    entries.sort();
    Some(entries)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistryHive {
    LocalMachine,
    CurrentUser,
}

/// A registry value observed by presence and content hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryValue {
    pub hive: RegistryHive,
    pub subkey: String,
    pub value: String,
}

/// Presence and SHA-256 of a registry value's data. Read-only.
#[cfg(windows)]
pub fn registry_state(source: &RegistryValue) -> String {
    use windows_sys::Win32::Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
    };
    use windows_sys::Win32::System::Registry::{
        RegGetValueW, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_ANY,
    };
    let hive = match source.hive {
        RegistryHive::LocalMachine => HKEY_LOCAL_MACHINE,
        RegistryHive::CurrentUser => HKEY_CURRENT_USER,
    };
    let wide = |s: &str| {
        s.encode_utf16()
            .chain(std::iter::once(0))
            .collect::<Vec<u16>>()
    };
    let subkey = wide(&source.subkey);
    let value = wide(&source.value);
    let mut size = 0u32;
    // SAFETY: NUL-terminated UTF-16 names; a null data buffer only queries the size.
    let status = unsafe {
        RegGetValueW(
            hive,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_ANY,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut size,
        )
    };
    if status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
        return "absent".to_string();
    }
    if status != ERROR_SUCCESS {
        return "unreadable".to_string();
    }
    let mut data = vec![0u8; size as usize];
    // SAFETY: `data` is writable for `size` bytes and outlives the call.
    let status = unsafe {
        RegGetValueW(
            hive,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_ANY,
            std::ptr::null_mut(),
            data.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if status != ERROR_SUCCESS {
        return "unreadable".to_string();
    }
    data.truncate(size as usize);
    format!("sha256:{}", sha256_hex(&data))
}

#[cfg(not(windows))]
pub fn registry_state(_source: &RegistryValue) -> String {
    "absent".to_string()
}

/// A registry key observed by presence, whatever values it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryKey {
    pub hive: RegistryHive,
    pub subkey: String,
}

/// Presence of a registry key with its subkey and value counts and last-write time, or
/// `absent`. Read-only; value data is never read.
#[cfg(windows)]
pub fn registry_key_state(source: &RegistryKey) -> String {
    use windows_sys::Win32::Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, FILETIME,
    };
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryInfoKeyW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
        KEY_READ,
    };
    let hive = match source.hive {
        RegistryHive::LocalMachine => HKEY_LOCAL_MACHINE,
        RegistryHive::CurrentUser => HKEY_CURRENT_USER,
    };
    let subkey: Vec<u16> = source
        .subkey
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: NUL-terminated UTF-16 subkey; `key` receives a handle closed below.
    let status = unsafe { RegOpenKeyExW(hive, subkey.as_ptr(), 0, KEY_READ, &mut key) };
    if status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
        return "absent".to_string();
    }
    if status != ERROR_SUCCESS {
        return "unreadable".to_string();
    }
    let (mut subkeys, mut values) = (0u32, 0u32);
    let mut written = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    // SAFETY: `key` is open; every out pointer is valid or null as the API allows.
    let status = unsafe {
        RegQueryInfoKeyW(
            key,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
            &mut subkeys,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut values,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut written,
        )
    };
    // SAFETY: closes the handle opened above exactly once.
    unsafe { RegCloseKey(key) };
    if status != ERROR_SUCCESS {
        return "unreadable".to_string();
    }
    format!(
        "present:{subkeys}:{values}:{}",
        (u64::from(written.dwHighDateTime) << 32) | u64::from(written.dwLowDateTime)
    )
}

#[cfg(not(windows))]
pub fn registry_key_state(_source: &RegistryKey) -> String {
    "absent".to_string()
}

/// Class of a file found in a relocated CLI home (§4.3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeClass {
    /// A named scratch class of the boundary revision.
    Scratch,
    /// A transcript, conversation record, summary, prompt-history or source-history file.
    Forbidden,
    /// Any other file.
    Unnamed,
}

/// Path markers of the forbidden relocated-home classes; never allowed, also when a later
/// cleanup deletes them.
pub const FORBIDDEN_HOME_MARKERS: [&str; 9] = [
    "transcript",
    "conversation",
    "history",
    "summar",
    "prompt",
    "brain/",
    "knowledge/",
    "implicit/",
    "memory",
];

/// Classifies a `/`-separated path relative to a relocated home. A scratch pattern ending in
/// `/` names a directory prefix; any other pattern names one exact relative path.
pub fn classify_home_path(rel: &str, scratch: &[&str]) -> HomeClass {
    let rel = rel.replace('\\', "/").to_ascii_lowercase();
    if FORBIDDEN_HOME_MARKERS
        .iter()
        .any(|marker| rel.contains(marker))
    {
        return HomeClass::Forbidden;
    }
    let named = scratch.iter().any(|pattern| {
        let pattern = pattern.to_ascii_lowercase();
        if pattern.ends_with('/') {
            rel.starts_with(&pattern)
        } else {
            rel == pattern
        }
    });
    if named {
        HomeClass::Scratch
    } else {
        HomeClass::Unnamed
    }
}

/// Every file under a relocated home with its class. An unreadable tree is reported as one
/// unnamed entry so it never passes.
pub fn classify_home(root: &Path, scratch: &[&str]) -> Vec<(String, HomeClass)> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            if dir.exists() {
                found.push((dir.display().to_string(), HomeClass::Unnamed));
            }
            continue;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                found.push((dir.display().to_string(), HomeClass::Unnamed));
                continue;
            };
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let rel = path
                .strip_prefix(root)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            let class = classify_home_path(&rel, scratch);
            found.push((rel, class));
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

/// Where an executable lookup ended without a launchable image.
pub enum Unresolved {
    Missing,
    Unsupported,
}

/// The explicit absolute `.exe`, or `<name>.exe` on the service `PATH`. A script launcher
/// alone is unsupported.
pub fn resolve_executable(explicit: Option<&Path>, name: &str) -> Result<PathBuf, Unresolved> {
    if let Some(path) = explicit {
        if !path.is_absolute() || !path.is_file() {
            return Err(Unresolved::Missing);
        }
        return if is_exe(path) {
            Ok(path.to_path_buf())
        } else {
            Err(Unresolved::Unsupported)
        };
    }
    let search = std::env::var_os("PATH").unwrap_or_default();
    let mut launcher_only = false;
    for dir in std::env::split_paths(&search) {
        let exe = dir.join(format!("{name}.exe"));
        if exe.is_absolute() && exe.is_file() {
            return Ok(exe);
        }
        launcher_only |= [
            format!("{name}.cmd"),
            format!("{name}.ps1"),
            name.to_string(),
        ]
        .iter()
        .any(|launcher| dir.join(launcher).is_file());
    }
    Err(if launcher_only {
        Unresolved::Unsupported
    } else {
        Unresolved::Missing
    })
}

/// Minimal OS variables every adapter child receives: the system root, a `PATH` of the system
/// directories and the executable's own directory, `.EXE` only, and `TEMP`/`TMP` at `temp`.
pub fn base_env(exe: &Path, temp: &Path) -> Vec<(OsString, OsString)> {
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
    env
}

/// First semantic version on the first `--version` line, as `major.minor.patch`.
pub fn parse_version(stdout: &[u8]) -> Option<(String, (u64, u64, u64))> {
    let text = std::str::from_utf8(stdout).ok()?;
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    if line.len() > 128 || !line.chars().all(|c| c.is_ascii_graphic() || c == ' ') {
        return None;
    }
    line.split_whitespace().find_map(|token| {
        let raw = token.strip_prefix('v').unwrap_or(token);
        let semver = parse_semver(raw)?;
        Some((format!("{}.{}.{}", semver.0, semver.1, semver.2), semver))
    })
}

/// Case-insensitive comparison of two Windows paths, ignoring `\\?\`, separators style and a
/// trailing separator.
pub fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        let text = p.to_string_lossy().replace('/', "\\");
        let text = text.strip_prefix(r"\\?\").unwrap_or(&text).to_string();
        text.trim_end_matches('\\').to_ascii_lowercase()
    };
    norm(a) == norm(b)
}

/// Input-free probe in its own unnamed job: no stdin, no per-run paths.
pub fn run_probe(cmd: Command) -> Option<Captured> {
    let job = JobTree::create(None).ok()?;
    run_in_job(
        &job,
        cmd,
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

/// What the post-run check compares for one dispatched attempt.
pub struct PostRun {
    /// Observations the dispatch gate matched.
    pub gate: BoundaryObservation,
    /// A relocated-home class violation seen after confirmed tree exit.
    pub home_violation: bool,
}

/// Per-run supervision state shared by the `cli:agy` and `cli:claude` adapters: live PIDs,
/// retained jobs whose teardown was not proven, and gate observations awaiting the post-run
/// check.
#[derive(Default)]
pub struct CliRuns {
    active: Mutex<HashMap<Uuid, Vec<u32>>>,
    /// Jobs whose teardown was not proven stay open: closing the last handle would remove the
    /// job's name and hide any surviving member.
    unresolved: Mutex<HashMap<Uuid, JobTree>>,
    proven_absent: Mutex<HashSet<Uuid>>,
    post_run: Mutex<HashMap<Uuid, PostRun>>,
    dispatches: AtomicUsize,
    teardown_observer: Mutex<Option<TeardownObserver>>,
}

impl CliRuns {
    pub fn count_dispatch(&self) {
        self.dispatches.fetch_add(1, Ordering::SeqCst);
    }

    pub fn dispatch_count(&self) -> usize {
        self.dispatches.load(Ordering::SeqCst)
    }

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

    /// Runs `cmd` in the run's named Job Object with `stdin`, tracking its PID. A job whose
    /// teardown is unproven is retained for later absence proof.
    pub fn supervise(
        &self,
        run_id: Uuid,
        cmd: Command,
        stdin: &[u8],
        timeout: Duration,
        max_stdout: usize,
        cancel: &dyn Fn() -> bool,
    ) -> std::io::Result<Captured> {
        let job = JobTree::create(Some(&run_job_name(run_id)))?;
        self.active.lock().unwrap().insert(run_id, Vec::new());
        let _active = ActiveRun { runs: self, run_id };
        let observer = self.teardown_observer.lock().unwrap().clone();
        let after_terminate = observer.map(|observe| move || observe(run_id));
        let run = run_in_job(
            &job,
            cmd,
            RunSpec {
                stdin: Some(stdin),
                timeout,
                max_stdout,
                after_terminate: after_terminate.as_ref().map(|f| f as &dyn Fn()),
            },
            cancel,
            &mut |pid| {
                self.active
                    .lock()
                    .unwrap()
                    .entry(run_id)
                    .or_default()
                    .push(pid)
            },
        )?;
        if !run.tree_cleared {
            self.unresolved.lock().unwrap().insert(run_id, job);
        }
        Ok(run)
    }

    pub fn record_post_run(&self, run_id: Uuid, post: PostRun) {
        self.post_run.lock().unwrap().insert(run_id, post);
    }

    pub fn take_post_run(&self, run_id: Uuid) -> Option<PostRun> {
        self.post_run.lock().unwrap().remove(&run_id)
    }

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

    pub fn confirm_absent(&self, run_id: Uuid) -> bool {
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

    pub fn confirm_unresolved_absent(&self, run_id: Uuid) -> bool {
        !self.active.lock().unwrap().contains_key(&run_id)
            && self.retained_absence(run_id).unwrap_or(false)
    }
}

struct ActiveRun<'a> {
    runs: &'a CliRuns,
    run_id: Uuid,
}

impl Drop for ActiveRun<'_> {
    fn drop(&mut self) {
        self.runs.active.lock().unwrap().remove(&self.run_id);
    }
}

/// Whether trusted build inputs name `image` as the synthetic fixture: a pinned digest equal to
/// the locked image and a pinned identity equal to the adapter's compiled-in identity. Nothing
/// the executable prints contributes; its attestation is only a consistency check afterwards.
pub(super) fn synthetic_fixture_provenance(
    pinned_sha: Option<&str>,
    pinned_identity: Option<&str>,
    expected_identity: &str,
    image: &LockedImage,
) -> bool {
    pinned_identity == Some(expected_identity)
        && pinned_sha
            .is_some_and(|pin| pin.len() == 64 && pin.eq_ignore_ascii_case(&image.image_sha256))
}

/// The synthetic-fixture pin an adapter approved via test-only wiring. Production and
/// environment-configured adapters start empty and never read synthetic pins from the environment.
#[derive(Debug, Clone, Default)]
pub struct FixturePin {
    pub image_sha256: Option<String>,
    pub identity: Option<String>,
}

impl FixturePin {
    pub(super) fn provenance(&self, expected_identity: &str, image: &LockedImage) -> bool {
        synthetic_fixture_provenance(
            self.image_sha256.as_deref(),
            self.identity.as_deref(),
            expected_identity,
            image,
        )
    }
}

/// Whether the compiled-in production table lists `image` for `kind` at any version.
pub(super) fn production_image_listed(kind: AdapterKind, image: &LockedImage) -> bool {
    production_builds(kind)
        .iter()
        .any(|e| e.image_sha256.eq_ignore_ascii_case(&image.image_sha256))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_tables_are_empty() {
        assert!(production_builds(AdapterKind::CliAgy).is_empty());
        assert!(production_builds(AdapterKind::CliClaude).is_empty());
        assert!(production_builds(AdapterKind::CliCodex).is_empty());
        let codex = BuildTable::production(AdapterKind::CliCodex);
        assert!(codex
            .lookup(&BuildKey {
                version: "0.172.0",
                image_sha256: &"0".repeat(64),
                boundary_revision: "any",
                account_class: "chatgpt",
            })
            .is_none());
        let table = BuildTable::production(AdapterKind::CliClaude);
        let key = BuildKey {
            version: "2.1.348",
            image_sha256: &"0".repeat(64),
            boundary_revision: "any",
            account_class: "claude.ai",
        };
        assert!(table.lookup(&key).is_none());
    }

    #[test]
    fn an_entry_admits_only_its_pinned_model() {
        let entry = |evidence: &str, model: &str| QualifiedBuild {
            adapter_kind: AdapterKind::CliCodex,
            version: "0.172.0".to_string(),
            image_sha256: "0".repeat(64),
            boundary_revision: "r".to_string(),
            host_class: HOST_CLASS.to_string(),
            account_class: "chatgpt".to_string(),
            evidence_record: evidence.to_string(),
            model: model.to_string(),
            #[cfg(feature = "qualification-fixture")]
            probe_to_spawn_binding_accepted: None,
            #[cfg(feature = "qualification-fixture")]
            server_managed_excluded: None,
        };
        let real = entry(&"e".repeat(64), "gpt-6-luna");
        assert!(real.admits_model(Some("gpt-6-luna")));
        // The CLI default and any other model stay off a reviewed entry.
        assert!(!real.admits_model(None));
        assert!(!real.admits_model(Some("gpt-6-mini")));
        assert!(!real.admits_model(Some("GPT-6-LUNA")));
        // A real entry without a model never matches; a synthetic one admits any.
        assert!(!entry(&"e".repeat(64), "").admits_model(Some("gpt-6-luna")));
        let synthetic = entry(SYNTHETIC_FIXTURE_EVIDENCE, "");
        assert!(synthetic.admits_model(None) && synthetic.admits_model(Some("other")));
    }

    #[cfg(windows)]
    #[test]
    fn registry_keys_report_presence_without_reading_values() {
        let absent = RegistryKey {
            hive: RegistryHive::CurrentUser,
            subkey: r"SOFTWARE\Apollo-Test-Absent-7f3c\Nested".to_string(),
        };
        assert_eq!(registry_key_state(&absent), "absent");
        let present = RegistryKey {
            hive: RegistryHive::CurrentUser,
            subkey: "SOFTWARE".to_string(),
        };
        assert!(registry_key_state(&present).starts_with("present:"));
    }

    #[test]
    fn relocated_home_classes() {
        let scratch = ["runtime/", "last_check.timestamp"];
        assert_eq!(
            classify_home_path("runtime/lock", &scratch),
            HomeClass::Scratch
        );
        assert_eq!(
            classify_home_path("last_check.timestamp", &scratch),
            HomeClass::Scratch
        );
        for forbidden in [
            "history.jsonl",
            "conversations/a.pb",
            "conversation_summaries.db",
            "runtime/transcript.json",
            "brain/x",
        ] {
            assert_eq!(
                classify_home_path(forbidden, &scratch),
                HomeClass::Forbidden,
                "{forbidden}"
            );
        }
        assert_eq!(
            classify_home_path("other.bin", &scratch),
            HomeClass::Unnamed
        );
    }

    #[test]
    fn versions_parse_from_vendor_lines() {
        assert_eq!(
            parse_version(b"2.1.348 (Claude Code)\n").map(|v| v.1),
            Some((2, 1, 348))
        );
        assert_eq!(
            parse_version(b"agy v1.6.1\n").map(|v| v.0),
            Some("1.6.1".into())
        );
        assert!(parse_version(b"no version here").is_none());
    }

    #[test]
    fn fixture_identities_and_attestation_lines() {
        use crate::execution::{agy, claude};
        assert_eq!(
            agy::FIXTURE_IDENTITY,
            sha256_hex(b"apollo-agy-fixture:v1:offline")
        );
        assert_eq!(
            claude::FIXTURE_IDENTITY,
            sha256_hex(b"apollo-claude-fixture:v1:offline")
        );
        let line = |b: &str, i: &str| format!(r#"{{"fixture":"{b}","fixture_identity":"{i}"}}"#);
        let ok = format!(
            "1.6.1 (x)\n{}\n",
            line(agy::FIXTURE_BUILD, agy::FIXTURE_IDENTITY)
        );
        assert!(fixture_attestation_valid(
            ok.as_bytes(),
            agy::FIXTURE_BUILD,
            agy::FIXTURE_IDENTITY
        ));
        let wrong = format!("1.6.1\n{}\n", line(agy::FIXTURE_BUILD, &"0".repeat(64)));
        assert!(!fixture_attestation_valid(
            wrong.as_bytes(),
            agy::FIXTURE_BUILD,
            agy::FIXTURE_IDENTITY
        ));
        let twice = format!("{ok}{}\n", line(agy::FIXTURE_BUILD, agy::FIXTURE_IDENTITY));
        assert!(parse_fixture_attestation(twice.as_bytes()).is_none());
        let dup = format!(
            r#"{{"fixture":"{}","fixture_identity":"x","fixture_identity":"{}"}}"#,
            agy::FIXTURE_BUILD,
            agy::FIXTURE_IDENTITY
        );
        assert!(parse_fixture_attestation(dup.as_bytes()).is_none());
        assert!(parse_fixture_attestation(b"1.6.1 (apollo-agy-fixture)\n").is_none());
    }

    #[test]
    fn attribute_metadata_tracks_presence_and_writes() {
        let dir = std::env::temp_dir().join(format!("apollo-attr-{}", Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join(".credentials.json");
        assert_eq!(attribute_metadata(&file), "absent");
        std::fs::write(&file, b"synthetic").unwrap();
        let first = attribute_metadata(&file);
        assert!(first.starts_with("present:"), "{first}");
        std::fs::write(&file, b"synthetic-longer").unwrap();
        assert_ne!(attribute_metadata(&file), first);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn synthetic_provenance_needs_pinned_digest_and_identity() {
        use crate::execution::{agy, claude};
        let dir = std::env::temp_dir().join(format!("apollo-prov-{}", Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let exe = dir.join("fixture.exe");
        std::fs::write(&exe, b"synthetic image").unwrap();
        let image = LockedImage::open(&exe).expect("locked image");
        let sha = sha256_hex(b"synthetic image");
        let upper = sha.to_ascii_uppercase();
        let other = "0".repeat(64);
        let id = agy::FIXTURE_IDENTITY;
        let prov = |sha: Option<&str>, identity: Option<&str>| {
            synthetic_fixture_provenance(sha, identity, id, &image)
        };
        assert!(prov(Some(&sha), Some(id)));
        assert!(prov(Some(&upper), Some(id)));
        assert!(!prov(Some(&sha), None), "digest alone");
        assert!(
            !prov(Some(&sha), Some(claude::FIXTURE_IDENTITY)),
            "other identity"
        );
        assert!(!prov(Some(&other), Some(id)), "other image");
        assert!(!prov(None, Some(id)), "identity alone");
        assert!(!prov(Some(""), Some(id)));
        assert!(!production_image_listed(AdapterKind::CliAgy, &image));
        assert!(!production_image_listed(AdapterKind::CliClaude, &image));
        drop(image);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
