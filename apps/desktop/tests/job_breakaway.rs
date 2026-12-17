#![cfg(windows)]

//! V7 launcher portion — runner survives job close with BREAKAWAY_OK; warning without it.

mod common;

use std::fs;
use std::io::Read;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::FromRawHandle;
use std::path::PathBuf;
use std::ptr;
use std::time::Duration;

use apollo_client::connect::ApiClient;
use apollo_client::profile;
use apollo_desktop::{launch, AttachState, LaunchOptions};
use common::{shutdown_root, stage_portable_bundle, wait_for_discovery};
use tempfile::TempDir;
use windows_sys::Win32::Foundation::{
    CloseHandle, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CreateProcessW, GetCurrentProcess, GetExitCodeProcess, ResumeThread, WaitForSingleObject,
    CREATE_NO_WINDOW, CREATE_SUSPENDED, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOW,
};
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

struct Job(HANDLE);

impl Job {
    fn create(breakaway_ok: bool, kill_on_close: bool) -> Self {
        unsafe {
            let handle = CreateJobObjectW(ptr::null(), ptr::null());
            assert!(!handle.is_null(), "CreateJobObjectW");
            let mut flags = 0u32;
            if kill_on_close {
                flags |= JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            }
            if breakaway_ok {
                flags |= JOB_OBJECT_LIMIT_BREAKAWAY_OK;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = flags;
            let ok = SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                &mut info as *mut _ as *mut _,
                std::mem::size_of_val(&info) as u32,
            );
            assert_ne!(ok, 0, "SetInformationJobObject");
            Self(handle)
        }
    }

    fn try_assign_current(&self) -> bool {
        unsafe { AssignProcessToJobObject(self.0, GetCurrentProcess()) != 0 }
    }

    fn assign_handle(&self, process: HANDLE) {
        unsafe {
            let ok = AssignProcessToJobObject(self.0, process);
            assert_ne!(ok, 0, "AssignProcessToJobObject");
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

struct SuspendedDesktop {
    process: HANDLE,
    thread: HANDLE,
    stdout_read: HANDLE,
}

impl SuspendedDesktop {
    fn spawn(desktop: &std::path::Path, cwd: &std::path::Path) -> Self {
        unsafe {
            let mut read = INVALID_HANDLE_VALUE;
            let mut write = INVALID_HANDLE_VALUE;
            assert_ne!(CreatePipe(&mut read, &mut write, ptr::null(), 0), 0);
            let mut si: STARTUPINFOW = std::mem::zeroed();
            si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
            si.dwFlags = STARTF_USESTDHANDLES;
            si.hStdInput = INVALID_HANDLE_VALUE;
            si.hStdOutput = write;
            si.hStdError = write;

            let mut app: Vec<u16> = desktop.as_os_str().encode_wide().chain([0]).collect();
            let mut cmd: Vec<u16> = format!("\"{}\"", desktop.display())
                .encode_utf16()
                .chain([0])
                .collect();
            let mut cwd_wide: Vec<u16> = cwd.as_os_str().encode_wide().chain([0]).collect();
            let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
            let ok = CreateProcessW(
                app.as_mut_ptr(),
                cmd.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                1,
                CREATE_SUSPENDED | CREATE_NO_WINDOW,
                ptr::null(),
                cwd_wide.as_mut_ptr(),
                &si,
                &mut pi,
            );
            CloseHandle(write);
            assert_ne!(ok, 0, "CreateProcessW desktop");
            Self {
                process: pi.hProcess,
                thread: pi.hThread,
                stdout_read: read,
            }
        }
    }

    fn resume_wait_stdout(self, job: &Job, timeout: Duration) -> (u32, String) {
        unsafe {
            job.assign_handle(self.process);
            assert_ne!(ResumeThread(self.thread), u32::MAX);
            let ms = timeout.as_millis().min(u128::from(u32::MAX - 1)) as u32;
            let wait = WaitForSingleObject(self.process, ms);
            assert_eq!(wait, WAIT_OBJECT_0, "desktop did not exit in time");

            let mut output = Vec::new();
            let mut reader = std::fs::File::from_raw_handle(self.stdout_read);
            let _ = reader.read_to_end(&mut output);
            std::mem::forget(reader);
            CloseHandle(self.thread);

            let mut code = 0u32;
            GetExitCodeProcess(self.process, &mut code);
            CloseHandle(self.process);
            (code, String::from_utf8_lossy(&output).into_owned())
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v7_runner_survives_launcher_exit_with_breakaway_ok() {
    let dir = TempDir::new().unwrap();
    let bundle = dir.path().join("bundle");
    stage_portable_bundle(&bundle);
    let root = bundle.join("data");
    let desktop = bundle.join("apollo-desktop.exe");
    let cwd = dir.path().join("cwd");
    fs::create_dir_all(&cwd).unwrap();

    let job = Job::create(true, true);
    let child = SuspendedDesktop::spawn(&desktop, &cwd);
    let (code, _stdout) = child.resume_wait_stdout(&job, Duration::from_secs(90));
    assert_eq!(code, 0, "desktop exit code");

    wait_for_discovery(&root, Duration::from_secs(30));
    let runner_pid = profile::read_discovery(&root).expect("discovery").pid;

    drop(job);
    std::thread::sleep(Duration::from_millis(400));
    assert!(
        process_alive(runner_pid),
        "runner pid {runner_pid} should survive job close"
    );
    let client = ApiClient::connect(&root)
        .await
        .expect("status after job close");
    client.status().await.expect("runner still serves");
    shutdown_root(&root).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v7_runner_job_bound_warning_without_breakaway_ok() {
    let dir = TempDir::new().unwrap();
    let bundle = dir.path().join("bundle");
    stage_portable_bundle(&bundle);
    let root = bundle.join("data");

    let job = Job::create(false, false);
    if !job.try_assign_current() {
        eprintln!("skip: current process already belongs to a job");
        return;
    }

    let result = launch(LaunchOptions {
        data_dir: None,
        launcher_exe: Some(bundle.join("apollo-desktop.exe")),
        skip_webview2_check: false,
    })
    .await
    .expect("launch");
    assert_eq!(result.observation.state, AttachState::Attached);
    assert!(
        result.warnings.contains(&"runner_job_bound"),
        "expected runner_job_bound, got {:?}",
        result.warnings
    );
    let _ = result.detach_runner();
    shutdown_root(&root).await;
    drop(job);
}

fn process_alive(pid: u32) -> bool {
    const SYNCHRONIZE: u32 = 0x0010_0000;
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE, 0, pid);
        if handle.is_null() {
            return false;
        }
        let wait = WaitForSingleObject(handle, 0);
        CloseHandle(handle);
        wait == WAIT_TIMEOUT
    }
}

#[allow(dead_code)]
fn _keep(p: PathBuf) -> PathBuf {
    p
}
