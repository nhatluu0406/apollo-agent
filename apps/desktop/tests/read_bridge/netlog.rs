//! Chromium `--log-net-log` capture helpers for the V11 network scenario.

#![allow(dead_code)] // `native_read_bridge` uses the full API; `read_bridge_netlog` exercises diagnostics only.

use std::io::ErrorKind;
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::Value;

/// The parts of a Chromium network log (`--log-net-log`) that this scenario reads.
pub struct NetLog {
    pub command_line: String,
    /// Event type ID to name.
    pub types: std::collections::HashMap<u64, String>,
    pub lines: Vec<Value>,
    pub events: usize,
}

/// Sanitized label for panic messages (basename only).
pub fn netlog_label(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("<netlog>")
        .to_string()
}

/// Outcome of one `read_to_string` on the capture path — no `metadata` / `is_file`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetLogFileSnapshot {
    Absent,
    Empty,
    Unreadable,
    Text(String),
}

/// Classify the last `read_to_string` result on `path`.
pub fn read_snapshot(path: &Path) -> NetLogFileSnapshot {
    match std::fs::read_to_string(path) {
        Ok(text) if text.is_empty() => NetLogFileSnapshot::Empty,
        Ok(text) => NetLogFileSnapshot::Text(text),
        Err(err) if err.kind() == ErrorKind::NotFound => NetLogFileSnapshot::Absent,
        Err(_) => NetLogFileSnapshot::Unreadable,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetLogCaptureState {
    Absent,
    Empty,
    Unreadable,
    MalformedConstants,
    NoEvents {
        bytes: u64,
    },
    MissingEndMarker {
        bytes: u64,
        events: usize,
        hosts: Vec<String>,
        marker: String,
    },
}

impl NetLogCaptureState {
    pub fn diagnose_snapshot(snapshot: &NetLogFileSnapshot, end_port: u16) -> Self {
        let marker = format!(":{end_port}");
        match snapshot {
            NetLogFileSnapshot::Absent => Self::Absent,
            NetLogFileSnapshot::Empty => Self::Empty,
            NetLogFileSnapshot::Unreadable => Self::Unreadable,
            NetLogFileSnapshot::Text(text) => {
                let bytes = text.len() as u64;
                let Some(log) = NetLog::parse(text) else {
                    return Self::MalformedConstants;
                };
                if log.events == 0 {
                    return Self::NoEvents { bytes };
                }
                let hosts = log.requested_hosts();
                if hosts.iter().any(|h| h.ends_with(&marker)) {
                    unreachable!("diagnose called without a missing marker");
                }
                Self::MissingEndMarker {
                    bytes,
                    events: log.events,
                    hosts: hosts.into_iter().take(8).collect(),
                    marker,
                }
            }
        }
    }
}

impl std::fmt::Display for NetLogCaptureState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Absent => write!(f, "log file absent (capture never started or wrong path)"),
            Self::Empty => write!(f, "log read succeeded but returned no bytes"),
            Self::Unreadable => write!(f, "log file could not be read as UTF-8 text"),
            Self::MalformedConstants => {
                write!(
                    f,
                    "log text present but missing a parseable constants header"
                )
            }
            Self::NoEvents { bytes } => write!(
                f,
                "constants parsed but no network events in capture ({bytes} bytes read)"
            ),
            Self::MissingEndMarker {
                bytes,
                events,
                hosts,
                marker,
            } => write!(
                f,
                "{bytes} bytes read, {events} events, no resolver host ending with {marker}; \
                 sample hosts {hosts:?}"
            ),
        }
    }
}

impl NetLog {
    /// The log as far as the end marker for `end_port` (see `mark_end`).
    ///
    /// Prefer calling while the owning WebView2 process is still running: on some hosts the file
    /// stays empty or is removed only after teardown.
    pub fn read(path: &Path, end_port: u16) -> Self {
        Self::try_read(path, end_port).unwrap_or_else(|failure| panic!("{failure}"))
    }

    /// As [`NetLog::read`], with the failure returned so the caller can add capture diagnostics.
    pub fn try_read(path: &Path, end_port: u16) -> Result<Self, String> {
        Self::try_read_within(path, end_port, Duration::from_secs(15))
    }

    /// Reads `path` until `end_port` appears or `timeout` elapses, returning sanitized diagnostics.
    pub fn try_read_within(path: &Path, end_port: u16, timeout: Duration) -> Result<Self, String> {
        let deadline = Instant::now() + timeout;
        let marker = format!(":{end_port}");
        let label = netlog_label(path);
        loop {
            let last = read_snapshot(path);
            if let NetLogFileSnapshot::Text(text) = &last {
                if let Some(log) = Self::parse(text) {
                    let marked = log.requested_hosts().iter().any(|h| h.ends_with(&marker));
                    if marked {
                        return Ok(log);
                    }
                }
            }
            if Instant::now() >= deadline {
                let state = NetLogCaptureState::diagnose_snapshot(&last, end_port);
                return Err(format!(
                    "network log {label}: no end marker {marker} after {:.1} s — {state}",
                    timeout.as_secs_f64()
                ));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// One JSON value per line: the constants first, then one event per line.
    pub fn parse(text: &str) -> Option<Self> {
        let mut constants = None;
        let mut lines = Vec::new();
        for line in text.lines() {
            let line = line.trim().trim_end_matches(',');
            if let Some(rest) = line.strip_prefix("{\"constants\":") {
                constants = serde_json::from_str::<Value>(rest).ok();
            } else if let Ok(event @ Value::Object(_)) = serde_json::from_str::<Value>(line) {
                if event.get("type").is_some() {
                    lines.push(event);
                }
            }
        }
        let constants = constants?;
        let types = constants["logEventTypes"]
            .as_object()?
            .iter()
            .filter_map(|(name, id)| Some((id.as_u64()?, name.clone())))
            .collect();
        let command_line = constants["clientInfo"]["command_line"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let events = lines.len();
        Some(Self {
            command_line,
            types,
            lines,
            events,
        })
    }

    fn name(&self, event: &Value) -> &str {
        let id = event["type"].as_u64().unwrap_or(u64::MAX);
        self.types.get(&id).map_or("", String::as_str)
    }

    fn named(&self, prefix: &'static str) -> impl Iterator<Item = &Value> + '_ {
        self.lines
            .iter()
            .filter(move |event| self.name(event).starts_with(prefix))
    }

    /// The `host` of every request made to the host resolver, sorted and without repeats.
    pub fn requested_hosts(&self) -> Vec<String> {
        let mut hosts: Vec<String> = self
            .named("HOST_RESOLVER_MANAGER_REQUEST")
            .filter_map(|event| event["params"]["host"].as_str())
            .map(str::to_ascii_lowercase)
            .collect();
        hosts.sort();
        hosts.dedup();
        hosts
    }

    /// Resolution work beyond the request itself: jobs, DNS or system tasks and DNS transactions.
    pub fn resolution_work(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .lines
            .iter()
            .map(|event| self.name(event))
            .filter(|name| {
                name.starts_with("DNS_TRANSACTION")
                    || (name.starts_with("HOST_RESOLVER")
                        && (name.contains("JOB") || name.contains("_TASK"))
                        && !name.contains("TASK_SEQUENCE"))
            })
            .map(str::to_string)
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// Socket connect attempts to any address, as their parameters.
    pub fn connect_attempts(&self) -> Vec<String> {
        self.named("TCP_CONNECT_ATTEMPT")
            .map(|event| event["params"].to_string())
            .filter(|params| params != "null")
            .collect()
    }

    pub fn connects_to(&self, port: u16) -> bool {
        let suffix = format!(":{port}\"");
        self.connect_attempts()
            .iter()
            .any(|params| params.contains(&suffix))
    }
}
