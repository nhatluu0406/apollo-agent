//! Drives the real `apollo-desktop.exe` window from outside the process.

use std::ffi::OsString;
use std::io::{BufRead, BufReader};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

use serde_json::Value;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, Thread32First, Thread32Next,
    PROCESSENTRY32W, TH32CS_SNAPPROCESS, TH32CS_SNAPTHREAD, THREADENTRY32,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, OpenThread, QueryFullProcessImageNameW, ResumeThread, TerminateProcess,
    WaitForSingleObject, CREATE_SUSPENDED, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    PROCESS_TERMINATE, THREAD_SUSPEND_RESUME,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GetClassNameW, GetDlgCtrlID, GetWindowThreadProcessId, IsWindow,
    IsWindowVisible, PostMessageW, SendMessageW, BM_CLICK, IDCANCEL, IDOK, WM_CLOSE, WM_SETTEXT,
};

const START_TIMEOUT: Duration = Duration::from_secs(60);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(20);
/// Window class of every native dialog, including task dialogs.
pub const DIALOG_CLASS: &str = "#32770";

/// Empty message window of Tauri's event loop. It carries the visible flag but shows nothing.
const EVENT_TARGET_CLASS: &str = "Tao Thread Event Target";

/// Job that ends its processes when closed, also when the test process dies.
pub struct Job(HANDLE);

impl Job {
    pub fn kill_on_close(breakaway_ok: bool) -> Self {
        unsafe {
            let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            assert!(!handle.is_null(), "CreateJobObjectW");
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if breakaway_ok {
                info.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_BREAKAWAY_OK;
            }
            let ok = SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const _,
                std::mem::size_of_val(&info) as u32,
            );
            assert_ne!(ok, 0, "SetInformationJobObject");
            Self(handle)
        }
    }

    pub fn assign(&self, child: &mut Child) {
        let process = child.as_raw_handle() as HANDLE;
        if unsafe { AssignProcessToJobObject(self.0, process) } == 0 {
            let _ = child.kill();
            panic!("AssignProcessToJobObject");
        }
    }
}

/// Keep inherited WebView2 settings of the test host away from the started process.
pub fn clear_webview2_settings(command: &mut Command) {
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("WEBVIEW2_") {
            command.env_remove(name);
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

/// A running Desktop with its own job. Dropping it ends the Desktop and its WebView2 children.
pub struct Desktop {
    child: Child,
    records: Receiver<Value>,
    pub job: Option<Job>,
}

impl Desktop {
    pub fn start(bundle: &Path, cwd: &Path) -> Self {
        Self::start_with(bundle, cwd, Job::kill_on_close(true), |_| {})
    }

    pub fn start_with(
        bundle: &Path,
        cwd: &Path,
        job: Job,
        configure: impl FnOnce(&mut Command),
    ) -> Self {
        let mut command = Command::new(bundle.join("apollo-desktop.exe"));
        clear_webview2_settings(&mut command);
        command
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_SUSPENDED);
        configure(&mut command);
        let mut child = command.spawn().expect("spawn apollo-desktop");
        // Assign before the first instruction runs, so no child can start outside the job.
        job.assign(&mut child);
        resume(child.id());
        let stdout = child.stdout.take().expect("stdout");
        let (sender, records) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let record = serde_json::from_str(&line)
                    .unwrap_or_else(|_| serde_json::json!({ "invalid": line }));
                if sender.send(record).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            records,
            job: Some(job),
        }
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Executable names of the direct child processes: the runner and the WebView2 browser.
    pub fn children(&self) -> Vec<String> {
        let mut names = Vec::new();
        for_each_process(|entry| {
            if entry.th32ParentProcessID == self.pid() {
                let len = entry.szExeFile.iter().position(|c| *c == 0).unwrap();
                names.push(String::from_utf16_lossy(&entry.szExeFile[..len]));
            }
        });
        names
    }

    /// The single startup record: window ready or a typed error.
    pub fn record(&self) -> Value {
        self.records
            .recv_timeout(START_TIMEOUT)
            .expect("apollo-desktop startup record")
    }

    pub fn ready(&self) -> Value {
        let record = self.record();
        assert_eq!(record["window"], "ready", "{record}");
        assert_eq!(record["attach"]["state"], "attached", "{record}");
        assert_ne!(self.wait_for_window().class, DIALOG_CLASS);
        record
    }

    /// The typed error code, once its dialog is the only visible window.
    pub fn refused(&self) -> String {
        let record = self.record();
        let code = record["error"]["code"]
            .as_str()
            .unwrap_or_else(|| panic!("expected a typed error, got {record}"))
            .to_string();
        assert_eq!(self.wait_for_window().class, DIALOG_CLASS);
        assert_eq!(self.visible_windows().len(), 1, "no competing window");
        code
    }

    pub fn visible_windows(&self) -> Vec<Window> {
        visible_windows(self.pid())
    }

    /// Press a button of the visible task dialog, as `TDM_CLICK_BUTTON` does for a mouse click.
    pub fn press_dialog_button(&self, id: usize) {
        const TDM_CLICK_BUTTON: u32 = 1126;
        let window = self.wait_for_window();
        assert_eq!(window.class, DIALOG_CLASS);
        let posted = unsafe { PostMessageW(window.handle as HWND, TDM_CLICK_BUTTON, id, 0) };
        assert_ne!(posted, 0, "post TDM_CLICK_BUTTON");
    }

    fn wait_for_window(&self) -> Window {
        let deadline = Instant::now() + CLOSE_TIMEOUT;
        loop {
            if let Some(window) = self.visible_windows().into_iter().next() {
                return window;
            }
            assert!(Instant::now() < deadline, "no visible window");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Close the visible window as the owner would and return the process exit code.
    pub fn close(&mut self) -> i32 {
        let window = self.wait_for_window();
        assert_ne!(
            unsafe { PostMessageW(window.handle as HWND, WM_CLOSE, 0, 0) },
            0,
            "post WM_CLOSE"
        );
        let deadline = Instant::now() + CLOSE_TIMEOUT;
        loop {
            if let Some(status) = self.child.try_wait().expect("desktop status") {
                return status.code().expect("desktop exit code");
            }
            assert!(
                Instant::now() < deadline,
                "desktop did not exit after WM_CLOSE"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        drop(self.job.take());
    }
}

#[derive(Debug)]
pub struct Window {
    handle: isize,
    pub class: String,
}

fn visible_windows(pid: u32) -> Vec<Window> {
    let mut search = (pid, Vec::new());
    unsafe { EnumWindows(Some(collect_window), &mut search as *mut _ as LPARAM) };
    search.1
}

/// Native dialogs that this process shows now.
pub fn own_dialogs() -> Vec<Window> {
    let mut windows = visible_windows(std::process::id());
    windows.retain(|window| window.class == DIALOG_CLASS);
    windows
}

/// The file or folder dialog of this process, operated through its own controls.
pub struct FileDialog(HWND);

impl FileDialog {
    /// Name field of the file dialog and of the folder dialog.
    const NAME_FIELDS: [i32; 2] = [0x47C, 0x480];

    pub fn wait() -> Self {
        let deadline = Instant::now() + CLOSE_TIMEOUT;
        loop {
            if let Some(window) = own_dialogs().first() {
                let dialog = Self(window.handle as HWND);
                if dialog.control("Edit", &Self::NAME_FIELDS).is_some() {
                    return dialog;
                }
            }
            assert!(Instant::now() < deadline, "no file dialog");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    pub fn cancel(self) {
        self.press(IDCANCEL, None);
    }

    /// Type `names` as the owner would and confirm.
    pub fn choose(self, names: &str) {
        self.press(IDOK, Some(names));
    }

    /// The dialog ignores input while it still loads, so repeat until it closes.
    fn press(self, button: i32, names: Option<&str>) {
        let deadline = Instant::now() + CLOSE_TIMEOUT;
        while unsafe { IsWindow(self.0) } != 0 {
            assert!(Instant::now() < deadline, "the file dialog did not close");
            if let Some(names) = names {
                let text: Vec<u16> = names.encode_utf16().chain([0]).collect();
                if let Some(field) = self.control("Edit", &Self::NAME_FIELDS) {
                    unsafe { SendMessageW(field, WM_SETTEXT, 0, text.as_ptr() as LPARAM) };
                }
            }
            if let Some(button) = self.control("Button", &[button]) {
                unsafe { PostMessageW(button, BM_CLICK, 0, 0) };
            }
            std::thread::sleep(Duration::from_millis(400));
        }
    }

    fn control(&self, class: &str, ids: &[i32]) -> Option<HWND> {
        let mut found: Vec<HWND> = Vec::new();
        unsafe { EnumChildWindows(self.0, Some(collect_child), &mut found as *mut _ as LPARAM) };
        found.into_iter().find(|child| unsafe {
            class_name(*child) == class
                && ids.contains(&GetDlgCtrlID(*child))
                && IsWindowVisible(*child) != 0
        })
    }
}

unsafe extern "system" fn collect_child(handle: HWND, found: LPARAM) -> i32 {
    (*(found as *mut Vec<HWND>)).push(handle);
    1
}

unsafe fn class_name(handle: HWND) -> String {
    let mut class = [0u16; 256];
    let len = GetClassNameW(handle, class.as_mut_ptr(), class.len() as i32);
    String::from_utf16_lossy(&class[..len.max(0) as usize])
}

unsafe extern "system" fn collect_window(handle: HWND, search: LPARAM) -> i32 {
    let (wanted, found) = &mut *(search as *mut (u32, Vec<Window>));
    let mut pid = 0;
    GetWindowThreadProcessId(handle, &mut pid);
    if pid == *wanted && IsWindowVisible(handle) != 0 {
        let class = class_name(handle);
        if class != EVENT_TARGET_CLASS {
            found.push(Window {
                handle: handle as isize,
                class,
            });
        }
    }
    1
}

fn resume(pid: u32) {
    let mut resumed = 0;
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        assert_ne!(snapshot, INVALID_HANDLE_VALUE, "thread snapshot");
        let mut entry: THREADENTRY32 = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
        let mut more = Thread32First(snapshot, &mut entry);
        while more != 0 {
            if entry.th32OwnerProcessID == pid {
                let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);
                if !thread.is_null() {
                    if ResumeThread(thread) != u32::MAX {
                        resumed += 1;
                    }
                    CloseHandle(thread);
                }
            }
            more = Thread32Next(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
    }
    assert!(resumed > 0, "resume apollo-desktop");
}

fn process_image(pid: u32) -> Option<PathBuf> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut buffer = vec![0u16; 32_768];
        let mut len = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut len);
        CloseHandle(process);
        (ok != 0).then(|| PathBuf::from(OsString::from_wide(&buffer[..len as usize])))
    }
}

fn for_each_process(mut visit: impl FnMut(&PROCESSENTRY32W)) {
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        assert_ne!(snapshot, INVALID_HANDLE_VALUE, "process snapshot");
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snapshot, &mut entry);
        while more != 0 {
            visit(&entry);
            more = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
    }
}

/// Running processes whose executable file is inside `dir`.
pub fn processes_under(dir: &Path) -> Vec<(u32, PathBuf)> {
    let Ok(dir) = std::fs::canonicalize(dir) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for_each_process(|entry| {
        let pid = entry.th32ProcessID;
        // Canonical on both sides: a process started through an 8.3 path reports that path.
        let image = process_image(pid).and_then(|image| std::fs::canonicalize(image).ok());
        if let Some(image) = image.filter(|image| image.starts_with(&dir)) {
            found.push((pid, image));
        }
    });
    found
}

/// End every process started from an executable inside `dir`.
pub fn terminate_processes_under(dir: &Path) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let running = processes_under(dir);
        if running.is_empty() || Instant::now() >= deadline {
            return;
        }
        for (pid, _) in running {
            unsafe {
                let process = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, 0, pid);
                if !process.is_null() {
                    TerminateProcess(process, 1);
                    WaitForSingleObject(process, 2_000);
                    CloseHandle(process);
                }
            }
        }
    }
}
