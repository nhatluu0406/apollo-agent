//! V2 — CLI authenticated runner shutdown (G-S / D1.1a).

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use apollo_client::profile;
use tempfile::TempDir;
use tokio::process::Command as AsyncCommand;

fn apollo_exe() -> &'static str {
    env!("CARGO_BIN_EXE_apollo")
}

fn wait_for_discovery_after(root: &Path, prev_instance: Option<uuid::Uuid>, timeout: Duration) {
    let path = root.join("runtime").join("endpoint.json");
    let start = Instant::now();
    while start.elapsed() < timeout {
        if path.exists() {
            if let Ok(disc) = profile::read_discovery(root) {
                let fresh = prev_instance
                    .map(|prev| prev != disc.instance_id)
                    .unwrap_or(true);
                if fresh {
                    return;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("discovery not published within {timeout:?}");
}

fn clear_discovery(root: &Path) {
    let path = root.join("runtime").join("endpoint.json");
    let _ = std::fs::remove_file(path);
}

struct ForegroundServe {
    child: Child,
}

impl ForegroundServe {
    fn spawn_from(root: &Path, cwd: &Path) -> Self {
        Self::spawn_with_env(root, cwd, &[])
    }

    fn spawn_with_env(root: &Path, cwd: &Path, env: &[(&str, &str)]) -> Self {
        Self::spawn_with_env_after(root, cwd, env, None)
    }

    fn spawn_with_env_after(
        root: &Path,
        cwd: &Path,
        env: &[(&str, &str)],
        prev_instance: Option<uuid::Uuid>,
    ) -> Self {
        clear_discovery(root);
        let mut cmd = Command::new(apollo_exe());
        cmd.current_dir(cwd)
            .args(["serve", "--data-dir"])
            .arg(root)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        for (k, v) in env {
            cmd.env(k, v);
        }
        let child = cmd.spawn().expect("spawn apollo serve");
        let serve = Self { child };
        wait_for_discovery_after(root, prev_instance, Duration::from_secs(30));
        serve
    }

    fn wait_exit(mut self, timeout: Duration) -> std::process::ExitStatus {
        let start = Instant::now();
        while start.elapsed() < timeout {
            match self.child.try_wait() {
                Ok(Some(status)) => return status,
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(err) => panic!("try_wait: {err}"),
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        panic!("serve did not exit within {timeout:?}");
    }
}

impl Drop for ForegroundServe {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

async fn apollo_cli(root: &Path, args: &[&str]) -> std::process::Output {
    let mut cmd = AsyncCommand::new(apollo_exe());
    cmd.arg("--data-dir")
        .arg(root)
        .args(args)
        .kill_on_drop(true);
    tokio::time::timeout(Duration::from_secs(60), cmd.output())
        .await
        .expect("apollo CLI timed out")
        .expect("apollo CLI")
}

fn vietnamese_data_root(parent: &Path) -> PathBuf {
    let parent_vi = parent.join("Dữ liệu thử nghiệm");
    std::fs::create_dir_all(&parent_vi).unwrap();
    // Leave `data` uncreated so `apollo serve` can apply the protected root DACL.
    parent_vi.join("data")
}

#[tokio::test]
async fn runner_shutdown_cli_gate() {
    let dir = TempDir::new().unwrap();
    let root = vietnamese_data_root(dir.path());
    let unrelated_cwd = dir.path().join("other-cwd");
    std::fs::create_dir_all(&unrelated_cwd).unwrap();

    let serve = ForegroundServe::spawn_from(&root, &unrelated_cwd);
    let disc = profile::read_discovery(&root).expect("discovery");
    let profile_id = disc.profile_id;

    let out = apollo_cli(&root, &["shutdown"]).await;
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr={} stdout={}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["data"]["profile_id"], profile_id.to_string());
    assert_eq!(json["data"]["instance_id"], disc.instance_id.to_string());
    assert_eq!(json["data"]["pid"], disc.pid);
    assert_eq!(json["data"]["state"], "draining");
    assert_eq!(json["data"]["already_draining"], false);

    let status = serve.wait_exit(Duration::from_secs(30));
    assert!(status.success(), "runner exit={status:?}");

    // Restart on the same profile.
    let serve2 =
        ForegroundServe::spawn_with_env_after(&root, &unrelated_cwd, &[], Some(disc.instance_id));
    let disc2 = profile::read_discovery(&root).expect("discovery2");
    assert_eq!(disc2.profile_id, profile_id);
    assert_ne!(disc2.instance_id, disc.instance_id);
    let status_out = apollo_cli(&root, &["status"]).await;
    assert_eq!(status_out.status.code(), Some(0));
    let shut2 = apollo_cli(&root, &["shutdown"]).await;
    assert_eq!(
        shut2.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&shut2.stderr)
    );
    let _ = serve2.wait_exit(Duration::from_secs(30));
    clear_discovery(&root);

    // No live runner → exit 3 with stdout error envelope.
    let no_runner = apollo_cli(&root, &["shutdown"]).await;
    assert_eq!(
        no_runner.status.code(),
        Some(3),
        "stderr={} stdout={}",
        String::from_utf8_lossy(&no_runner.stderr),
        String::from_utf8_lossy(&no_runner.stdout)
    );
    let no_runner_json: serde_json::Value =
        serde_json::from_slice(&no_runner.stdout).expect("no runner stdout envelope");
    assert_eq!(no_runner_json["error"]["code"], "discovery_unreadable");

    let bad_root = dir.path().join("chưa-có-root").join("data");
    let bad = apollo_cli(&bad_root, &["shutdown"]).await;
    assert_eq!(bad.status.code(), Some(3), "{bad:?}");
    let bad_json: serde_json::Value =
        serde_json::from_slice(&bad.stdout).expect("invalid root stdout envelope");
    assert!(bad_json.get("error").is_some());
}

/// Release `apollo serve` must not arm shutdown test fixtures from environment variables.
#[test]
fn release_serve_ignores_shutdown_test_fixture_env() {
    use std::process::Command;

    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..");
    let release_apollo = workspace.join("target").join("release").join("apollo.exe");
    let build = Command::new("cargo")
        .current_dir(&workspace)
        .args([
            "build",
            "--locked",
            "--release",
            "-p",
            "apollo-cli",
            "--bin",
            "apollo",
        ])
        .status()
        .expect("cargo build --release");
    assert!(build.success(), "release build failed");

    let dir = tempfile::tempdir().expect("tmpdir");
    let root = dir.path().join("data");
    let counter = std::env::temp_dir().join("apollo-shutdown-counter-release-probe.txt");
    let _ = std::fs::remove_file(&counter);

    let mut child = Command::new(&release_apollo)
        .args(["serve", "--data-dir"])
        .arg(&root)
        .env("APOLLO_TEST_SHUTDOWN_DROP_RESPONSE", "1")
        .env("APOLLO_TEST_SHUTDOWN_COUNTER_FILE", &counter)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn release serve");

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
    let _ = child.kill();
    let status = child.wait().expect("wait release serve");
    let stderr = child.stderr.take().expect("stderr");
    let err_text = std::io::read_to_string(stderr).unwrap_or_default();
    assert!(
        !err_text.contains("apollo test fixture"),
        "release serve stderr leaked test fixture: {err_text}"
    );
    let _ = status;
}
