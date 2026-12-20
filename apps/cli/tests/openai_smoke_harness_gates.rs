//! Offline negative gates for OpenAI Windows smoke (PowerShell harness).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn run_harness_gates(repo_root: &Path, module_path: Option<&Path>) -> std::process::Output {
    let mut command = Command::new("powershell");
    command.args([
        "-NoProfile",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
        "scripts/openai_windows_smoke.ps1",
        "-Mode",
        "HarnessGates",
    ]);
    command.current_dir(repo_root);
    if let Some(path) = module_path {
        command.env("PSModulePath", path);
    }
    command.output().expect("powershell")
}

fn assert_harness_gates_ok(out: &std::process::Output, label: &str) {
    assert_eq!(
        out.status.code(),
        Some(0),
        "{label} stderr: {}\nstdout: {}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
}

#[test]
fn openai_smoke_harness_negative_gates_powershell() {
    let root = repo_root();
    let out = run_harness_gates(&root, None);
    assert_harness_gates_ok(&out, "default module path");
}

/// Hosted CI runs harness scripts with `-NoProfile` and a minimal module path; `Get-FileHash`
/// from `Microsoft.PowerShell.Utility` is not always available there (see O1.6).
#[test]
fn openai_smoke_harness_negative_gates_restricted_module_path() {
    let root = repo_root();
    let empty_modules = root.join("target").join("o16-empty-psmodulepath");
    let _ = fs::remove_dir_all(&empty_modules);
    fs::create_dir_all(&empty_modules).expect("empty PSModulePath sandbox");
    let out = run_harness_gates(&root, Some(&empty_modules));
    assert_harness_gates_ok(&out, "restricted PSModulePath");
}
