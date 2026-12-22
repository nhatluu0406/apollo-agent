#![cfg(windows)]

//! R1.0p: the runner defaults to `data/` beside the canonical `apollo-runner.exe`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use apollo_client::profile;
use tempfile::TempDir;

const RUNNER: &str = "apollo-runner.exe";

struct Sandbox {
    dir: TempDir,
    bundle: PathBuf,
    cwd_a: PathBuf,
    cwd_b: PathBuf,
    local_app_data: PathBuf,
    app_data: PathBuf,
}

impl Sandbox {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let bundle = dir.path().join("Apollo thử nghiệm").join("apollo-v1.0.0");
        let cwd_a = dir.path().join("cwd a");
        let cwd_b = dir.path().join("cwd b");
        let local_app_data = dir.path().join("LocalAppData");
        let app_data = dir.path().join("AppData");
        for path in [&bundle, &cwd_a, &cwd_b, &local_app_data, &app_data] {
            std::fs::create_dir_all(path).unwrap();
        }
        std::fs::copy(env!("CARGO_BIN_EXE_apollo-runner"), bundle.join(RUNNER)).unwrap();
        Self {
            dir,
            bundle,
            cwd_a,
            cwd_b,
            local_app_data,
            app_data,
        }
    }

    fn default_root(&self) -> PathBuf {
        profile::portable_data_root(&self.bundle)
    }

    fn path_env(&self) -> OsString {
        let mut paths = vec![self.bundle.clone()];
        if let Some(existing) = std::env::var_os("PATH") {
            paths.extend(std::env::split_paths(&existing));
        }
        std::env::join_paths(paths).unwrap()
    }

    /// Invokes the bundled runner by bare name through `PATH`, from `cwd`.
    fn via_path(&self, cwd: &Path) -> Command {
        let mut cmd = Command::new("apollo-runner");
        cmd.current_dir(cwd)
            .env("PATH", self.path_env())
            .env("LOCALAPPDATA", &self.local_app_data)
            .env("APPDATA", &self.app_data);
        cmd
    }

    /// Invokes the bundled runner by absolute path, from `cwd`.
    fn direct(&self, cwd: &Path) -> Command {
        let mut cmd = Command::new(self.bundle.join(RUNNER));
        cmd.current_dir(cwd)
            .env("LOCALAPPDATA", &self.local_app_data)
            .env("APPDATA", &self.app_data);
        cmd
    }

    fn assert_no_stray_writes(&self) {
        for dir in [
            &self.cwd_a,
            &self.cwd_b,
            &self.local_app_data,
            &self.app_data,
        ] {
            assert_eq!(
                std::fs::read_dir(dir).unwrap().count(),
                0,
                "unexpected writes under {}",
                dir.display()
            );
        }
    }

    fn bundle_entries(&self) -> Vec<String> {
        let mut entries: Vec<_> = std::fs::read_dir(&self.bundle)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        entries.sort();
        entries
    }
}

struct ServeChild(Child);

impl Drop for ServeChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn_serve(mut cmd: Command) -> ServeChild {
    ServeChild(
        cmd.arg("serve")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn serve"),
    )
}

fn wait_for_discovery(root: &Path) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(30) {
        if profile::read_discovery(root).is_ok() {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
    panic!("discovery not published under {}", root.display());
}

fn stored_profile_id(root: &Path) -> String {
    let bytes = std::fs::read(root.join("profile.json")).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    json["profile_id"].as_str().unwrap().to_owned()
}

fn status_profile_id(out: &Output) -> String {
    assert!(
        out.status.success(),
        "status exit={:?} stderr={}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    json["data"]["profile_id"].as_str().unwrap().to_owned()
}

fn shutdown(cmd: &mut Command, child: &mut ServeChild) {
    let out = cmd.arg("shutdown").output().expect("shutdown");
    assert!(
        out.status.success(),
        "shutdown stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let start = Instant::now();
    while child.0.try_wait().unwrap().is_none() {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "runner still alive"
        );
        thread::sleep(Duration::from_millis(50));
    }
}

fn error_code(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr)
        .split(':')
        .next()
        .unwrap_or_default()
        .to_owned()
}

#[test]
fn default_root_is_bundle_sibling_from_any_cwd_and_path() {
    let sandbox = Sandbox::new();
    let root = sandbox.default_root();

    let mut serve = spawn_serve(sandbox.via_path(&sandbox.cwd_a));
    wait_for_discovery(&root);
    assert_eq!(
        std::fs::canonicalize(&root).unwrap(),
        std::fs::canonicalize(profile::portable_data_root(
            &std::fs::canonicalize(&sandbox.bundle).unwrap()
        ))
        .unwrap(),
        "runner root must match the Desktop sibling rule"
    );
    let expected = stored_profile_id(&root);

    let via_path = sandbox
        .via_path(&sandbox.cwd_b)
        .arg("status")
        .output()
        .unwrap();
    assert_eq!(status_profile_id(&via_path), expected);
    let direct = sandbox
        .direct(&sandbox.cwd_a)
        .arg("status")
        .output()
        .unwrap();
    assert_eq!(status_profile_id(&direct), expected);
    let explicit = sandbox
        .direct(&sandbox.cwd_b)
        .arg("status")
        .arg("--data-dir")
        .arg(&root)
        .output()
        .unwrap();
    assert_eq!(status_profile_id(&explicit), expected);

    shutdown(&mut sandbox.via_path(&sandbox.cwd_b), &mut serve);
    sandbox.assert_no_stray_writes();
    assert_eq!(sandbox.bundle_entries(), ["apollo-runner.exe", "data"]);
}

/// An explicit `--data-dir` serves and answers from working directories unrelated to the bundle and
/// leaves the default root alone. This also carries what the retired debug smoke
/// `portable_smoke_other_cwd_serve_status` asserted: serve with an explicit root from another
/// working directory, discovery published (`wait_for_discovery`), `profile.json` readable
/// (`stored_profile_id`) and status from a different working directory succeeding with that
/// profile. The release build's version of the same layout is
/// `release_runner_uses_sibling_data_from_another_cwd` in `runner_shutdown_release_probe`.
#[test]
fn explicit_data_dir_isolates_from_default_root() {
    let sandbox = Sandbox::new();
    let other = sandbox.dir.path().join("Dữ liệu riêng").join("data");

    let mut serve = spawn_serve({
        let mut cmd = sandbox.via_path(&sandbox.cwd_a);
        cmd.arg("--data-dir").arg(&other);
        cmd
    });
    wait_for_discovery(&other);
    let expected = stored_profile_id(&other);
    assert!(
        !sandbox.default_root().exists(),
        "explicit root must not touch the default root"
    );

    let explicit = sandbox
        .via_path(&sandbox.cwd_b)
        .args(["status", "--data-dir"])
        .arg(&other)
        .output()
        .unwrap();
    assert_eq!(status_profile_id(&explicit), expected);

    let default = sandbox
        .via_path(&sandbox.cwd_b)
        .arg("status")
        .output()
        .unwrap();
    assert_eq!(default.status.code(), Some(3), "{default:?}");
    assert_eq!(error_code(&default), "profile_path_missing");
    assert!(
        !sandbox.default_root().exists(),
        "clients never create the default root"
    );

    shutdown(
        sandbox
            .via_path(&sandbox.cwd_b)
            .arg("--data-dir")
            .arg(&other),
        &mut serve,
    );
    sandbox.assert_no_stray_writes();
    assert_eq!(sandbox.bundle_entries(), ["apollo-runner.exe"]);
}

#[test]
fn invalid_roots_fail_typed_without_writes() {
    let sandbox = Sandbox::new();

    for subcommand in ["serve", "status"] {
        let out = sandbox
            .via_path(&sandbox.cwd_a)
            .args([subcommand, "--data-dir", "relative-data"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{subcommand}: {out:?}");
        assert_eq!(error_code(&out), "invalid_request", "{subcommand}");
    }

    std::fs::write(sandbox.default_root(), b"x").unwrap();
    for subcommand in ["serve", "status"] {
        let out = sandbox
            .via_path(&sandbox.cwd_a)
            .arg(subcommand)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(3), "{subcommand}: {out:?}");
        assert_eq!(error_code(&out), "profile_acl_unsafe", "{subcommand}");
    }
    assert_eq!(std::fs::read(sandbox.default_root()).unwrap(), b"x");

    let blocked = sandbox.default_root().join("child");
    let out = sandbox
        .direct(&sandbox.cwd_b)
        .args(["serve", "--data-dir"])
        .arg(&blocked)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    assert_eq!(error_code(&out), "profile_acl_unsafe");

    sandbox.assert_no_stray_writes();
    assert_eq!(sandbox.bundle_entries(), ["apollo-runner.exe", "data"]);
    assert!(sandbox.default_root().is_file());
}
