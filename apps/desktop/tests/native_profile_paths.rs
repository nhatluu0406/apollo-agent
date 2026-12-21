#![cfg(windows)]

//! V9: the native shell keeps its data inside the validated root.

mod common;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use apollo_client::profile::win::{
    open_directory_reparse_aware, open_file_read_validate, verify_owner_and_dacl, HandleGuard,
};
use common::native::{processes_under, Desktop, Job};
use common::{prepare_profile_root, stage_portable_bundle, vietnamese_bundle_parent, TestDir};
use serde_json::Value;

fn names(dir: &Path) -> BTreeSet<String> {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

/// `apollo status`: its envelope, or the exit code and the typed code printed on stderr.
fn cli_status(bundle: &Path, root: &Path) -> Result<Value, (i32, String)> {
    let output = Command::new(bundle.join("apollo-runner.exe"))
        .arg("--data-dir")
        .arg(root)
        .arg("status")
        .output()
        .unwrap();
    if output.status.success() {
        return Ok(serde_json::from_slice(&output.stdout).unwrap());
    }
    let error = String::from_utf8(output.stderr).unwrap();
    let code = error.split(':').next().unwrap().to_string();
    Err((output.status.code().unwrap(), code))
}

/// Process facts read from the OS instead of from Apollo.
fn powershell(query: &str) -> String {
    let script = format!("[Console]::OutputEncoding=[Text.Encoding]::UTF8; {query}");
    let output = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .unwrap();
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn v9_webview_data_stays_in_the_portable_root() {
    let dir = TestDir::new();
    let bundle = vietnamese_bundle_parent(&dir);
    stage_portable_bundle(&bundle);
    let bundle = fs::canonicalize(&bundle).unwrap();
    let bundle = Path::new(bundle.to_str().unwrap().trim_start_matches(r"\\?\"));
    let cwd = dir.path().join("thư mục khác");
    fs::create_dir_all(&cwd).unwrap();
    // The shell links its loader, so a planted one must not be loaded from either folder.
    for planted in [bundle, cwd.as_path()] {
        fs::write(planted.join("WebView2Loader.dll"), b"not-a-dll").unwrap();
    }
    let root = bundle.join("data");
    let webview = root.join("webview");

    let mut desktop = Desktop::start(bundle, &cwd);
    let ready = desktop.ready();
    let reported = |pointer: &str| PathBuf::from(ready.pointer(pointer).unwrap().as_str().unwrap());
    assert_eq!(reported("/webview2/user_data_folder"), webview);
    assert_eq!(reported("/attach/profile_root_display"), root);

    let pid = desktop.pid();
    let children = powershell(&format!(
        "Get-CimInstance Win32_Process -Filter 'ParentProcessId={pid}' | % CommandLine"
    ));
    let browser = format!(
        "--user-data-dir=\"{}\"",
        webview.join("EBWebView").display()
    );
    assert!(children.contains(&browser), "{children}");
    let runner = format!("--data-dir \"{}\" serve", root.display());
    assert!(children.contains(&runner), "{children}");
    let modules = powershell(&format!("(Get-Process -Id {pid}).Modules | % ModuleName"));
    let modules = modules.to_ascii_lowercase();
    assert!(modules.contains("embeddedbrowserwebview.dll"), "{modules}");
    assert!(!modules.contains("webview2loader.dll"), "{modules}");

    let status = cli_status(bundle, &root).unwrap();
    for id in ["profile_id", "instance_id"] {
        assert_eq!(status["data"][id], ready["attach"][id]);
    }

    assert_eq!(desktop.close(), 0);
    let folder = HandleGuard(open_directory_reparse_aware(&webview).unwrap());
    verify_owner_and_dacl(folder.0).unwrap();
    let lock = HandleGuard(open_file_read_validate(&root.join("desktop.lock")).unwrap());
    verify_owner_and_dacl(lock.0).unwrap();
    drop((folder, lock));

    // Nothing beside the executable, in the working directory or under the app identifier.
    let expected = [
        "WebView2Loader.dll",
        "apollo.exe",
        "apollo-runner.exe",
        "data",
    ];
    assert_eq!(names(bundle), expected.map(String::from).into());
    assert_eq!(names(&cwd), ["WebView2Loader.dll".to_string()].into());
    for base in ["LOCALAPPDATA", "APPDATA"] {
        let base = PathBuf::from(std::env::var_os(base).unwrap());
        assert!(!base.join("apollo.desktop").exists());
    }

    // A used folder still passes validation, and the second window reuses the same runner.
    let mut again = Desktop::start(bundle, &cwd);
    let second = again.ready();
    assert_eq!(
        second["attach"]["instance_id"],
        ready["attach"]["instance_id"]
    );
    assert_eq!(second["attach"]["runner_owned_by_desktop"], false);
    assert_eq!(again.close(), 0);
}

#[test]
fn v9_external_webview2_settings_are_refused_before_any_effect() {
    let dir = TestDir::new();
    let bundle = dir.path().join("bundle");
    stage_portable_bundle(&bundle);
    let staged = names(&bundle);
    let outside = dir.path().join("outside");
    let start = |variable: &str, value: &std::ffi::OsStr| {
        Desktop::start_with(&bundle, dir.path(), Job::kill_on_close(true), |command| {
            command.env(variable, value);
        })
    };
    let cache = format!("--disk-cache-dir=\"{}\"", outside.display());
    let outside_text = outside.to_str().unwrap();
    let cases = [
        ("WEBVIEW2_USER_DATA_FOLDER", outside_text),
        ("WEBVIEW2_USER_DATA_FOLDER", ""),
        ("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", cache.as_str()),
        (
            "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
            "--remote-debugging-port=0",
        ),
        ("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", "--lang=vi"),
        ("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", ""),
        ("WEBVIEW2_BROWSER_EXECUTABLE_FOLDER", outside_text),
        ("WEBVIEW2_RELEASE_CHANNELS", "2"),
        ("WEBVIEW2_CHANNEL_SEARCH_KIND", "1"),
        ("WEBVIEW2_RELEASE_CHANNEL_PREFERENCE", "1"),
        ("WEBVIEW2_USE_EDGE_VIEW", "1"),
        ("WEBVIEW2_PIPE_FOR_SCRIPT_DEBUGGER", "apollo-test"),
        ("WEBVIEW2_WAIT_FOR_SCRIPT_DEBUGGER", "1"),
    ];
    for (variable, value) in cases {
        let mut desktop = start(variable, value.as_ref());
        let expected = match variable {
            "WEBVIEW2_USER_DATA_FOLDER" => "webview2_user_data_conflict",
            _ => "webview2_override_refused",
        };
        assert_eq!(desktop.refused(), expected, "{variable}={value}");
        // Neither the runner nor a browser process was started.
        assert_eq!(desktop.children(), Vec::<String>::new(), "{variable}");
        assert_eq!(desktop.close(), 3);
        assert!(!outside.exists(), "{variable} wrote outside the root");
        assert_eq!(names(&bundle), staged, "{variable} wrote to the bundle");
        assert!(processes_under(dir.path()).is_empty());
    }

    // The same folder spelled as an override does not move anything.
    let webview = bundle.join("data").join("webview");
    let mut desktop = start("WEBVIEW2_USER_DATA_FOLDER", webview.as_os_str());
    desktop.ready();
    let mut children = desktop.children();
    children.sort();
    assert_eq!(children, ["apollo-runner.exe", "msedgewebview2.exe"]);
    assert_eq!(desktop.close(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v9_inaccessible_root_has_one_code_and_no_partial_writes() {
    let (dir, root) = prepare_profile_root("Dữ liệu thử nghiệm").await;
    let bundle = dir.path().join("bundle");
    stage_portable_bundle(&bundle);
    let before = names(&root);
    let user = std::env::var("USERNAME").unwrap();
    let icacls = |args: [&str; 2]| {
        let done = Command::new("icacls")
            .arg(&root)
            .args(args)
            .output()
            .unwrap();
        assert!(done.status.success(), "{done:?}");
    };

    // Denied to the owner, then readable by everyone.
    let denied = format!("{user}:(RX,W)");
    let cases = [
        (["/deny", denied.as_str()], ["/remove:d", user.as_str()]),
        (["/grant", "*S-1-1-0:(RX)"], ["/remove:g", "*S-1-1-0"]),
    ];
    for (break_access, restore) in cases {
        icacls(break_access);
        let refused = cli_status(&bundle, &root);
        let mut desktop =
            Desktop::start_with(&bundle, dir.path(), Job::kill_on_close(true), |command| {
                command.arg("--data-dir").arg(&root);
            });
        let record = desktop.record();
        let desktop_exit = desktop.close();
        icacls(restore);

        let (cli_exit, cli_code) = refused.unwrap_err();
        assert_eq!(cli_code, "profile_acl_unsafe");
        assert_eq!(record["error"]["code"], cli_code.as_str());
        assert_eq!(desktop_exit, cli_exit);
        assert_eq!(names(&root), before);
        assert!(!bundle.join("data").exists());
        assert!(processes_under(dir.path()).is_empty());
    }
}
