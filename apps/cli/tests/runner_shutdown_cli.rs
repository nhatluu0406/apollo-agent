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

    // No live runner → exit 3.
    let no_runner = apollo_cli(&root, &["shutdown"]).await;
    assert_eq!(
        no_runner.status.code(),
        Some(3),
        "stderr={}",
        String::from_utf8_lossy(&no_runner.stderr)
    );

    // Dropped response: transport_interrupted, exactly one request, then status resolves.
    let serve3 = ForegroundServe::spawn_with_env_after(
        &root,
        &unrelated_cwd,
        &[("APOLLO_TEST_SHUTDOWN_DROP_RESPONSE", "1")],
        Some(disc2.instance_id),
    );
    let disc3 = profile::read_discovery(&root).expect("disc3");
    let counter_file =
        std::env::temp_dir().join(format!("apollo-shutdown-counter-{}.txt", disc3.pid));
    assert!(
        counter_file.exists(),
        "fixture did not seed counter at {}",
        counter_file.display()
    );
    let dropped = apollo_cli(&root, &["shutdown"]).await;
    assert_eq!(
        dropped.status.code(),
        Some(3),
        "stderr={} stdout={}",
        String::from_utf8_lossy(&dropped.stderr),
        String::from_utf8_lossy(&dropped.stdout)
    );
    let dropped_txt = format!(
        "{}{}",
        String::from_utf8_lossy(&dropped.stdout),
        String::from_utf8_lossy(&dropped.stderr)
    );
    assert!(
        dropped_txt.contains("transport_interrupted"),
        "expected transport_interrupted, got {dropped_txt}"
    );
    // Poll briefly: handler writes the counter before dropping the response.
    let mut count = String::new();
    let poll_deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < poll_deadline {
        count = std::fs::read_to_string(&counter_file).unwrap_or_default();
        if count.trim() == "1" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(count.trim(), "1", "exactly one shutdown request observed");

    // Status may observe draining while the process finishes, or fail once discovery is gone.
    let observe = apollo_cli(&root, &["status"]).await;
    assert!(
        observe.status.code() == Some(0) || observe.status.code() == Some(3),
        "status after drop should resolve drain/gone, got {:?}",
        observe.status.code()
    );
    if observe.status.code() == Some(0) {
        let st: serde_json::Value = serde_json::from_slice(&observe.stdout).unwrap();
        assert_eq!(st["data"]["state"], "draining");
    }
    let _ = serve3.wait_exit(Duration::from_secs(30));

    // --timeout-secs 0 on delayed drain → shutdown_unconfirmed.
    let serve4 = ForegroundServe::spawn_with_env_after(
        &root,
        &unrelated_cwd,
        &[("APOLLO_TEST_SHUTDOWN_DRAIN_DELAY_MS", "5000")],
        Some(disc3.instance_id),
    );
    let unconfirmed = apollo_cli(&root, &["shutdown", "--timeout-secs", "0"]).await;
    assert_eq!(
        unconfirmed.status.code(),
        Some(3),
        "stderr={} stdout={}",
        String::from_utf8_lossy(&unconfirmed.stderr),
        String::from_utf8_lossy(&unconfirmed.stdout)
    );
    let unc_txt = format!(
        "{}{}",
        String::from_utf8_lossy(&unconfirmed.stdout),
        String::from_utf8_lossy(&unconfirmed.stderr)
    );
    assert!(
        unc_txt.contains("shutdown_unconfirmed"),
        "expected shutdown_unconfirmed, got {unc_txt}"
    );
    let _ = serve4.wait_exit(Duration::from_secs(30));
}
