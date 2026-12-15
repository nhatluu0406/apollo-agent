//! Shared authenticated SSE watch and snapshot-recovery client for CLI and desktop.
//!
//! # Consuming from CLI or desktop
//! - `apollo show RUN`: call [`ApiClient::get_run`] to obtain a consistent `SnapshotEnvelope`.
//! - `apollo watch RUN [--after N]`: call [`ApiClient::watch_run`] and loop on
//!   [`RunWatcher::next_item`]. Emit one JSON line per [`WatchItem::Event`]. On
//!   [`WatchItem::SnapshotRefreshed`], the watcher has automatically recovered from
//!   `cursor_expired` via a fresh snapshot and advanced its cursor.
//! - `apollo wait RUN`: call [`ApiClient::wait_for_run`] (or fetch an initial snapshot and drive
//!   [`ApiClient::watch_from_snapshot`]) until the run reaches `waiting_for_input` or a terminal
//!   state.

use apollo_core::wire::{Event, Snapshot};
use uuid::Uuid;

use crate::connect::ApiClient;
use crate::error::ClientError;

/// Items yielded by [`RunWatcher::next_item`].
#[derive(Debug, Clone, PartialEq)]
pub enum WatchItem {
    /// A durable, strictly ordered event (`seq > last_applied_seq`) for the watched run.
    Event(Event),
    /// Emitted when `cursor_expired` forced a fresh `GET /v1/runs/{run_id}` snapshot refresh.
    /// `RunWatcher::last_applied_seq` has been updated to `snapshot.cursor_seq`.
    SnapshotRefreshed(Box<Snapshot>),
}

/// Low-level single-connection SSE event stream for one run.
pub struct EventStream {
    run_id: Uuid,
    response: reqwest::Response,
    parser: SseParser,
}

impl EventStream {
    pub(crate) fn new(run_id: Uuid, response: reqwest::Response) -> Self {
        Self {
            run_id,
            response,
            parser: SseParser::default(),
        }
    }

    /// Reads the next valid `Event` from this SSE connection.
    /// Returns `Ok(None)` when the server closes the stream cleanly.
    pub async fn next_event(&mut self) -> Result<Option<Event>, ClientError> {
        loop {
            if let Some(frame) = self.parser.next_frame() {
                if let Some(event) = parse_event_frame(&frame, self.run_id)? {
                    return Ok(Some(event));
                }
                continue;
            }

            match self.response.chunk().await {
                Ok(Some(chunk)) => {
                    self.parser.push_bytes(&chunk);
                }
                Ok(None) => {
                    self.parser.finish();
                    if let Some(frame) = self.parser.next_frame() {
                        if let Some(event) = parse_event_frame(&frame, self.run_id)? {
                            return Ok(Some(event));
                        }
                    }
                    return Ok(None);
                }
                Err(err) => return Err(ClientError::from(err)),
            }
        }
    }
}

/// High-level authenticated run watcher bound to one profile and one exact run ID.
///
/// Guarantees:
/// - Reconnects stay bound to the same `profile_id` and exact `run_id`.
/// - Resumes from `last_applied_seq` and suppresses duplicate deliveries (`seq <= last_applied_seq`).
/// - Automatically recovers from `cursor_expired` by fetching a fresh snapshot and continuing
///   from the snapshot's `cursor_seq`.
/// - Stops cleanly (`Ok(None)`) after delivering a terminal event or refreshing onto a terminal snapshot.
pub struct RunWatcher {
    client: ApiClient,
    profile_id: Uuid,
    run_id: Uuid,
    last_applied_seq: i64,
    terminal_seen: bool,
    stream: Option<EventStream>,
    reconnect_attempts_since_progress: usize,
}

impl RunWatcher {
    pub(crate) fn new(client: ApiClient, run_id: Uuid, after: i64) -> Self {
        let profile_id = client.discovery().profile_id;
        Self {
            client,
            profile_id,
            run_id,
            last_applied_seq: after,
            terminal_seen: false,
            stream: None,
            reconnect_attempts_since_progress: 0,
        }
    }

    pub fn run_id(&self) -> Uuid {
        self.run_id
    }

    pub fn profile_id(&self) -> Uuid {
        self.profile_id
    }

    pub fn last_applied_seq(&self) -> i64 {
        self.last_applied_seq
    }

    pub fn is_terminal(&self) -> bool {
        self.terminal_seen
    }

    /// Advances the watcher and returns the next ordered [`WatchItem`], or `Ok(None)` once
    /// the run has reached a terminal state and all durable events have been delivered.
    pub async fn next_item(&mut self) -> Result<Option<WatchItem>, ClientError> {
        loop {
            if self.terminal_seen {
                return Ok(None);
            }

            if self.stream.is_none() {
                match self
                    .client
                    .open_watch(self.run_id, self.last_applied_seq)
                    .await
                {
                    Ok(stream) => {
                        self.stream = Some(stream);
                    }
                    Err(err) if err.code() == "cursor_expired" => {
                        let snap = self.refresh_from_snapshot().await?;
                        return Ok(Some(WatchItem::SnapshotRefreshed(Box::new(snap))));
                    }
                    Err(err) if Self::is_reconnectable(&err) => {
                        self.try_reconnect_same_profile(err).await?;
                        continue;
                    }
                    Err(err) => return Err(err),
                }
            }

            let stream = self.stream.as_mut().expect("stream initialized");
            match stream.next_event().await {
                Ok(Some(event)) => {
                    // Suppress duplicate deliveries or mismatched run IDs.
                    if event.run_id != self.run_id || event.seq <= self.last_applied_seq {
                        continue;
                    }
                    self.last_applied_seq = event.seq;
                    self.reconnect_attempts_since_progress = 0;
                    if event.state.is_terminal() {
                        self.terminal_seen = true;
                        self.stream = None;
                    }
                    return Ok(Some(WatchItem::Event(event)));
                }
                Ok(None) => {
                    // Stream closed before a terminal event (e.g. retention invalidated the open
                    // stream, service drained/restarted, or forced disconnect). Reopen from
                    // `last_applied_seq`, falling back to same-profile rediscovery if needed.
                    self.stream = None;
                    if self.reconnect_attempts_since_progress >= 2 {
                        return Err(ClientError::api(
                            "transport_interrupted",
                            "watch stream closed repeatedly before terminal state",
                        ));
                    }
                    self.reconnect_attempts_since_progress += 1;
                    match self
                        .client
                        .open_watch(self.run_id, self.last_applied_seq)
                        .await
                    {
                        Ok(stream) => {
                            self.stream = Some(stream);
                            continue;
                        }
                        Err(err) if err.code() == "cursor_expired" => {
                            let snap = self.refresh_from_snapshot().await?;
                            return Ok(Some(WatchItem::SnapshotRefreshed(Box::new(snap))));
                        }
                        Err(err) if Self::is_reconnectable(&err) => {
                            self.try_reconnect_same_profile(err).await?;
                            continue;
                        }
                        Err(err) => return Err(err),
                    }
                }
                Err(err) => {
                    self.stream = None;
                    if Self::is_reconnectable(&err) {
                        self.try_reconnect_same_profile(err).await?;
                        continue;
                    }
                    return Err(err);
                }
            }
        }
    }

    async fn refresh_from_snapshot(&mut self) -> Result<Snapshot, ClientError> {
        let env = self.client.get_run(self.run_id).await?;
        let snap = env.data;
        if snap.run_id != self.run_id {
            return Err(ClientError::api(
                "invalid_request",
                "snapshot run_id mismatch during cursor recovery",
            ));
        }
        self.last_applied_seq = snap.cursor_seq;
        self.reconnect_attempts_since_progress = 0;
        if snap.state.is_terminal() {
            self.terminal_seen = true;
            self.stream = None;
        }
        Ok(snap)
    }

    async fn try_reconnect_same_profile(&mut self, cause: ClientError) -> Result<(), ClientError> {
        if self.reconnect_attempts_since_progress >= 2 {
            return Err(cause);
        }
        self.reconnect_attempts_since_progress += 1;
        self.client.rediscover_same_profile(self.profile_id).await
    }

    fn is_reconnectable(err: &ClientError) -> bool {
        matches!(
            err.code(),
            "transport_interrupted" | "service_draining" | "instance_mismatch"
        )
    }
}

#[derive(Default)]
struct SseParser {
    buffer: String,
    pending_frames: std::collections::VecDeque<SseFrame>,
}

#[derive(Debug, Default)]
struct SseFrame {
    id: Option<String>,
    event: Option<String>,
    data_lines: Vec<String>,
}

impl SseParser {
    fn push_bytes(&mut self, bytes: &[u8]) {
        self.buffer.push_str(&String::from_utf8_lossy(bytes));
        self.drain_complete_frames();
    }

    fn finish(&mut self) {
        if !self.buffer.trim().is_empty() {
            self.buffer.push_str("\n\n");
            self.drain_complete_frames();
        }
    }

    fn next_frame(&mut self) -> Option<SseFrame> {
        self.pending_frames.pop_front()
    }

    fn drain_complete_frames(&mut self) {
        loop {
            let split = self
                .buffer
                .find("\n\n")
                .map(|i| (i, 2))
                .or_else(|| self.buffer.find("\r\n\r\n").map(|i| (i, 4)));
            let Some((idx, sep_len)) = split else {
                break;
            };
            let raw_block = self.buffer[..idx].to_string();
            self.buffer.drain(..idx + sep_len);
            if let Some(frame) = parse_sse_block(&raw_block) {
                self.pending_frames.push_back(frame);
            }
        }
    }
}

fn parse_sse_block(block: &str) -> Option<SseFrame> {
    let mut frame = SseFrame::default();
    for raw_line in block.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() || line.starts_with(':') {
            continue;
        }
        let (field, value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        match field {
            "id" => frame.id = Some(value.to_string()),
            "event" => frame.event = Some(value.to_string()),
            "data" => frame.data_lines.push(value.to_string()),
            _ => {}
        }
    }
    if frame.data_lines.is_empty() {
        None
    } else {
        Some(frame)
    }
}

fn parse_event_frame(
    frame: &SseFrame,
    expected_run_id: Uuid,
) -> Result<Option<Event>, ClientError> {
    if frame.data_lines.is_empty() {
        return Ok(None);
    }
    let data = frame.data_lines.join("\n");
    let event: Event = serde_json::from_str(&data)?;
    if event.run_id != expected_run_id {
        return Err(ClientError::api(
            "invalid_request",
            "SSE event run_id does not match watched run",
        ));
    }
    if let Some(id_str) = frame.id.as_deref() {
        if id_str.parse::<i64>().ok() != Some(event.seq) {
            return Err(ClientError::api(
                "invalid_request",
                "SSE id field does not match event.seq",
            ));
        }
    }
    if let Some(ev_name) = frame.event.as_deref() {
        if ev_name != event.event_type {
            return Err(ClientError::api(
                "invalid_request",
                "SSE event field does not match event.type",
            ));
        }
    }
    Ok(Some(event))
}

#[cfg(test)]
mod tests {
    use super::*;
    use apollo_core::wire::RunState;

    #[test]
    fn sse_parser_handles_chunked_frames_comments_and_duplicates() {
        let run_id = Uuid::new_v4();
        let ev1 = Event {
            run_id,
            seq: 1,
            event_type: "admitted".into(),
            state: RunState::Queued,
            occurred_at: "2026-12-15T01:00:00Z".into(),
            extra: Default::default(),
        };
        let ev2 = Event {
            run_id,
            seq: 2,
            event_type: "state_changed".into(),
            state: RunState::Running,
            occurred_at: "2026-12-15T01:00:01Z".into(),
            extra: Default::default(),
        };
        let payload = format!(
            ": keepalive\n\nid: 1\nevent: admitted\ndata: {}\n\nid: 1\nevent: admitted\ndata: {}\n\nid: 2\nevent: state_changed\ndata: {}\n\n",
            serde_json::to_string(&ev1).unwrap(),
            serde_json::to_string(&ev1).unwrap(),
            serde_json::to_string(&ev2).unwrap(),
        );
        let mut parser = SseParser::default();
        // Feed in small chunks to verify framing across chunk boundaries.
        for chunk in payload.as_bytes().chunks(13) {
            parser.push_bytes(chunk);
        }
        let mut applied = Vec::new();
        let mut last_seq = 0i64;
        while let Some(frame) = parser.next_frame() {
            let ev = parse_event_frame(&frame, run_id).unwrap().unwrap();
            if ev.seq > last_seq {
                last_seq = ev.seq;
                applied.push(ev.seq);
            }
        }
        assert_eq!(applied, vec![1, 2]);
    }
}
