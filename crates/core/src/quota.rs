//! Read-only CLI quota observations (X1.5a, `contracts/v1/execution.md` section 6).
//!
//! Pure normalization: the service runs the bounded read and passes the captured bytes here.
//! An observation holds only normalized fields and reason codes. Raw output, account text and
//! provider messages are never copied into it. Observations are advisory: they never change
//! readiness, admission or dispatch.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Oldest Antigravity CLI whose `usage --json` shape the normalizer reads (O1.4 evidence).
pub const MIN_AGY_USAGE_VERSION: (u64, u64, u64) = (1, 5, 22);
/// A bucket at or below this remaining fraction counts as exhausted.
pub const EXHAUSTED_FRACTION: f64 = 0.005;
/// Longest provider group label kept; anything else becomes `group_<n>`.
pub const MAX_GROUP_LABEL: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuotaStatus {
    /// Every observed window has quota left.
    Ready,
    /// At least one group is exhausted and another is not.
    Limited,
    /// Every group is exhausted.
    Blocked,
    SignedOut,
    /// The sign-in mode has no quota read (Antigravity with a Gemini API key).
    ApiKey,
    UnsupportedVersion,
    /// No trustworthy observation: unsupported provider, missing fields or an unproven read.
    Unknown,
    /// The read failed: timeout, spawn failure or malformed output.
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuotaWindow {
    #[serde(rename = "5h")]
    FiveHours,
    Weekly,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResetKind {
    /// The provider reported a reset time for a window in use.
    Fixed,
    /// A full 5-hour window reports a moving estimate, not a started window.
    Projected,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuotaBucket {
    pub window: QuotaWindow,
    /// Remaining share in percent, rounded to two decimals; `null` when not reported.
    pub remaining_pct: Option<f64>,
    pub resets_at: Option<String>,
    pub reset_kind: ResetKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuotaGroup {
    pub group: String,
    /// `ready`, `blocked` or `unknown`.
    pub status: QuotaStatus,
    pub blocked_until: Option<String>,
    pub buckets: Vec<QuotaBucket>,
}

/// One normalized, redacted read. `observed_at` is set by the service.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuotaObservation {
    pub adapter_kind: String,
    pub cli_version: Option<String>,
    pub observed_at: String,
    /// The read that produced the observation, such as `agy usage --json`; `null` when none ran.
    pub source: Option<String>,
    pub status: QuotaStatus,
    pub groups: Vec<QuotaGroup>,
    /// Stable reason codes, never provider text.
    pub reasons: Vec<String>,
}

impl QuotaObservation {
    pub fn unknown(adapter_kind: &str, reason: &str) -> Self {
        Self::status(adapter_kind, None, None, QuotaStatus::Unknown, reason)
    }

    pub fn status(
        adapter_kind: &str,
        cli_version: Option<String>,
        source: Option<&str>,
        status: QuotaStatus,
        reason: &str,
    ) -> Self {
        Self {
            adapter_kind: adapter_kind.to_string(),
            cli_version,
            observed_at: String::new(),
            source: source.map(str::to_string),
            status,
            groups: Vec::new(),
            reasons: vec![reason.to_string()],
        }
    }
}

/// The first `major.minor.patch` in `text`, as O1.4 parsed it.
pub fn parse_semver(text: &str) -> Option<(u64, u64, u64)> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let boundary = i == 0 || !(bytes[i - 1].is_ascii_digit() || bytes[i - 1] == b'.');
        if boundary && bytes[i].is_ascii_digit() {
            let rest = &text[i..];
            let token: String = rest
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            let parts: Vec<&str> = token.split('.').collect();
            if parts.len() >= 3 && parts[..3].iter().all(|p| !p.is_empty()) {
                let next = rest[parts[..3].join(".").len()..].chars().next();
                if !next.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
                    let n = |p: &str| p.parse::<u64>().ok();
                    if let (Some(a), Some(b), Some(c)) = (n(parts[0]), n(parts[1]), n(parts[2])) {
                        return Some((a, b, c));
                    }
                }
            }
            i += token.len().max(1);
        } else {
            i += 1;
        }
    }
    None
}

fn version_text((a, b, c): (u64, u64, u64)) -> String {
    format!("{a}.{b}.{c}")
}

/// The `agy --version` step: the parsed version, or the observation that ends the read.
pub fn agy_version(stdout: &str, timed_out: bool) -> Result<String, Box<QuotaObservation>> {
    let kind = "cli:agy";
    let source = Some("agy --version");
    if timed_out {
        return Err(Box::new(QuotaObservation::status(
            kind,
            None,
            source,
            QuotaStatus::Error,
            "version_timeout",
        )));
    }
    let Some(version) = parse_semver(stdout) else {
        return Err(Box::new(QuotaObservation::status(
            kind,
            None,
            source,
            QuotaStatus::Unknown,
            "version_unparseable",
        )));
    };
    if version < MIN_AGY_USAGE_VERSION {
        return Err(Box::new(QuotaObservation::status(
            kind,
            Some(version_text(version)),
            source,
            QuotaStatus::UnsupportedVersion,
            "version_below_minimum",
        )));
    }
    Ok(version_text(version))
}

fn timestamp(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?;
    let parsed = chrono::DateTime::parse_from_rfc3339(text).ok()?;
    Some(
        parsed
            .with_timezone(&chrono::Utc)
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    )
}

fn label(value: &Value, index: usize) -> String {
    let name = ["name", "group", "id"]
        .iter()
        .filter_map(|k| value.get(*k).and_then(Value::as_str))
        .map(str::trim)
        .find(|s| !s.is_empty());
    let safe = |s: &&str| {
        s.chars().count() <= MAX_GROUP_LABEL
            && !s.contains('@')
            && s.chars()
                .all(|c| c.is_alphanumeric() || " .,&()+-_".contains(c))
    };
    match name.filter(safe) {
        Some(name) => name.to_string(),
        None => format!("group_{}", index + 1),
    }
}

fn contains_any(text: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| text.contains(n))
}

/// Normalizes one `agy usage --json` read. It reads only `command.data.groups`.
pub fn normalize_agy_usage(
    cli_version: &str,
    exit_code: Option<i32>,
    stdout: &[u8],
    stderr: &[u8],
    timed_out: bool,
) -> QuotaObservation {
    let kind = "cli:agy";
    let source = Some("agy usage --json");
    let version = Some(cli_version.to_string());
    let end = |status, reason: &str| {
        QuotaObservation::status(kind, version.clone(), source, status, reason)
    };
    if timed_out {
        return end(QuotaStatus::Error, "usage_timeout");
    }
    let out = String::from_utf8_lossy(stdout);
    let combined = format!("{out}\n{}", String::from_utf8_lossy(stderr)).to_lowercase();
    if combined.contains("gemini api key")
        || (combined.contains("api key")
            || combined.contains("api-key")
            || combined.contains("api_key"))
            && contains_any(&combined, &["not available", "unavailable", "unsupported"])
    {
        return end(QuotaStatus::ApiKey, "api_key_auth_unsupported");
    }
    if contains_any(
        &combined,
        &[
            "not signed in",
            "signed out",
            "login required",
            "unauthenticated",
            "run agy login",
        ],
    ) {
        return end(QuotaStatus::SignedOut, "not_signed_in");
    }
    // A failed read is never normalized, even when it printed JSON.
    if exit_code != Some(0) {
        return end(QuotaStatus::Unknown, "usage_exit_nonzero");
    }
    let Some(parsed) = serde_json::from_slice::<Value>(stdout).ok() else {
        return end(QuotaStatus::Error, "invalid_json_output");
    };
    let groups = parsed
        .pointer("/command/data/groups")
        .and_then(Value::as_array)
        .filter(|g| !g.is_empty());
    let Some(groups) = groups else {
        return end(QuotaStatus::Unknown, "missing_quota_groups");
    };

    let mut normalized = Vec::new();
    let (mut any_blocked, mut all_blocked, mut any_unknown) = (false, true, false);
    for (index, group) in groups.iter().enumerate() {
        if !group.is_object() {
            any_unknown = true;
            all_blocked = false;
            continue;
        }
        let raw = group
            .get("buckets")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut buckets = Vec::new();
        let mut blocked = false;
        let mut unknown = raw.is_empty();
        let mut blocked_until: Option<String> = None;
        for bucket in &raw {
            if !bucket.is_object() {
                unknown = true;
                continue;
            }
            let window = match bucket
                .get("window")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_lowercase()
                .as_str()
            {
                "5h" => QuotaWindow::FiveHours,
                "weekly" => QuotaWindow::Weekly,
                _ => QuotaWindow::Other,
            };
            let fraction = bucket
                .get("remaining_fraction")
                .and_then(|v| v.as_f64().or_else(|| v.as_str()?.parse().ok()))
                .filter(|f| (0.0..=1.0).contains(f));
            let resets_at = timestamp(bucket.get("reset_time"));
            let reset_kind = match (&resets_at, fraction) {
                (None, _) => ResetKind::Unknown,
                (Some(_), Some(f)) if window == QuotaWindow::FiveHours && f >= 1.0 => {
                    ResetKind::Projected
                }
                _ => ResetKind::Fixed,
            };
            match fraction {
                None => unknown = true,
                Some(f) if f <= EXHAUSTED_FRACTION => {
                    blocked = true;
                    // RFC 3339 UTC strings of equal precision order lexically.
                    if let Some(at) = &resets_at {
                        if blocked_until.as_ref().is_none_or(|b| at > b) {
                            blocked_until = Some(at.clone());
                        }
                    }
                }
                Some(_) => {}
            }
            buckets.push(QuotaBucket {
                window,
                remaining_pct: fraction.map(|f| (f * 10_000.0).round() / 100.0),
                resets_at,
                reset_kind,
            });
        }
        let status = if blocked {
            any_blocked = true;
            QuotaStatus::Blocked
        } else {
            all_blocked = false;
            if unknown {
                any_unknown = true;
                QuotaStatus::Unknown
            } else {
                QuotaStatus::Ready
            }
        };
        normalized.push(QuotaGroup {
            group: label(group, index),
            status,
            blocked_until,
            buckets,
        });
    }
    let status = if normalized.is_empty() {
        QuotaStatus::Unknown
    } else if all_blocked {
        QuotaStatus::Blocked
    } else if any_blocked {
        QuotaStatus::Limited
    } else if any_unknown {
        QuotaStatus::Unknown
    } else {
        QuotaStatus::Ready
    };
    QuotaObservation {
        adapter_kind: kind.to_string(),
        cli_version: version,
        observed_at: String::new(),
        source: source.map(str::to_string),
        status,
        groups: normalized,
        reasons: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    //! The O1.4 fixture cases (retired helper at `19465e6`), through this module. Execution
    //! contract 6 maps each case to its verifier.
    use super::*;
    use serde_json::json;

    fn read(stdout: Value) -> QuotaObservation {
        let bytes = match stdout {
            Value::String(s) => s.into_bytes(),
            v => serde_json::to_vec(&v).unwrap(),
        };
        normalize_agy_usage("1.6.1", Some(0), &bytes, b"", false)
    }

    fn text(obs: &QuotaObservation) -> String {
        serde_json::to_string(obs).unwrap()
    }

    #[test]
    fn independent_windows_are_limited_and_redacted() {
        let obs = read(json!({
            "response": "RAW-RESPONSE-CANARY alice.secret@example.com ya29.secret-oauth-token",
            "usage": { "input_tokens": 0, "output_tokens": 0 },
            "num_turns": 0,
            "command": { "data": {
                "account_email": "alice.secret@example.com",
                "groups": [
                    { "name": "Gemini Models", "buckets": [
                        { "id": "gemini-weekly", "window": "weekly", "remaining_fraction": 0.003476, "reset_time": "2026-12-20T08:32:13Z" },
                        { "id": "gemini-5h", "window": "5h", "remaining_fraction": 1.0, "reset_time": "2026-12-19T14:08:49Z" }
                    ] },
                    { "name": "Claude and GPT models", "buckets": [
                        { "id": "3p-weekly", "window": "weekly", "remaining_fraction": 1.0 },
                        { "id": "3p-5h", "window": "5h", "remaining_fraction": 1.0 }
                    ] }
                ]
            } }
        }));
        let out = text(&obs);
        for leak in ["RAW-RESPONSE-CANARY", "alice.secret", "ya29."] {
            assert!(!out.contains(leak), "{leak} leaked: {out}");
        }
        assert_eq!(obs.cli_version.as_deref(), Some("1.6.1"));
        assert_eq!(obs.status, QuotaStatus::Limited);
        assert_eq!(obs.groups.len(), 2);
        let g0 = &obs.groups[0];
        assert_eq!(g0.group, "Gemini Models");
        assert_eq!(g0.status, QuotaStatus::Blocked);
        assert_eq!(g0.blocked_until.as_deref(), Some("2026-12-20T08:32:13Z"));
        assert_eq!(g0.buckets[0].remaining_pct, Some(0.35));
        assert_eq!(g0.buckets[0].reset_kind, ResetKind::Fixed);
        assert_eq!(g0.buckets[1].reset_kind, ResetKind::Projected);
        assert_eq!(obs.groups[1].status, QuotaStatus::Ready);
        assert_eq!(obs.groups[1].buckets[0].reset_kind, ResetKind::Unknown);
    }

    #[test]
    fn every_group_blocked_is_blocked() {
        let obs = read(json!({ "command": { "data": { "groups": [
            { "name": "Gemini Models", "buckets": [
                { "window": "weekly", "remaining_fraction": 0.0, "reset_time": "2026-12-20T08:32:13Z" }
            ] }
        ] } } }));
        assert_eq!(obs.status, QuotaStatus::Blocked);
    }

    #[test]
    fn untouched_windows_are_ready_and_extra_keys_are_dropped() {
        let obs = read(json!({
            "extra_top_level": { "nested": 123 },
            "command": { "data": { "future_field": "ignored", "groups": [
                { "name": "Gemini Models", "extra_group_key": true, "buckets": [
                    { "window": "weekly", "remaining_fraction": 1.0, "extra_bucket": "x" },
                    { "window": "5h", "remaining_fraction": 1.0 }
                ] }
            ] } }
        }));
        assert_eq!(obs.status, QuotaStatus::Ready);
        assert_eq!(obs.groups[0].buckets[0].reset_kind, ResetKind::Unknown);
        assert!(!text(&obs).contains("future_field"));
    }

    #[test]
    fn missing_fields_are_unknown() {
        let obs = read(json!({ "command": { "data": { "groups": [
            { "name": "Gemini Models", "buckets": [ { "window": "weekly" } ] }
        ] } } }));
        assert_eq!(obs.status, QuotaStatus::Unknown);
        let obs = read(json!({ "command": { "data": {} } }));
        assert_eq!(obs.status, QuotaStatus::Unknown);
        assert_eq!(obs.reasons, ["missing_quota_groups"]);
    }

    #[test]
    fn api_key_sign_in_has_no_quota_and_leaks_nothing() {
        let err = b"agy usage is not available when you sign in with a Gemini API key (AIzaSySecretKey123456)";
        let obs = normalize_agy_usage("1.6.1", Some(1), b"", err, false);
        assert_eq!(obs.status, QuotaStatus::ApiKey);
        assert!(!text(&obs).contains("AIzaSy"));
    }

    #[test]
    fn signed_out_is_distinct_from_an_unknown_failure() {
        let obs = normalize_agy_usage(
            "1.6.1",
            Some(1),
            b"",
            b"Not signed in. Run agy login to authenticate.",
            false,
        );
        assert_eq!(obs.status, QuotaStatus::SignedOut);
        let obs = normalize_agy_usage("1.6.1", Some(1), b"", b"error code E_AUTH_999", false);
        assert_eq!(obs.status, QuotaStatus::Unknown);
        assert!(!text(&obs).contains("E_AUTH_999"));
    }

    #[test]
    fn old_and_unparseable_versions_end_the_read() {
        let obs = agy_version("agy v1.5.21", false).unwrap_err();
        assert_eq!(obs.status, QuotaStatus::UnsupportedVersion);
        assert_eq!(obs.cli_version.as_deref(), Some("1.5.21"));
        assert_eq!(agy_version("agy v1.5.22", false).unwrap(), "1.5.22");
        assert_eq!(
            agy_version("1.6.1 (apollo-agy-fixture)", false).unwrap(),
            "1.6.1"
        );
        let obs = agy_version("agy dev build", false).unwrap_err();
        assert_eq!(obs.status, QuotaStatus::Unknown);
        let obs = agy_version("", true).unwrap_err();
        assert_eq!(obs.status, QuotaStatus::Error);
    }

    #[test]
    fn non_json_output_is_an_error_without_its_bytes() {
        let obs = read(json!("NOT-JSON-SECRET-PAYLOAD bob@example.com"));
        assert_eq!(obs.status, QuotaStatus::Error);
        let out = text(&obs);
        assert!(!out.contains("NOT-JSON") && !out.contains("bob@"));
        let obs = normalize_agy_usage("1.6.1", None, b"", b"", true);
        assert_eq!(obs.status, QuotaStatus::Error);
        assert_eq!(obs.reasons, ["usage_timeout"]);
    }

    #[test]
    fn a_failed_read_with_json_is_not_normalized() {
        let body = br#"{"command":{"data":{"groups":[{"name":"g","buckets":[{"window":"weekly","remaining_fraction":1.0}]}]}}}"#;
        let obs = normalize_agy_usage("1.6.1", Some(2), body, b"", false);
        assert_eq!(obs.status, QuotaStatus::Unknown);
        assert!(obs.groups.is_empty());
        assert_eq!(obs.reasons, ["usage_exit_nonzero"]);
    }

    #[test]
    fn unsafe_group_labels_are_replaced() {
        let obs = read(json!({ "command": { "data": { "groups": [
            { "name": "alice@example.com", "buckets": [ { "window": "weekly", "remaining_fraction": 0.5 } ] },
            { "name": "x".repeat(65), "buckets": [ { "window": "weekly", "remaining_fraction": 0.5 } ] }
        ] } } }));
        assert_eq!(obs.groups[0].group, "group_1");
        assert_eq!(obs.groups[1].group, "group_2");
    }
}
