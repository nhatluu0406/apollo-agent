//! Shared authenticated SSE watch and snapshot-recovery client for CLI and desktop.
//!
//! # Consuming from CLI or desktop
//! - `apollo show RUN`: call [`ApiClient::get_run`] to obtain a consistent `SnapshotEnvelope`.
//! - `apollo watch RUN [--after N]`: call [`ApiClient::watch_run`] and loop on
//!   [`RunWatcher::next_item`]. Emit one JSON line per [`WatchItem::Event`]. On
//!   [`WatchItem::SnapshotRefreshed`], the watcher has automatically recovered from
//!   `cursor_expired` via a fresh snapshot and advanced its cursor.
//! - `apollo wait RUN`: call [`ApiClient::wait_for_run`] (or fetch an initial snapshot and drive
//!   [`ApiClient::watch_from_snapshot`]) until the run reaches a current `waiting_for_input` or
//!   terminal state.

use std::collections::VecDeque;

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
    /// Any incomplete trailing frame on a dropped connection is discarded without advancing
    /// the caller's checkpoint so reconnect replays it cleanly.
    pub async fn next_event(&mut self) -> Result<Option<Event>, ClientError> {
        loop {
            if let Some(frame_res) = self.parser.next_frame() {
                let frame = frame_res?;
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
                    // Per SSE framing rules, only blank-line-terminated frames are complete.
                    // Discard any incomplete trailing bytes on EOF to preserve the last checkpoint.
                    self.parser.discard_incomplete();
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
/// - Stops cleanly (`Ok(None)`) after delivering a terminal event, refreshing onto a terminal
///   snapshot, or observing an empty terminal stream at an already-consumed terminal cursor.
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
                    // Stream closed before delivering a terminal event. Distinguish between:
                    // 1) An already-consumed terminal cursor (server legitimately sent 0 events
                    //    and closed because `after == cursor_seq` and run is terminal), vs.
                    // 2) A mid-stream disconnect before the final cursor or retention invalidation.
                    self.stream = None;

                    match self.client.get_run(self.run_id).await {
                        Ok(env) => {
                            if self.client.discovery().profile_id != self.profile_id {
                                return Err(ClientError::api(
                                    "profile_mismatch",
                                    "profile mismatch during watch completion check",
                                ));
                            }
                            let snap = env.data;
                            if snap.run_id != self.run_id {
                                return Err(ClientError::api(
                                    "invalid_request",
                                    "snapshot run_id mismatch during watch completion check",
                                ));
                            }
                            if snap.state.is_terminal() && snap.cursor_seq <= self.last_applied_seq
                            {
                                self.terminal_seen = true;
                                return Ok(None);
                            }
                        }
                        Err(err) if Self::is_reconnectable(&err) => {
                            self.try_reconnect_same_profile(err).await?;
                            continue;
                        }
                        Err(err) => return Err(err),
                    }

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
        if self.client.discovery().profile_id != self.profile_id {
            return Err(ClientError::api(
                "profile_mismatch",
                "profile mismatch during cursor recovery",
            ));
        }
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
    buffer: Vec<u8>,
    pending_frames: VecDeque<Result<SseFrame, ClientError>>,
}

#[derive(Debug, Default)]
struct SseFrame {
    id: Option<String>,
    event: Option<String>,
    data_lines: Vec<String>,
}

impl SseParser {
    fn push_bytes(&mut self, bytes: &[u8]) {
        self.buffer.extend_from_slice(bytes);
        self.drain_complete_frames();
    }

    fn discard_incomplete(&mut self) {
        self.buffer.clear();
    }

    fn next_frame(&mut self) -> Option<Result<SseFrame, ClientError>> {
        self.pending_frames.pop_front()
    }

    fn drain_complete_frames(&mut self) {
        while let Some((idx, sep_len)) = find_frame_delimiter(&self.buffer) {
            let raw_block: Vec<u8> = self.buffer.drain(..idx + sep_len).collect();
            let frame_bytes = &raw_block[..idx];
            match std::str::from_utf8(frame_bytes) {
                Ok(text) => {
                    if let Some(frame) = parse_sse_block(text) {
                        self.pending_frames.push_back(Ok(frame));
                    }
                }
                Err(err) => {
                    self.pending_frames.push_back(Err(ClientError::api(
                        "invalid_request",
                        format!("invalid UTF-8 in SSE frame: {err}"),
                    )));
                }
            }
        }
    }
}

fn find_frame_delimiter(buf: &[u8]) -> Option<(usize, usize)> {
    let lf = buf.windows(2).position(|w| w == b"\n\n").map(|i| (i, 2));
    let crlf = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|i| (i, 4));
    match (lf, crlf) {
        (Some(a), Some(b)) => Some(if a.0 <= b.0 { a } else { b }),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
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
        for chunk in payload.as_bytes().chunks(13) {
            parser.push_bytes(chunk);
        }
        let mut applied = Vec::new();
        let mut last_seq = 0i64;
        while let Some(frame_res) = parser.next_frame() {
            let frame = frame_res.unwrap();
            let ev = parse_event_frame(&frame, run_id).unwrap().unwrap();
            if ev.seq > last_seq {
                last_seq = ev.seq;
                applied.push(ev.seq);
            }
        }
        assert_eq!(applied, vec![1, 2]);
    }

    #[test]
    fn sse_parser_preserves_multibyte_vietnamese_utf8_across_chunks_and_discards_incomplete_tail() {
        let run_id = Uuid::new_v4();
        let note = "Tiếng Việt — đối chiếu bản thảo";
        let mut extra = std::collections::BTreeMap::new();
        extra.insert("note".into(), serde_json::Value::String(note.into()));
        let ev1 = Event {
            run_id,
            seq: 1,
            event_type: "admitted".into(),
            state: RunState::Queued,
            occurred_at: "2026-12-15T01:00:00Z".into(),
            extra,
        };
        let frame1 = format!(
            "id: 1\nevent: admitted\ndata: {}\n\n",
            serde_json::to_string(&ev1).unwrap()
        );
        let bytes1 = frame1.as_bytes();

        // Find the multi-byte UTF-8 sequence for 'ế' (E1 BA BF) and split right inside it.
        let target_char = "ế".as_bytes();
        assert_eq!(target_char.len(), 3);
        let pos = bytes1
            .windows(target_char.len())
            .position(|w| w == target_char)
            .expect("find Vietnamese character bytes");
        let split_at = pos + 1;

        let mut parser = SseParser::default();
        parser.push_bytes(&bytes1[..split_at]);
        assert!(parser.next_frame().is_none());
        parser.push_bytes(&bytes1[split_at..]);

        // Also push a truncated incomplete second frame (mid-UTF-8, no \n\n) simulating a drop.
        let incomplete_tail = b"id: 2\nevent: state_changed\ndata: {\"note\":\"Ti\xE1\xBA";
        parser.push_bytes(incomplete_tail);

        // Complete frame 1 decodes with the exact Vietnamese string.
        let frame = parser.next_frame().expect("frame 1").expect("valid utf8");
        let decoded = parse_event_frame(&frame, run_id).unwrap().unwrap();
        assert_eq!(decoded.seq, 1);
        assert_eq!(
            decoded.extra.get("note").and_then(|v| v.as_str()),
            Some(note)
        );

        // On dropped connection EOF, incomplete tail is discarded without corrupting checkpoint.
        parser.discard_incomplete();
        assert!(parser.next_frame().is_none());
    }
}
