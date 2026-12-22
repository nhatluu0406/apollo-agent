//! Named release qualification: release `apollo serve` must not arm shutdown test fixtures.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use tempfile::TempDir;

struct OwnedReleaseServe {
    child: Child,
}

impl OwnedReleaseServe {
    fn spawn(exe: &Path, root: &Path, counter: &Path) -> Self {
        let child = Command::new(exe)
            .args(["serve", "--data-dir"])
            .arg(root)
            .env("APOLLO_TEST_SHUTDOWN_DROP_RESPONSE", "1")
            .env("APOLLO_TEST_SHUTDOWN_COUNTER_FILE", counter)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawn release serve");
        Self { child }
    }
}

impl Drop for OwnedReleaseServe {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn sha256_file(path: &Path) -> String {
    let mut file = File::open(path).unwrap_or_else(|err| {
        panic!(
            "release probe cannot read executable at {}: {err}",
            path.display()
        );
    });
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).expect("read candidate release exe");
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
}

fn verified_release_exe() -> PathBuf {
    let exe = std::env::var("APOLLO_RELEASE_PROBE_EXE").unwrap_or_else(|_| {
        panic!(
            "APOLLO_RELEASE_PROBE_EXE is not set; run scripts/windows_release_probe.py \
             with --manifest from this candidate's release build step"
        );
    });
    let path = PathBuf::from(&exe);
    if !path.is_file() {
        panic!(
            "APOLLO_RELEASE_PROBE_EXE points to a missing file: {}",
            path.display()
        );
    }
    let expected = std::env::var("APOLLO_RELEASE_PROBE_SHA256").unwrap_or_else(|_| {
        panic!(
            "APOLLO_RELEASE_PROBE_SHA256 is not set; refusing to trust {} without provenance",
            path.display()
        );
    });
    let _manifest = std::env::var("APOLLO_RELEASE_PROBE_MANIFEST").unwrap_or_else(|_| {
        panic!(
            "APOLLO_RELEASE_PROBE_MANIFEST is not set; full gate must pass manifest-backed provenance"
        );
    });
    let actual = sha256_file(&path);
    assert_eq!(
        actual,
        expected,
        "release probe executable digest mismatch for {}",
        path.display()
    );
    path
}

#[test]
#[ignore = "named release qualification — run via scripts/windows_release_probe.py"]
fn release_serve_ignores_shutdown_test_fixture_env() {
    let release_apollo = verified_release_exe();
    let dir = TempDir::new().expect("tmpdir");
    let root = dir.path().join("data");
    let counter = dir.path().join("shutdown-counter.txt");
    let _ = std::fs::remove_file(&counter);

    let mut serve = OwnedReleaseServe::spawn(&release_apollo, &root, &counter);

    let discovery = root.join("runtime").join("endpoint.json");
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if discovery.exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        discovery.exists(),
        "release serve did not publish discovery"
    );

    assert!(
        !counter.exists(),
        "release serve must not write shutdown test counter file"
    );
    let stderr = serve.child.stderr.take().expect("stderr");
    let _ = serve.child.kill();
    let _ = serve.child.wait();
    std::mem::drop(serve);
    let err_text = std::io::read_to_string(stderr).unwrap_or_default();
    assert!(
        !err_text.contains("apollo test fixture"),
        "release serve stderr leaked test fixture: {err_text}"
    );
}

struct ServeGuard(Child);

impl Drop for ServeGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn status_profile_id(out: &std::process::Output) -> String {
    assert!(
        out.status.success(),
        "status exit={:?} stderr={}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).expect("status envelope");
    json["data"]["profile_id"]
        .as_str()
        .expect("profile_id")
        .to_owned()
}

/// The portable layout of a release candidate: with no `--data-dir`, the runner keeps its profile in
/// `data/` beside its own executable whatever the working directory is, every client reaches the
/// same profile, shutdown is graceful, and nothing is written outside the bundle.
#[test]
#[ignore = "named release qualification — run via scripts/windows_release_probe.py"]
fn release_runner_uses_sibling_data_from_another_cwd() {
    let release = verified_release_exe();
    let dir = TempDir::new().expect("tmpdir");
    let bundle = dir.path().join("Apollo thử nghiệm").join("apollo-v1.0.0");
    let elsewhere = dir.path().join("elsewhere");
    let elsewhere_too = dir.path().join("elsewhere too");
    let local_app_data = dir.path().join("LocalAppData");
    let app_data = dir.path().join("AppData");
    for path in [
        &bundle,
        &elsewhere,
        &elsewhere_too,
        &local_app_data,
        &app_data,
    ] {
        std::fs::create_dir_all(path).expect("create folder");
    }
    // The bundle holds a copy of the verified candidate, and the copy is the same bytes.
    let runner = bundle.join("apollo-runner.exe");
    std::fs::copy(&release, &runner).expect("copy the candidate into the bundle");
    assert_eq!(
        sha256_file(&runner),
        sha256_file(&release),
        "the bundle copy differs from the verified candidate"
    );
    let data = bundle.join("data");
    let command = |cwd: &Path| {
        let mut cmd = Command::new(&runner);
        cmd.current_dir(cwd)
            .env("LOCALAPPDATA", &local_app_data)
            .env("APPDATA", &app_data);
        cmd
    };

    let mut serve = ServeGuard(
        command(&elsewhere)
            .arg("serve")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn the release runner"),
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline && apollo_client::profile::read_discovery(&data).is_err() {
        std::thread::sleep(Duration::from_millis(50));
    }
    apollo_client::profile::read_discovery(&data)
        .expect("the release runner did not publish discovery beside its executable");
    assert!(data.join("profile.json").is_file());

    // One profile, whichever way and from wherever a client names it.
    let stored: serde_json::Value =
        serde_json::from_slice(&std::fs::read(data.join("profile.json")).unwrap()).unwrap();
    let expected = stored["profile_id"].as_str().expect("stored id").to_owned();
    let implicit = command(&elsewhere_too).arg("status").output().unwrap();
    assert_eq!(status_profile_id(&implicit), expected);
    let explicit = command(&elsewhere)
        .args(["status", "--data-dir"])
        .arg(&data)
        .output()
        .unwrap();
    assert_eq!(status_profile_id(&explicit), expected);

    // Shutdown is a request the runner answers, then it exits by itself and cleanly.
    let stop = command(&elsewhere_too).arg("shutdown").output().unwrap();
    assert!(
        stop.status.success(),
        "shutdown stderr={}",
        String::from_utf8_lossy(&stop.stderr)
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    let exit = loop {
        if let Some(status) = serve.0.try_wait().unwrap() {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "the release runner is still alive"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(exit.success(), "the runner exited with {exit:?}");

    // Nothing outside the bundle was written and the bundle gained only `data/`.
    for path in [&elsewhere, &elsewhere_too, &local_app_data, &app_data] {
        assert_eq!(
            std::fs::read_dir(path).unwrap().count(),
            0,
            "unexpected writes under {}",
            path.display()
        );
    }
    let mut entries: Vec<_> = std::fs::read_dir(&bundle)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    entries.sort();
    assert_eq!(entries, ["apollo-runner.exe", "data"]);
}
