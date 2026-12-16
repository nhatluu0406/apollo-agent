//! Windows process-tree supervision for service-owned CLI adapters (X1.2).
//!
//! Every child starts suspended, joins a Job Object with kill-on-close and no breakaway, and
//! only then runs. Its descendants inherit the job, so Stop, timeout and abrupt service
//! termination (the kernel closes the last job handle) tear down the whole tree.

use std::io::{self, Read, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(20);
const TEARDOWN_DEADLINE: Duration = Duration::from_secs(5);
const REAP_DEADLINE: Duration = Duration::from_secs(1);
const MAX_STDERR_BYTES: usize = 64 * 1024;

/// Why a supervised child stopped being waited on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    Exited(Option<i32>),
    TimedOut,
    Cancelled,
    OutputOverflow,
}

pub struct Captured {
    pub ended: Ended,
    pub stdout: Vec<u8>,
    /// Bounded and never logged; adapters may only classify it.
    pub stderr: Vec<u8>,
    /// The job reported zero live processes after teardown.
    pub tree_cleared: bool,
}

pub struct RunSpec<'a> {
    pub stdin: Option<&'a [u8]>,
    pub timeout: Duration,
    pub max_stdout: usize,
    /// Runs after the job is terminated and before absence is checked. It can only observe or
    /// perturb the real job; termination and the absence proof always run.
    pub after_terminate: Option<&'a dyn Fn()>,
}

/// State of a named per-run job as seen by a later service instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NamedJob {
    /// No such job object exists, so no process can belong to it.
    Absent,
    Present {
        active_processes: u32,
    },
    /// The job could not be inspected; absence is not proven.
    Unknown,
}

/// Kernel object name of the per-run job for `run_id`.
pub fn run_job_name(run_id: uuid::Uuid) -> String {
    format!("Local\\apollo-exec-{run_id}")
}

/// Runs `cmd` inside `job` with piped, bounded output and tears down the whole job tree on
/// exit, cancellation, timeout or output overflow.
pub fn run_in_job(
    job: &JobTree,
    mut cmd: Command,
    spec: RunSpec<'_>,
    cancel: &dyn Fn() -> bool,
    on_spawn: &mut dyn FnMut(u32),
) -> io::Result<Captured> {
    cmd.stdin(if spec.stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    let mut child = job.spawn(&mut cmd)?;
    on_spawn(child.id());

    let stdin_thread = match (child.stdin.take(), spec.stdin) {
        (Some(mut pipe), Some(bytes)) => {
            let bytes = bytes.to_vec();
            Some(std::thread::spawn(move || {
                let _ = pipe.write_all(&bytes);
            }))
        }
        _ => None,
    };
    let overflow = Arc::new(AtomicBool::new(false));
    let stdout_thread = child.stdout.take().map(|pipe| {
        let overflow = Arc::clone(&overflow);
        let max = spec.max_stdout;
        std::thread::spawn(move || read_bounded(pipe, max, &overflow))
    });
    let stderr_thread = child.stderr.take().map(|pipe| {
        std::thread::spawn(move || read_bounded(pipe, MAX_STDERR_BYTES, &AtomicBool::new(false)))
    });

    let started = Instant::now();
    let ended = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ended::Exited(status.code()),
            Ok(None) => {}
            Err(_) => break Ended::Exited(None),
        }
        if cancel() {
            break Ended::Cancelled;
        }
        if started.elapsed() >= spec.timeout {
            break Ended::TimedOut;
        }
        if overflow.load(Ordering::SeqCst) {
            break Ended::OutputOverflow;
        }
        std::thread::sleep(POLL);
    };

    job.terminate();
    if let Some(after_terminate) = spec.after_terminate {
        after_terminate();
    }
    let tree_cleared = job.wait_empty(TEARDOWN_DEADLINE) && reap_bounded(&mut child);
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    // A surviving process may still hold a pipe; never block on its readers.
    if tree_cleared {
        if let Some(thread) = stdin_thread {
            let _ = thread.join();
        }
        if let Some(thread) = stdout_thread {
            stdout = thread.join().unwrap_or_default();
        }
        if let Some(thread) = stderr_thread {
            stderr = thread.join().unwrap_or_default();
        }
    }
    // A fast exit can race the poll above; the reader's flag is final only after the join.
    let ended = match ended {
        Ended::Exited(_) if overflow.load(Ordering::SeqCst) => Ended::OutputOverflow,
        other => other,
    };
    Ok(Captured {
        ended,
        stdout,
        stderr,
        tree_cleared,
    })
}

/// Reaps the direct child without blocking past `REAP_DEADLINE`; `false` means it may live.
fn reap_bounded(child: &mut std::process::Child) -> bool {
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) if started.elapsed() < REAP_DEADLINE => std::thread::sleep(POLL),
            _ => return false,
        }
    }
}

fn read_bounded(mut pipe: impl Read, max: usize, overflow: &AtomicBool) -> Vec<u8> {
    let mut kept = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        match pipe.read(&mut buf) {
            Ok(0) | Err(_) => break,
            // Keep draining after overflow so the child never blocks, but keep only the prefix.
            Ok(n) => {
                if !overflow.load(Ordering::SeqCst) && kept.len() + n <= max {
                    kept.extend_from_slice(&buf[..n]);
                } else {
                    overflow.store(true, Ordering::SeqCst);
                }
            }
        }
    }
    kept
}

#[cfg(windows)]
pub use windows_impl::{named_job_state, tree_kill_supported, JobTree};

#[cfg(windows)]
mod windows_impl {
    use std::ffi::c_void;
    use std::io;
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command};
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, HANDLE,
        INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicAccountingInformation,
        JobObjectExtendedLimitInformation, OpenJobObjectW, QueryInformationJobObject,
        SetInformationJobObject, TerminateJobObject, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
        JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK,
    };
    use windows_sys::Win32::System::Threading::{
        OpenThread, ResumeThread, CREATE_NO_WINDOW, CREATE_SUSPENDED, THREAD_SUSPEND_RESUME,
    };

    use super::NamedJob;

    const JOB_OBJECT_QUERY: u32 = 0x0004;

    /// Owned Job Object handle. Dropping it closes the handle, which kills any remaining
    /// member process (kill-on-close).
    pub struct JobTree {
        handle: HANDLE,
    }

    // SAFETY: a job handle is a process-wide kernel handle usable from any thread.
    unsafe impl Send for JobTree {}
    unsafe impl Sync for JobTree {}

    fn wide(name: &str) -> Vec<u16> {
        name.encode_utf16().chain(std::iter::once(0)).collect()
    }

    impl JobTree {
        /// Creates a kill-on-close job without breakaway. A named job must not already exist.
        pub fn create(name: Option<&str>) -> io::Result<Self> {
            let wide_name = name.map(wide);
            let name_ptr = wide_name.as_ref().map_or(std::ptr::null(), |w| w.as_ptr());
            // SAFETY: null security attributes and a NUL-terminated (or null) name.
            let handle = unsafe { CreateJobObjectW(std::ptr::null(), name_ptr) };
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: reads the calling thread's last error right after the call above.
            let existed = name.is_some() && unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
            let job = Self { handle };
            if existed {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "per-run job already exists",
                ));
            }
            // SAFETY: plain-old-data structure; zero is a valid initial value.
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            info.BasicLimitInformation.LimitFlags =
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
            // SAFETY: `info` outlives the call and the size matches the information class.
            let ok = unsafe {
                SetInformationJobObject(
                    job.handle,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const c_void,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(job)
        }

        pub fn limit_flags(&self) -> io::Result<u32> {
            // SAFETY: plain-old-data out-buffer of the queried class's exact size.
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            let ok = unsafe {
                QueryInformationJobObject(
                    self.handle,
                    JobObjectExtendedLimitInformation,
                    &mut info as *mut _ as *mut c_void,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(info.BasicLimitInformation.LimitFlags)
        }

        /// Spawns `cmd` suspended, assigns it to the job, then resumes it. The child runs no
        /// code outside the job; on any failure it is terminated before returning.
        pub fn spawn(&self, cmd: &mut Command) -> io::Result<Child> {
            cmd.creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW);
            let mut child = cmd.spawn()?;
            // SAFETY: both handles are valid for the duration of the call.
            let assigned =
                unsafe { AssignProcessToJobObject(self.handle, child.as_raw_handle() as HANDLE) }
                    != 0;
            if !assigned {
                let err = io::Error::last_os_error();
                let _ = child.kill();
                let _ = child.wait();
                return Err(err);
            }
            if let Err(err) = resume_threads(child.id()) {
                self.terminate();
                let _ = child.wait();
                return Err(err);
            }
            Ok(child)
        }

        pub fn terminate(&self) {
            // SAFETY: valid job handle.
            unsafe {
                TerminateJobObject(self.handle, 1);
            }
        }

        pub fn active_processes(&self) -> io::Result<u32> {
            active_processes(self.handle)
        }

        /// Terminates every member and waits until the job reports zero live processes.
        pub fn terminate_and_wait(&self, deadline: Duration) -> bool {
            self.terminate();
            self.wait_empty(deadline)
        }

        /// Waits until the job reports zero live processes; `false` if unproven by `deadline`.
        pub fn wait_empty(&self, deadline: Duration) -> bool {
            let started = Instant::now();
            loop {
                match self.active_processes() {
                    Ok(0) => return true,
                    Ok(_) if started.elapsed() < deadline => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    _ => return false,
                }
            }
        }
    }

    impl Drop for JobTree {
        fn drop(&mut self) {
            // SAFETY: the handle is owned and closed exactly once.
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }

    fn active_processes(handle: HANDLE) -> io::Result<u32> {
        // SAFETY: plain-old-data out-buffer of the queried class's exact size.
        let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { std::mem::zeroed() };
        let ok = unsafe {
            QueryInformationJobObject(
                handle,
                JobObjectBasicAccountingInformation,
                &mut info as *mut _ as *mut c_void,
                std::mem::size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(info.ActiveProcesses)
    }

    fn resume_threads(pid: u32) -> io::Result<()> {
        // SAFETY: snapshot handle is checked and closed below.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: plain-old-data entry with its size field set as the API requires.
        let mut entry: THREADENTRY32 = unsafe { std::mem::zeroed() };
        entry.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
        let mut resumed = 0usize;
        let mut more = unsafe { Thread32First(snapshot, &mut entry) } != 0;
        while more {
            if entry.th32OwnerProcessID == pid {
                // SAFETY: thread handle is checked and closed right after use.
                let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
                if !thread.is_null() {
                    if unsafe { ResumeThread(thread) } != u32::MAX {
                        resumed += 1;
                    }
                    unsafe { CloseHandle(thread) };
                }
            }
            more = unsafe { Thread32Next(snapshot, &mut entry) } != 0;
        }
        unsafe { CloseHandle(snapshot) };
        if resumed == 0 {
            return Err(io::Error::other("suspended child thread not found"));
        }
        Ok(())
    }

    /// Inspects a per-run job left by an earlier service instance without modifying it.
    pub fn named_job_state(name: &str) -> NamedJob {
        let wide_name = wide(name);
        // SAFETY: NUL-terminated name; the handle is closed below.
        let handle = unsafe { OpenJobObjectW(JOB_OBJECT_QUERY, 0, wide_name.as_ptr()) };
        if handle.is_null() {
            // SAFETY: reads the calling thread's last error right after the call above.
            return if unsafe { GetLastError() } == ERROR_FILE_NOT_FOUND {
                NamedJob::Absent
            } else {
                NamedJob::Unknown
            };
        }
        let state = match active_processes(handle) {
            Ok(active_processes) => NamedJob::Present { active_processes },
            Err(_) => NamedJob::Unknown,
        };
        // SAFETY: handle opened above.
        unsafe { CloseHandle(handle) };
        state
    }

    /// Service-owned self-test: a kill-on-close job without breakaway can be created here.
    pub fn tree_kill_supported() -> bool {
        JobTree::create(None)
            .and_then(|job| job.limit_flags())
            .map(|flags| {
                flags & JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE != 0
                    && flags
                        & (JOB_OBJECT_LIMIT_BREAKAWAY_OK | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK)
                        == 0
            })
            .unwrap_or(false)
    }
}

#[cfg(not(windows))]
pub use fallback::{named_job_state, tree_kill_supported, JobTree};

#[cfg(not(windows))]
mod fallback {
    use std::io;
    use std::process::{Child, Command};
    use std::time::Duration;

    use super::NamedJob;

    /// Whole-tree supervision is only qualified on Windows; every operation fails closed.
    pub struct JobTree;

    impl JobTree {
        pub fn create(_name: Option<&str>) -> io::Result<Self> {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "process-tree supervision requires Windows",
            ))
        }
        pub fn spawn(&self, _cmd: &mut Command) -> io::Result<Child> {
            Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported"))
        }
        pub fn terminate(&self) {}
        pub fn active_processes(&self) -> io::Result<u32> {
            Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported"))
        }
        pub fn terminate_and_wait(&self, _deadline: Duration) -> bool {
            false
        }
        pub fn wait_empty(&self, _deadline: Duration) -> bool {
            false
        }
    }

    pub fn named_job_state(_name: &str) -> NamedJob {
        NamedJob::Unknown
    }

    pub fn tree_kill_supported() -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Chunks(Vec<Vec<u8>>);

    impl Read for Chunks {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.0.is_empty() {
                return Ok(0);
            }
            let chunk = self.0.remove(0);
            buf[..chunk.len()].copy_from_slice(&chunk);
            Ok(chunk.len())
        }
    }

    #[test]
    fn overflow_keeps_only_the_contiguous_prefix() {
        let flag = AtomicBool::new(false);
        let pipe = Chunks(vec![vec![b'a'; 6], vec![b'b'; 6], vec![b'c'; 2]]);
        assert_eq!(read_bounded(pipe, 10, &flag), vec![b'a'; 6]);
        assert!(flag.load(Ordering::SeqCst));
    }

    #[cfg(windows)]
    #[test]
    fn fast_exit_after_overflow_is_reported_as_overflow() {
        let job = JobTree::create(None).expect("job");
        let system_root = std::env::var_os("SystemRoot").expect("SystemRoot");
        let mut cmd = Command::new(std::path::Path::new(&system_root).join(r"System32\cmd.exe"));
        cmd.args(["/d", "/c", "echo 0123456789012345678901234567890123456789"]);
        let captured = run_in_job(
            &job,
            cmd,
            RunSpec {
                stdin: None,
                timeout: Duration::from_secs(10),
                max_stdout: 8,
                after_terminate: None,
            },
            &|| false,
            &mut |_| {},
        )
        .expect("run");
        assert_eq!(captured.ended, Ended::OutputOverflow);
        assert!(captured.stdout.len() <= 8);
        assert!(captured.tree_cleared);
    }
}
