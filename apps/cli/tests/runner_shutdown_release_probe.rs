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
