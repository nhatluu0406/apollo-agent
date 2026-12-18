//! Child-process probes for O1.2a.2 T1, T2 and T2b (Windows, `diag-io-test-hooks`).
//!
//! The parent re-executes this test binary as a disposable child selected by
//! `APOLLO_DIAG_CHILD`. The child holds the real `runtime/owner.lock`, runs
//! `DiagnosticsSink`, and exchanges `PROBE` lines with the parent over stdin/stdout.
//! Every parent wait has a deadline, a watchdog terminates only the spawned child,
//! and observations print as `OBS` lines (run with `--nocapture` to record them).
//!
//! - T1 (standard): a connected pipe write is pending through the test hook.
//! - T2 (ignored, focused): an NTFS batch oplock stalls the rotation `CreateFileW`.
//! - T2b (ignored, focused): the child is terminated during the T2 stall.

#![cfg(all(windows, feature = "diag-io-test-hooks"))]

use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use apollo_client::diagnostics::{
    create_new_pref, pref_path, read_pref_epoch, try_update_pref_once, DiagnosticsSink,
    ExclusiveUpdateResult, FileWriterConfig, PrefEpoch, DIAG_TEST_PIPE_NAME, MAX_SLOT_BYTES,
    TEST_BLOCKING_PIPE, TEST_PIPE_IO_PENDING,
};
use apollo_client::profile::win::{
    create_new_protected_file, create_protected_directory, open_protected_owner_lock,
};
use apollo_core::diagnostics::{
    DiagComponent, DiagEvent, DiagEventName, DiagFields, PrefRecord, PrefState, PrefWriter,
};
use tempfile::TempDir;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, HANDLE,
    INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, GetFileSizeEx, ReadFile, FILE_FLAG_OVERLAPPED, FILE_GENERIC_READ,
    FILE_GENERIC_WRITE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    PIPE_ACCESS_INBOUND,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PeekNamedPipe, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::Win32::System::IO::{CancelSynchronousIo, DeviceIoControl, OVERLAPPED};

const CHILD_ENV: &str = "APOLLO_DIAG_CHILD";
const ROOT_ENV: &str = "APOLLO_DIAG_ROOT";
const RAW_ENV: &str = "APOLLO_DIAG_RAW_PATH";
/// `CTL_CODE(FILE_DEVICE_FILE_SYSTEM, 2, METHOD_BUFFERED, FILE_ANY_ACCESS)`.
const FSCTL_REQUEST_BATCH_OPLOCK: u32 = 0x0009_0008;
/// Size the `write_blocking_pipe` hook pads every stalled write to.
const PIPE_WRITE_LEN: u64 = 512 * 1024;
const RUNNER: FileWriterConfig = FileWriterConfig {
    prefix: "runner",
    slots: 4,
};

// ---------------------------------------------------------------- shared helpers

fn event(second: u32, count: u32) -> DiagEvent {
    DiagEvent {
        v: DiagEvent::SCHEMA_V,
        ts: format!("2026-01-01T00:00:{second:02}.000Z"),
        c: DiagComponent::Runner,
        ev: DiagEventName::SinkDropped,
        fields: DiagFields {
            count: Some(count),
            ..Default::default()
        },
    }
}

fn slot(root: &Path, index: u32) -> PathBuf {
    root.join("logs").join(format!("runner.{index}.jsonl"))
}

fn lock_path(root: &Path) -> PathBuf {
    root.join("runtime").join("owner.lock")
}

fn len_of(path: &Path) -> Option<u64> {
    std::fs::metadata(path).ok().map(|m| m.len())
}

fn wait_until(timeout: Duration, mut f: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if f() {
            return true;
        }
        thread::sleep(Duration::from_millis(10));
    }
    f()
}

// ---------------------------------------------------------------- child side

#[test]
#[ignore = "child entry point; the probes run it with APOLLO_DIAG_CHILD set"]
fn child_entry() {
    let Ok(mode) = std::env::var(CHILD_ENV) else {
        return;
    };
    match mode.as_str() {
        "pipe_stall" => child_pipe_stall(),
        "rotation_stall" => child_rotation_stall(),
        "raw_open" => child_raw_open(),
        other => panic!("unknown child mode {other}"),
    }
}

fn say(msg: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "PROBE {msg}");
    let _ = out.flush();
}

/// Blocks until the parent sends `cmd`. A closed stdin means the parent is gone.
fn wait_cmd(cmd: &str) {
    let stdin = std::io::stdin();
    let mut line = String::new();
    loop {
        line.clear();
        match stdin.lock().read_line(&mut line) {
            Ok(0) | Err(_) => {
                say("parent_gone");
                std::process::exit(3);
            }
            Ok(_) if line.trim() == cmd => return,
            Ok(_) => {}
        }
    }
}

fn child_fail(msg: &str) -> ! {
    say(&format!("fail {msg}"));
    std::process::exit(2);
}

fn child_root() -> PathBuf {
    PathBuf::from(std::env::var(ROOT_ENV).expect("root env"))
}

fn child_start(
    root: &Path,
) -> (
    File,
    DiagnosticsSink,
    apollo_client::diagnostics::DiagnosticsProducer,
    PrefEpoch,
) {
    create_protected_directory(&root.join("runtime")).expect("runtime dir");
    let lock = open_protected_owner_lock(&lock_path(root)).expect("owner lock");
    say(&format!("locked pid={}", std::process::id()));
    let epoch = read_pref_epoch(&pref_path(root)).expect("pref epoch");
    let (sink, producer) =
        DiagnosticsSink::start(root.to_path_buf(), RUNNER, true, epoch).expect("sink");
    (lock, sink, producer, epoch)
}

/// Shutdown in the service drop order: diagnostics are joined first, the lock is released last.
fn child_shutdown_then_release(lock: File, mut sink: DiagnosticsSink) {
    wait_cmd("shutdown");
    let started = Instant::now();
    sink.shutdown();
    say(&format!(
        "shutdown_returned ms={}",
        started.elapsed().as_millis()
    ));
    wait_cmd("release");
    drop(sink);
    drop(lock);
    say("released");
}

fn child_pipe_stall() {
    let root = child_root();
    let (lock, sink, producer, epoch) = child_start(&root);
    producer.try_emit_with_epoch(epoch, &event(0, 1));
    if !wait_until(Duration::from_secs(10), || {
        len_of(&slot(&root, 0)).unwrap_or(0) > 0
    }) {
        child_fail("record A not written");
    }
    say(&format!(
        "a_written bytes={}",
        len_of(&slot(&root, 0)).unwrap()
    ));

    wait_cmd("stall");
    TEST_PIPE_IO_PENDING.store(false, Ordering::SeqCst);
    TEST_BLOCKING_PIPE.store(true, Ordering::SeqCst);
    producer.try_emit_with_epoch(epoch, &event(1, 2));
    if !wait_until(Duration::from_secs(10), || {
        TEST_PIPE_IO_PENDING.load(Ordering::SeqCst)
    }) {
        child_fail("pipe write never entered");
    }
    say("pipe_write_entered");
    // Queued behind the stalled write; shutdown must drop it unwritten.
    producer.try_emit_with_epoch(epoch, &event(2, 3));
    say("c_queued");
    child_shutdown_then_release(lock, sink);
}

fn child_rotation_stall() {
    let root = child_root();
    let (lock, sink, producer, epoch) = child_start(&root);
    let before = len_of(&slot(&root, 0)).unwrap_or(0);
    producer.try_emit_with_epoch(epoch, &event(0, 1));
    if !wait_until(Duration::from_secs(10), || {
        len_of(&slot(&root, 0)).unwrap_or(0) > before
    }) {
        child_fail("record A not written");
    }
    say(&format!(
        "a_written bytes={}",
        len_of(&slot(&root, 0)).unwrap()
    ));
    wait_cmd("stall");
    producer.try_emit_with_epoch(epoch, &event(1, 2));
    say("b_emitted");
    child_shutdown_then_release(lock, sink);
}

/// OS-level control: a plain `CreateFileW` blocked by an oplock break, cancelled by
/// `CancelSynchronousIo` from another thread. Reports the raw result and timing.
fn child_raw_open() {
    let path = PathBuf::from(std::env::var(RAW_ENV).expect("raw path env"));
    let done = Arc::new(AtomicBool::new(false));
    let done_t = Arc::clone(&done);
    let opener = thread::spawn(move || {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let started = Instant::now();
        let result = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0,
                FILE_SHARE_READ,
                None,
                OPEN_EXISTING,
                Default::default(),
                None,
            )
        };
        let elapsed = started.elapsed().as_millis();
        done_t.store(true, Ordering::SeqCst);
        match result {
            Ok(handle) => {
                unsafe {
                    let _ = CloseHandle(handle);
                }
                say(&format!("open_returned ok ms={elapsed}"));
            }
            Err(e) => say(&format!(
                "open_returned err hresult=0x{:08X} ms={elapsed}",
                e.code().0 as u32
            )),
        }
    });
    say("opening");
    wait_cmd("cancel");
    let started = Instant::now();
    let mut calls = 0u32;
    let mut first_ok = None;
    use std::os::windows::io::AsRawHandle;
    let raw = HANDLE(opener.as_raw_handle() as _);
    while !done.load(Ordering::SeqCst) && started.elapsed() < Duration::from_secs(10) {
        calls += 1;
        let r = unsafe { CancelSynchronousIo(raw) };
        if r.is_ok() && first_ok.is_none() {
            first_ok = Some(calls);
        }
        unsafe {
            let _ = WaitForSingleObject(raw, 20);
        }
    }
    say(&format!(
        "cancel_loop done={} calls={calls} first_ok_call={first_ok:?} ms={}",
        done.load(Ordering::SeqCst),
        started.elapsed().as_millis()
    ));
    wait_cmd("finish");
    let _ = opener.join();
    say("finished");
}

// ---------------------------------------------------------------- parent side

struct Probe {
    name: &'static str,
    child: Arc<Mutex<Child>>,
    stdin: ChildStdin,
    lines: Receiver<String>,
    started: Instant,
    watchdog_stop: Arc<AtomicBool>,
}

impl Probe {
    fn spawn(
        name: &'static str,
        mode: &str,
        root: &Path,
        extra: &[(&str, &Path)],
        deadline: Duration,
    ) -> Self {
        let exe = std::env::current_exe().expect("current exe");
        let args = [
            "child_entry",
            "--exact",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ];
        let mut cmd = Command::new(&exe);
        cmd.args(args)
            .env(CHILD_ENV, mode)
            .env(ROOT_ENV, root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (key, value) in extra {
            cmd.env(key, value);
        }
        let mut child = cmd.spawn().expect("spawn child");
        let started = Instant::now();
        println!(
            "OBS {name} +0ms spawn pid={} cmd=\"{} {}\" {CHILD_ENV}={mode}",
            child.id(),
            exe.file_name().unwrap().to_string_lossy(),
            args.join(" ")
        );
        let (tx, rx) = channel();
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let tx_err = tx.clone();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Some(at) = line.find("PROBE ") {
                    let rest = &line[at + "PROBE ".len()..];
                    let _ = tx.send(rest.to_string());
                }
            }
        });
        thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let _ = tx_err.send(format!("stderr {line}"));
            }
        });
        let stdin = child.stdin.take().unwrap();
        let child = Arc::new(Mutex::new(child));
        let watchdog_stop = Arc::new(AtomicBool::new(false));
        let (wd_child, wd_stop) = (Arc::clone(&child), Arc::clone(&watchdog_stop));
        thread::spawn(move || {
            while started.elapsed() < deadline {
                if wd_stop.load(Ordering::SeqCst) {
                    return;
                }
                thread::sleep(Duration::from_millis(100));
            }
            if !wd_stop.load(Ordering::SeqCst) {
                let mut child = wd_child.lock().unwrap();
                if matches!(child.try_wait(), Ok(None)) {
                    println!(
                        "OBS {name} watchdog deadline {deadline:?} reached; terminating own child"
                    );
                    let _ = child.kill();
                }
            }
        });
        Self {
            name,
            child,
            stdin,
            lines: rx,
            started,
            watchdog_stop,
        }
    }

    fn obs(&self, msg: impl AsRef<str>) {
        println!(
            "OBS {} +{}ms {}",
            self.name,
            self.started.elapsed().as_millis(),
            msg.as_ref()
        );
    }

    /// Next child line starting with `tag`, recording every line seen on the way.
    fn try_expect(&self, tag: &str, timeout: Duration) -> Option<String> {
        let until = Instant::now() + timeout;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left) {
                Ok(line) => {
                    self.obs(format!("child: {line}"));
                    if line.starts_with("fail ") {
                        panic!("{} child failed: {line}", self.name);
                    }
                    if line.starts_with(tag) {
                        return Some(line);
                    }
                }
                Err(RecvTimeoutError::Timeout) => return None,
                Err(RecvTimeoutError::Disconnected) => return None,
            }
        }
    }

    fn expect(&self, tag: &str, timeout: Duration) -> String {
        self.try_expect(tag, timeout)
            .unwrap_or_else(|| panic!("{}: no `{tag}` from child within {timeout:?}", self.name))
    }

    /// Asserts the child reports nothing new for `quiet`.
    fn quiet_for(&self, quiet: Duration) -> bool {
        match self.lines.recv_timeout(quiet) {
            Ok(line) => {
                self.obs(format!("child (unexpected): {line}"));
                false
            }
            Err(_) => true,
        }
    }

    fn send(&mut self, cmd: &str) {
        self.obs(format!("send {cmd}"));
        writeln!(self.stdin, "{cmd}").expect("child stdin");
        self.stdin.flush().expect("child stdin flush");
    }

    fn wait_exit(&self, timeout: Duration) -> Option<ExitStatus> {
        let until = Instant::now() + timeout;
        loop {
            if let Ok(Some(status)) = self.child.lock().unwrap().try_wait() {
                return Some(status);
            }
            if Instant::now() >= until {
                return None;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn terminate(&self) {
        self.obs("TerminateProcess own child");
        self.child.lock().unwrap().kill().expect("terminate child");
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.watchdog_stop.store(true, Ordering::SeqCst);
        let mut child = self.child.lock().unwrap();
        if matches!(child.try_wait(), Ok(None)) {
            println!(
                "OBS {} cleanup: terminating own child pid={}",
                self.name,
                child.id()
            );
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

enum LockProbe {
    Held,
    Acquired(File),
}

fn probe_lock(root: &Path) -> LockProbe {
    match open_protected_owner_lock(&lock_path(root)) {
        Ok(file) => LockProbe::Acquired(file),
        Err(e) if e.code() == "profile_locked" => LockProbe::Held,
        Err(e) => panic!("lock probe: {e:?}"),
    }
}

fn off_attempt(root: &Path, epoch: PrefEpoch, secs: u32) -> ExclusiveUpdateResult {
    let record = PrefRecord {
        state: PrefState::Off,
        writer: PrefWriter::Desktop,
        updated_utc_secs: secs,
        generation: epoch.generation,
    };
    try_update_pref_once(&pref_path(root), record, secs)
}

fn stage_on(root: &Path) -> PrefEpoch {
    create_protected_directory(root).expect("root");
    create_new_pref(&pref_path(root), &PrefRecord::encode_on_runner_init(1)).expect("pref");
    read_pref_epoch(&pref_path(root)).expect("epoch")
}

/// Size and mtime come from metadata. Bytes are read only when the writer is not holding
/// the slot with share mode 0; unreadable bytes compare as unknown.
#[derive(Debug, Clone)]
struct SlotState {
    len: Option<u64>,
    modified: Option<SystemTime>,
    bytes: Option<Vec<u8>>,
}

impl PartialEq for SlotState {
    fn eq(&self, other: &Self) -> bool {
        let bytes_match = match (&self.bytes, &other.bytes) {
            (Some(a), Some(b)) => a == b,
            _ => true,
        };
        self.len == other.len && self.modified == other.modified && bytes_match
    }
}

fn slot_state(path: &Path) -> SlotState {
    let meta = std::fs::metadata(path).ok();
    SlotState {
        len: meta.as_ref().map(|m| m.len()),
        modified: meta.and_then(|m| m.modified().ok()),
        bytes: std::fs::read(path).ok(),
    }
}

/// Snapshot of `logs/`; `skip` names a slot that must not be opened (it is oplocked).
fn logs_snapshot_skip(root: &Path, skip: Option<u32>) -> Vec<(String, SlotState)> {
    let skip_name = skip.map(|i| format!("runner.{i}.jsonl"));
    let mut out = Vec::new();
    let Ok(dir) = std::fs::read_dir(root.join("logs")) else {
        return out;
    };
    for entry in dir {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let state = if Some(&name) == skip_name.as_ref() {
            SlotState {
                len: None,
                modified: None,
                bytes: None,
            }
        } else {
            slot_state(&path)
        };
        out.push((name, state));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn logs_snapshot(root: &Path) -> Vec<(String, SlotState)> {
    logs_snapshot_skip(root, None)
}

fn logs_snapshot_except(root: &Path, skip: u32) -> Vec<(String, SlotState)> {
    logs_snapshot_skip(root, Some(skip))
}

fn baseline_without(baseline: &[(String, SlotState)], skip: u32) -> Vec<(String, SlotState)> {
    let skip_name = format!("runner.{skip}.jsonl");
    baseline
        .iter()
        .map(|(name, state)| {
            let state = if *name == skip_name {
                SlotState {
                    len: None,
                    modified: None,
                    bytes: None,
                }
            } else {
                state.clone()
            };
            (name.clone(), state)
        })
        .collect()
}

fn fingerprint(bytes: &[u8]) -> u64 {
    // FNV-1a; enough to show identical content in the log next to the exact comparison.
    bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

fn describe(snapshot: &[(String, SlotState)]) -> String {
    snapshot
        .iter()
        .map(|(name, s)| match &s.bytes {
            Some(bytes) => format!("{name}={:?}B/fnv={:016x}", s.len, fingerprint(bytes)),
            None => format!("{name}={:?}B/unreadable", s.len),
        })
        .collect::<Vec<_>>()
        .join(",")
}

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// A batch oplock held without ever acknowledging the break.
struct Oplock {
    file: Option<OwnedHandle>,
    event: OwnedHandle,
    overlapped: Box<OVERLAPPED>,
}

impl Oplock {
    fn take(path: &Path) -> Self {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let file = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                FILE_GENERIC_READ.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                None,
            )
        }
        .expect("oplock open");
        let file = OwnedHandle(file);
        let event =
            OwnedHandle(unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.expect("event"));
        let mut overlapped = Box::new(OVERLAPPED::default());
        overlapped.hEvent = event.0;
        let result = unsafe {
            DeviceIoControl(
                file.0,
                FSCTL_REQUEST_BATCH_OPLOCK,
                None,
                0,
                None,
                0,
                None,
                Some(&mut *overlapped),
            )
        };
        match result {
            Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {}
            other => panic!("batch oplock not granted on {}: {other:?}", path.display()),
        }
        Self {
            file: Some(file),
            event,
            overlapped,
        }
    }

    /// True once a conflicting open has triggered the break (never acknowledged).
    fn break_requested(&self, timeout: Duration) -> bool {
        unsafe { WaitForSingleObject(self.event.0, timeout.as_millis() as u32) == WAIT_OBJECT_0 }
    }

    fn size(&self) -> i64 {
        let mut size = 0i64;
        unsafe { GetFileSizeEx(self.file.as_ref().unwrap().0, &mut size) }.expect("size");
        size
    }

    /// Closes the holder handle, which acknowledges the break implicitly.
    fn release(&mut self) {
        if self.file.take().is_some() {
            // The FSCTL completes on close; keep `overlapped` alive until it signals.
            unsafe {
                let _ = WaitForSingleObject(self.event.0, 5_000);
            }
        }
    }
}

impl Drop for Oplock {
    fn drop(&mut self) {
        self.release();
        let _ = &self.overlapped;
    }
}

struct PipeServer(OwnedHandle);

impl PipeServer {
    fn create() -> Self {
        let wide: Vec<u16> = DIAG_TEST_PIPE_NAME.encode_utf16().chain([0]).collect();
        let handle = unsafe {
            CreateNamedPipeW(
                PCWSTR(wide.as_ptr()),
                PIPE_ACCESS_INBOUND,
                PIPE_TYPE_BYTE | PIPE_WAIT,
                1,
                0,
                4096,
                0,
                None,
            )
        };
        assert_ne!(handle, INVALID_HANDLE_VALUE, "pipe server");
        Self(OwnedHandle(handle))
    }

    /// The client connects first, so this returns at once with `ERROR_PIPE_CONNECTED`.
    fn confirm_connected(&self) {
        match unsafe { ConnectNamedPipe(self.0 .0, None) } {
            Ok(()) => {}
            Err(e) if e.code() == ERROR_PIPE_CONNECTED.to_hresult() => {}
            Err(e) => panic!("pipe connect: {e:?}"),
        }
    }

    fn available(&self) -> u32 {
        let mut avail = 0u32;
        unsafe { PeekNamedPipe(self.0 .0, None, 0, None, Some(&mut avail), None) }.expect("peek");
        avail
    }

    /// Drains after the client has exited: remaining data, then `ERROR_BROKEN_PIPE`.
    fn drain_after_client_exit(&self) -> u64 {
        let mut total = 0u64;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let mut read = 0u32;
            match unsafe { ReadFile(self.0 .0, Some(&mut buf), Some(&mut read), None) } {
                Ok(()) if read > 0 => total += u64::from(read),
                Ok(()) => return total,
                Err(e) if e.code() == ERROR_BROKEN_PIPE.to_hresult() => return total,
                Err(e) => panic!("pipe drain: {e:?}"),
            }
        }
    }
}

/// Holds the lock for `hold`, asserting the logs directory never changes meanwhile.
fn assert_stable_while_locked(
    probe: &Probe,
    root: &Path,
    baseline: &[(String, SlotState)],
    hold: Duration,
) -> File {
    let LockProbe::Acquired(lock) = probe_lock(root) else {
        panic!("{}: owner.lock not acquirable after child exit", probe.name);
    };
    probe.obs("second process acquired owner.lock");
    thread::sleep(hold);
    let after = logs_snapshot(root);
    probe.obs(format!(
        "logs after {hold:?} under new owner: {}",
        describe(&after)
    ));
    assert_eq!(
        baseline,
        after.as_slice(),
        "log bytes changed after lock release"
    );
    lock
}

/// T1: a connected pipe write is pending under the gate; Off stays unconfirmed and the
/// lock stays held until shutdown cancels the write, the worker exits and the child
/// releases the lock. Log bytes are unchanged afterwards.
#[test]
fn t1_child_pipe_stall_cancel_then_release() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("profile");
    let epoch = stage_on(&root);
    let pipe = PipeServer::create();
    let mut p = Probe::spawn("T1", "pipe_stall", &root, &[], Duration::from_secs(90));

    p.expect("locked", Duration::from_secs(20));
    assert!(matches!(probe_lock(&root), LockProbe::Held));
    p.obs("owner.lock held by child");
    p.expect("a_written", Duration::from_secs(15));
    let baseline = logs_snapshot(&root);
    p.obs(format!("logs baseline: {}", describe(&baseline)));

    p.send("stall");
    p.expect("pipe_write_entered", Duration::from_secs(15));
    pipe.confirm_connected();
    p.expect("c_queued", Duration::from_secs(5));
    thread::sleep(Duration::from_millis(500));
    let peek_1 = pipe.available();
    let off = off_attempt(&root, epoch, epoch.updated_utc_secs + 1);
    p.obs(format!(
        "pipe bytes available={peek_1}; Off attempt during stall: {off:?}"
    ));
    assert!(
        matches!(off, ExclusiveUpdateResult::SharingExhausted),
        "Off confirmed while write pending"
    );
    assert!(
        matches!(probe_lock(&root), LockProbe::Held),
        "lock free while write pending"
    );
    p.obs("owner.lock held during stall");
    assert!(
        p.quiet_for(Duration::from_secs(1)),
        "child progressed during stall"
    );
    let peek_2 = pipe.available();
    p.obs(format!("pipe bytes available after 1 s={peek_2} (NPFS exposes the queued write; it completes only when read)"));
    assert_eq!(peek_1, peek_2, "reader-side data changed during stall");
    assert!(peek_2 > 0, "no stalled write data queued");
    assert_eq!(baseline, logs_snapshot(&root), "slot changed during stall");

    p.send("shutdown");
    let line = p.expect("shutdown_returned", Duration::from_secs(20));
    p.obs(format!("worker joined: {line}"));
    assert!(
        matches!(probe_lock(&root), LockProbe::Held),
        "lock released before child release step"
    );
    p.obs("owner.lock still held after join, before release");
    p.send("release");
    p.expect("released", Duration::from_secs(10));
    let status = p.wait_exit(Duration::from_secs(20)).expect("child exit");
    p.obs(format!("child exit: {status:?}"));
    assert!(status.success());

    let received = pipe.drain_after_client_exit();
    let outcome = if received < PIPE_WRITE_LEN {
        "cancelled"
    } else {
        "completed"
    };
    p.obs(format!(
        "pipe received {received}/{PIPE_WRITE_LEN} bytes: write {outcome}"
    ));
    assert!(
        received < PIPE_WRITE_LEN,
        "stalled pipe write completed instead of being cancelled"
    );

    let _lock = assert_stable_while_locked(&p, &root, &baseline, Duration::from_secs(2));
    let off = off_attempt(&root, epoch, epoch.updated_utc_secs + 2);
    p.obs(format!("Off after release: {off:?}"));
    assert!(matches!(off, ExclusiveUpdateResult::Confirmed(_)));
    assert_eq!(baseline, logs_snapshot(&root), "slot changed after Off");
    assert_eq!(
        baseline.len(),
        1,
        "unexpected log entries: {}",
        describe(&baseline)
    );
    let text = String::from_utf8(std::fs::read(slot(&root, 0)).unwrap()).unwrap();
    p.obs(format!("runner.0 content: {}", text.trim_end()));
    assert_eq!(text.lines().count(), 1, "only record A may be on disk");
    assert!(text.contains("\"count\":1"), "record A missing");
}

/// Stages `runner.0` so record A fits and record B forces rotation to `runner.1`.
fn stage_rotation(root: &Path) -> PrefEpoch {
    let epoch = stage_on(root);
    create_protected_directory(&root.join("logs")).expect("logs");
    let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    for index in 1..4 {
        let file = create_new_protected_file(&slot(root, index)).expect("slot");
        file.set_modified(old).expect("mtime");
    }
    let line = event(0, 1).encode_line().unwrap().len() as i64;
    assert_eq!(line, event(1, 2).encode_line().unwrap().len() as i64);
    let size = MAX_SLOT_BYTES - line - line / 2;
    let mut file = create_new_protected_file(&slot(root, 0)).expect("slot 0");
    let mut fill = vec![b'x'; size as usize];
    *fill.last_mut().unwrap() = b'\n';
    file.write_all(&fill).unwrap();
    file.set_modified(SystemTime::now()).expect("mtime");
    epoch
}

/// OS control for A1: plain `CreateFileW` blocked by an unacknowledged batch oplock break,
/// then `CancelSynchronousIo` from another thread of the same child.
fn raw_open_cancel(temp: &Path) {
    let raw = temp.join("raw-oplock.dat");
    std::fs::write(&raw, b"raw").unwrap();
    let mut oplock = Oplock::take(&raw);
    let mut p = Probe::spawn(
        "T2-raw",
        "raw_open",
        temp,
        &[(RAW_ENV, &raw)],
        Duration::from_secs(60),
    );
    p.expect("opening", Duration::from_secs(20));
    let broke = oplock.break_requested(Duration::from_secs(10));
    p.obs(format!("oplock break requested by child open: {broke}"));
    assert!(broke, "child open did not reach the oplock");
    assert!(
        p.quiet_for(Duration::from_secs(1)),
        "raw open returned without break ack"
    );
    p.obs("raw CreateFileW still blocked 1 s after break request");
    p.send("cancel");
    let open = p.try_expect("open_returned", Duration::from_secs(15));
    let cancel = p.expect("cancel_loop", Duration::from_secs(15));
    p.obs(format!(
        "raw result with oplock still held: {open:?}; {cancel}"
    ));
    oplock.release();
    p.obs("oplock released");
    if open.is_none() {
        let late = p.try_expect("open_returned", Duration::from_secs(10));
        p.obs(format!("raw open after release: {late:?}"));
    }
    p.send("finish");
    p.expect("finished", Duration::from_secs(10));
    p.obs(format!(
        "child exit: {:?}",
        p.wait_exit(Duration::from_secs(10))
    ));
    assert!(
        open.is_some(),
        "CancelSynchronousIo did not cancel the oplock-blocked CreateFileW"
    );
}

/// Shared T2/T2b prefix: A written, oplock on `runner.1`, B stalls rotation under the gate.
fn rotation_stall(
    name: &'static str,
    temp: &Path,
) -> (PathBuf, PrefEpoch, Probe, Oplock, Vec<(String, SlotState)>) {
    let root = temp.join("profile");
    let epoch = stage_rotation(&root);
    let mut p = Probe::spawn(name, "rotation_stall", &root, &[], Duration::from_secs(120));
    p.expect("locked", Duration::from_secs(20));
    assert!(matches!(probe_lock(&root), LockProbe::Held));
    p.expect("a_written", Duration::from_secs(15));
    let baseline = logs_snapshot(&root);
    p.obs(format!("logs baseline: {}", describe(&baseline)));

    let oplock = Oplock::take(&slot(&root, 1));
    p.obs("batch oplock granted on runner.1");
    p.send("stall");
    p.expect("b_emitted", Duration::from_secs(5));
    let broke = oplock.break_requested(Duration::from_secs(10));
    p.obs(format!(
        "oplock break requested by writer rotation open: {broke}"
    ));
    assert!(broke, "writer rotation never opened runner.1");
    thread::sleep(Duration::from_millis(500));
    let off = off_attempt(&root, epoch, epoch.updated_utc_secs + 1);
    p.obs(format!("Off attempt during stall: {off:?}"));
    assert!(
        matches!(off, ExclusiveUpdateResult::SharingExhausted),
        "Off confirmed while open pending"
    );
    assert!(
        matches!(probe_lock(&root), LockProbe::Held),
        "lock free while open pending"
    );
    p.obs("owner.lock held during stall");
    assert_eq!(oplock.size(), 0, "runner.1 written during stall");
    assert_eq!(
        baseline_without(&baseline, 1),
        logs_snapshot_except(&root, 1),
        "slot changed during stall"
    );
    (root, epoch, p, oplock, baseline)
}

/// T2 (A1): NTFS batch oplock stalls the rotation `CreateFileW` under the gate.
#[test]
#[ignore = "focused Windows reproduction (A1); run alone with --ignored --nocapture"]
fn t2_oplock_rotation_stall_cancel() {
    let temp = TempDir::new().unwrap();
    raw_open_cancel(temp.path());

    let (root, epoch, mut p, mut oplock, baseline) = rotation_stall("T2", temp.path());
    let baseline = baseline_without(&baseline, 1);
    p.send("shutdown");
    let returned = p.try_expect("shutdown_returned", Duration::from_secs(15));
    p.obs(format!("shutdown with oplock still held: {returned:?}"));
    let contradiction = returned.is_none();
    if contradiction {
        p.obs("CONTRADICTION: cancel loop did not end the oplock-blocked open within 15 s");
    } else {
        assert!(matches!(probe_lock(&root), LockProbe::Held));
        p.obs("owner.lock still held after join, before release");
    }
    assert_eq!(oplock.size(), 0, "runner.1 written before oplock release");
    oplock.release();
    p.obs("oplock released (break acknowledged by close)");
    if contradiction {
        let late = p.try_expect("shutdown_returned", Duration::from_secs(15));
        p.obs(format!("shutdown after oplock release: {late:?}"));
    }
    thread::sleep(Duration::from_secs(2));
    let after_release = logs_snapshot(&root);
    p.obs(format!(
        "logs 2 s after oplock release: {}",
        describe(&after_release)
    ));
    p.send("release");
    p.expect("released", Duration::from_secs(10));
    let status = p.wait_exit(Duration::from_secs(20)).expect("child exit");
    p.obs(format!("child exit: {status:?}"));

    let full = logs_snapshot(&root);
    assert_eq!(
        full, after_release,
        "log bytes changed between oplock release and exit"
    );
    assert_eq!(
        baseline,
        logs_snapshot_except(&root, 1),
        "slot other than runner.1 changed"
    );
    let slot1 = full.iter().find(|(n, _)| n == "runner.1.jsonl").unwrap();
    p.obs(format!("runner.1 after everything: {:?}B", slot1.1.len));
    let _lock = assert_stable_while_locked(&p, &root, &full, Duration::from_secs(2));
    let off = off_attempt(&root, epoch, epoch.updated_utc_secs + 2);
    p.obs(format!("Off after release: {off:?}"));
    assert!(matches!(off, ExclusiveUpdateResult::Confirmed(_)));
    assert!(!contradiction, "A1 falsified: see OBS lines");
    assert_eq!(
        slot1.1.len,
        Some(0),
        "cancelled rotation still wrote runner.1"
    );
}

/// T2b (A2): terminate the child during the T2 stall.
#[test]
#[ignore = "focused Windows reproduction (A2); run alone with --ignored --nocapture"]
fn t2b_terminate_during_oplock_stall() {
    let temp = TempDir::new().unwrap();
    let (root, epoch, p, mut oplock, baseline) = rotation_stall("T2b", temp.path());
    let baseline = baseline_without(&baseline, 1);
    let killed_at = Instant::now();
    p.terminate();
    let status = p.wait_exit(Duration::from_secs(20));
    p.obs(format!(
        "exit with oplock still held: {status:?} after {} ms",
        killed_at.elapsed().as_millis()
    ));
    let lock_before_release = probe_lock(&root);
    let acquired_early = matches!(lock_before_release, LockProbe::Acquired(_));
    p.obs(format!(
        "owner.lock acquirable before oplock release: {acquired_early}"
    ));
    drop(lock_before_release);
    let size_before = oplock.size();
    oplock.release();
    p.obs(format!(
        "oplock released; runner.1 size before release={size_before}"
    ));
    if status.is_none() {
        let late = p.wait_exit(Duration::from_secs(20));
        p.obs(format!("exit after oplock release: {late:?}"));
    }
    let at_release = logs_snapshot(&root);
    thread::sleep(Duration::from_secs(2));
    let after = logs_snapshot(&root);
    p.obs(format!(
        "logs at release: {}; 2 s later: {}",
        describe(&at_release),
        describe(&after)
    ));
    assert_eq!(
        at_release, after,
        "log bytes changed after termination and oplock release"
    );
    assert_eq!(
        baseline,
        logs_snapshot_except(&root, 1),
        "slot other than runner.1 changed"
    );
    let _lock = assert_stable_while_locked(&p, &root, &after, Duration::from_secs(2));
    let off = off_attempt(&root, epoch, epoch.updated_utc_secs + 2);
    p.obs(format!("Off after termination: {off:?}"));
    assert!(matches!(off, ExclusiveUpdateResult::Confirmed(_)));
    assert!(
        status.is_some(),
        "terminated child did not exit while the oplock was held"
    );
    let slot1 = after.iter().find(|(n, _)| n == "runner.1.jsonl").unwrap();
    assert_eq!(slot1.1.len, Some(0), "runner.1 written after termination");
}
