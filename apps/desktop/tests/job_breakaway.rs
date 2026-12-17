#![cfg(windows)]

//! V7 launcher portion — runner survives job close with BREAKAWAY_OK; warning without it.

mod common;

use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr;
use std::time::Duration;

use apollo_client::connect::ApiClient;
use apollo_client::profile;
use apollo_desktop::{launch, AttachState, LaunchOptions};
use common::{shutdown_root, stage_portable_bundle, wait_for_discovery};
use tempfile::TempDir;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, GetCurrentProcess, GetExitCodeProcess, ResumeThread, WaitForSingleObject,
    CREATE_NO_WINDOW, CREATE_SUSPENDED, PROCESS_INFORMATION, STARTUPINFOW,
};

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

struct SuspendedChild {
    process: HANDLE,
    thread: HANDLE,
    pid: u32,
}

impl SuspendedChild {
    fn spawn_desktop(desktop: &Path, cwd: &Path, result_path: &Path) -> Self {
        let mut app: Vec<u16> = desktop.as_os_str().encode_wide().chain([0]).collect();
        let mut cmd: Vec<u16> = format!("\"{}\"", desktop.display())
            .encode_utf16()
            .chain([0])
            .collect();
        let mut cwd_wide: Vec<u16> = cwd.as_os_str().encode_wide().chain([0]).collect();
        let mut si: STARTUPINFOW = unsafe { std::mem::zeroed() };
        si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };

        // Pass result path via environment block would require building env; use
        // SetEnvironmentVariable before CreateProcess so the child inherits it.
        std::env::set_var("APOLLO_DESKTOP_RESULT_PATH", result_path);

        let ok = unsafe {
            CreateProcessW(
                app.as_mut_ptr(),
                cmd.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                0,
                CREATE_SUSPENDED | CREATE_NO_WINDOW,
                ptr::null(),
                cwd_wide.as_mut_ptr(),
                &si,
                &mut pi,
            )
        };
        assert_ne!(ok, 0, "CreateProcessW desktop");
        Self {
            process: pi.hProcess,
            thread: pi.hThread,
            pid: pi.dwProcessId,
        }
    }

    fn resume_and_wait(self, timeout: Duration) -> u32 {
        unsafe {
            assert_ne!(ResumeThread(self.thread), u32::MAX);
            let ms = timeout.as_millis().min(u128::from(u32::MAX - 1)) as u32;
            let wait = WaitForSingleObject(self.process, ms);
            assert_eq!(
                wait, WAIT_OBJECT_0,
                "desktop did not exit in time (pid {})",
                self.pid
            );
            let mut code = 0u32;
            GetExitCodeProcess(self.process, &mut code);
            CloseHandle(self.thread);
            CloseHandle(self.process);
            code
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
    let result_path = dir.path().join("desktop-out.json");

    let job = Job::create(true, true);
    let child = SuspendedChild::spawn_desktop(&desktop, &cwd, &result_path);
    job.assign_handle(child.process);
    let code = child.resume_and_wait(Duration::from_secs(60));
    let stdout = fs::read_to_string(&result_path).unwrap_or_default();
    assert_eq!(code, 0, "desktop result={stdout}");
    let view: serde_json::Value = serde_json::from_str(stdout.trim()).expect("view");
    assert_eq!(view["state"], "attached");

    wait_for_discovery(&root, Duration::from_secs(5));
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
    std::env::remove_var("APOLLO_DESKTOP_RESULT_PATH");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v7_runner_job_bound_warning_without_breakaway_ok() {
    let dir = TempDir::new().unwrap();
    let bundle = dir.path().join("bundle");
    stage_portable_bundle(&bundle);
    let root = bundle.join("data");

    // Keep the test process in a non-kill job that denies breakaway.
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
    use windows_sys::Win32::System::Threading::{
        OpenProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION,
    };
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
