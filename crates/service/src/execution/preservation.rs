//! Test-only fake-home preservation harness (contract §4.1(4), §4.3.2, fixture cases XF-15 and
//! XF-16). It snapshots a synthetic home before and after a fixture probe or run: SHA-256
//! content hashes for non-credential files, attribute-only metadata for credential files, and
//! the named provider locations outside the home. Credential contents are never opened, read
//! or hashed. Writes outside the named locations count only when a process of the run's Job
//! Object made them.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use apollo_core::comparison::parse_json_strict_no_duplicate_keys;
use apollo_core::sources::sha256_hex;

use super::cli_boundary::{attribute_metadata, content_state, HomeClass};

/// What a run may change in one allowed file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Permitted {
    /// The whole file is an update-check timestamp.
    TimestampOnly,
    /// Only these top-level JSON keys may change; a change under `projects` or any history
    /// key always fails.
    JsonKeys(Vec<String>),
}

#[derive(Debug, Clone)]
pub struct Allowance {
    pub path: PathBuf,
    pub permitted: Permitted,
}

/// The fake home and named locations one fixture case observes.
#[derive(Debug, Clone, Default)]
pub struct HomeSpec {
    pub home: PathBuf,
    /// Credential files: metadata only.
    pub credentials: Vec<PathBuf>,
    pub allowances: Vec<Allowance>,
    /// Named provider locations outside the home.
    pub outside: Vec<PathBuf>,
    /// Synthetic marker that must never be retained in an allowed file.
    pub canary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    content: BTreeMap<PathBuf, String>,
    credentials: BTreeMap<PathBuf, String>,
    outside: BTreeMap<PathBuf, String>,
}

/// A file write recorded during qualification with the writing process.
#[derive(Debug, Clone)]
pub struct WriteRecord {
    pub path: PathBuf,
    pub pid: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Finding {
    PreservedChanged(PathBuf),
    AllowanceExceeded(PathBuf),
    CanaryRetained(PathBuf),
    CredentialChanged(PathBuf),
    OutsideChanged(PathBuf),
    AttributedWrite(PathBuf),
    RelocatedForbidden(String),
    RelocatedUnnamed(String),
}

impl Snapshot {
    pub fn take(spec: &HomeSpec) -> Self {
        let credentials: BTreeMap<PathBuf, String> = spec
            .credentials
            .iter()
            .map(|p| (p.clone(), attribute_metadata(p)))
            .collect();
        let mut content = BTreeMap::new();
        let mut stack = vec![spec.home.clone()];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.filter_map(Result::ok) {
                let path = entry.path();
                if credentials.contains_key(&path) {
                    continue;
                }
                if path.is_dir() {
                    stack.push(path);
                } else {
                    content.insert(path.clone(), content_state(&path));
                }
            }
        }
        let outside = spec
            .outside
            .iter()
            .map(|p| (p.clone(), content_state(p)))
            .collect();
        Self {
            content,
            credentials,
            outside,
        }
    }
}

fn is_timestamp(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes).is_ok_and(|text| {
        let text = text.trim();
        !text.is_empty()
            && text.len() <= 40
            && text
                .chars()
                .all(|c| c.is_ascii_digit() || matches!(c, '-' | ':' | 'T' | 'Z' | '.' | '+'))
    })
}

fn json_keys_only(before: Option<&[u8]>, after: &[u8], keys: &[String]) -> bool {
    let parse = |bytes: &[u8]| {
        parse_json_strict_no_duplicate_keys(bytes)
            .ok()
            .and_then(|v| v.as_object().cloned())
    };
    let Some(after) = parse(after) else {
        return false;
    };
    let before = match before {
        Some(bytes) => match parse(bytes) {
            Some(before) => before,
            None => return false,
        },
        None => Default::default(),
    };
    let names: HashSet<&String> = before.keys().chain(after.keys()).collect();
    names.into_iter().all(|name| {
        let same = before.get(name) == after.get(name);
        let protected = name == "projects" || name.to_ascii_lowercase().contains("history");
        same || (!protected && keys.contains(name))
    })
}

/// Compares two snapshots. `before_bytes` holds the pre-run content of allowed JSON files,
/// which the key-level diff needs. An empty result is a pass.
pub fn verdict(
    spec: &HomeSpec,
    before: &Snapshot,
    after: &Snapshot,
    allowed_before: &BTreeMap<PathBuf, Vec<u8>>,
    relocated: &[(String, HomeClass)],
    writes: &[WriteRecord],
    run_pids: &HashSet<u32>,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    let paths: HashSet<&PathBuf> = before.content.keys().chain(after.content.keys()).collect();
    let mut paths: Vec<&PathBuf> = paths.into_iter().collect();
    paths.sort();
    for path in paths {
        let allowance = spec.allowances.iter().find(|a| &a.path == path);
        let changed = before.content.get(path) != after.content.get(path);
        if let Some(allowance) = allowance {
            let Ok(bytes) = std::fs::read(path) else {
                if changed {
                    findings.push(Finding::AllowanceExceeded(path.clone()));
                }
                continue;
            };
            if !spec.canary.is_empty()
                && String::from_utf8_lossy(&bytes).contains(spec.canary.as_str())
            {
                findings.push(Finding::CanaryRetained(path.clone()));
            }
            if changed {
                let ok = match &allowance.permitted {
                    Permitted::TimestampOnly => is_timestamp(&bytes),
                    Permitted::JsonKeys(keys) => {
                        json_keys_only(allowed_before.get(path).map(Vec::as_slice), &bytes, keys)
                    }
                };
                if !ok {
                    findings.push(Finding::AllowanceExceeded(path.clone()));
                }
            }
        } else if changed {
            findings.push(Finding::PreservedChanged(path.clone()));
        }
    }
    for (path, meta) in &after.credentials {
        if before.credentials.get(path) != Some(meta) {
            findings.push(Finding::CredentialChanged(path.clone()));
        }
    }
    for (path, state) in &after.outside {
        if before.outside.get(path) != Some(state) {
            findings.push(Finding::OutsideChanged(path.clone()));
        }
    }
    for write in writes {
        if run_pids.contains(&write.pid) && !under(&write.path, &spec.home) {
            let named = spec.outside.iter().any(|o| under(&write.path, o));
            if !named {
                findings.push(Finding::AttributedWrite(write.path.clone()));
            }
        }
    }
    for (rel, class) in relocated {
        match class {
            HomeClass::Scratch => {}
            HomeClass::Forbidden => findings.push(Finding::RelocatedForbidden(rel.clone())),
            HomeClass::Unnamed => findings.push(Finding::RelocatedUnnamed(rel.clone())),
        }
    }
    findings
}

fn under(path: &Path, root: &Path) -> bool {
    let norm = |p: &Path| p.to_string_lossy().replace('/', "\\").to_ascii_lowercase();
    let (path, root) = (norm(path), norm(root));
    path == root || path.starts_with(&format!("{}\\", root.trim_end_matches('\\')))
}

/// Digest of a snapshot, for logs and assertions that need one stable value.
pub fn snapshot_digest(snapshot: &Snapshot) -> String {
    let mut text = String::new();
    for (map, tag) in [
        (&snapshot.content, "c"),
        (&snapshot.credentials, "m"),
        (&snapshot.outside, "o"),
    ] {
        for (path, state) in map {
            text.push_str(&format!("{tag}:{}={state}\n", path.display()));
        }
    }
    sha256_hex(text.as_bytes())
}

/// Reads the pre-run bytes of every allowed JSON file for the key-level diff.
pub fn allowed_json_before(spec: &HomeSpec) -> BTreeMap<PathBuf, Vec<u8>> {
    spec.allowances
        .iter()
        .filter(|a| matches!(a.permitted, Permitted::JsonKeys(_)))
        .filter_map(|a| std::fs::read(&a.path).ok().map(|b| (a.path.clone(), b)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_key_allowance_rejects_projects_and_history() {
        let keys = vec!["numStartups".to_string()];
        let before = br#"{"numStartups":1,"projects":{}}"#;
        assert!(json_keys_only(
            Some(before),
            br#"{"numStartups":2,"projects":{}}"#,
            &keys
        ));
        assert!(!json_keys_only(
            Some(before),
            br#"{"numStartups":2,"projects":{"C:/x":{}}}"#,
            &keys
        ));
        assert!(!json_keys_only(
            Some(before),
            br#"{"numStartups":1,"projects":{},"promptHistory":[]}"#,
            &keys
        ));
        assert!(!json_keys_only(
            Some(before),
            br#"{"numStartups":1,"projects":{},"other":1}"#,
            &keys
        ));
    }
}
