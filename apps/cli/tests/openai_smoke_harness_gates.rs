//! Offline negative gates for OpenAI Windows smoke (PowerShell harness).

use std::path::PathBuf;
use std::process::Command;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn openai_smoke_harness_negative_gates_powershell() {
    let root = repo_root();
    let out = Command::new("powershell")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            "scripts/openai_windows_smoke.ps1",
            "-Mode",
            "HarnessGates",
        ])
        .current_dir(&root)
        .output()
        .expect("powershell");
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}\nstdout: {}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
}
