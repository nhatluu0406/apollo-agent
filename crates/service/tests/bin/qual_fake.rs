//! Synthetic, offline stand-in for a provider CLI, used only by the qualification probe harness
//! tests. It never opens a network connection, never reads a credential and uses only `std`.
//! The first argument picks a mode; every invocation appends one line to `<exe_dir>/calls.log`.

use std::io::{Read, Write};
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let exe = std::env::current_exe().expect("fixture executable path");
    let dir = exe.parent().expect("fixture directory").to_path_buf();
    let mode = args.first().cloned().unwrap_or_default();
    if let Ok(mut log) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("calls.log"))
    {
        let _ = writeln!(log, "{mode}");
    }
    let mut out = std::io::stdout();
    match mode.as_str() {
        "--version" => {
            let _ = writeln!(out, "qual-fake 1.0.0");
        }
        "status" => {
            let _ = writeln!(out, "{{\"signed_in\":true}}");
        }
        "turn" => {
            let mut input = String::new();
            let _ = std::io::stdin().read_to_string(&mut input);
            let _ = writeln!(
                out,
                "{{\"result\":\"ok\",\"usage\":{{\"total_tokens\":123}},\"input_bytes\":{}}}",
                input.len()
            );
        }
        // Prints `NAME=value` for every variable the harness passed, sorted by name.
        "env" => {
            let mut vars: Vec<String> = std::env::vars_os()
                .map(|(k, v)| format!("{}={}", k.to_string_lossy(), v.to_string_lossy()))
                .collect();
            vars.sort();
            for var in vars {
                let _ = writeln!(out, "{var}");
            }
        }
        "settings" => {
            let at = args.iter().position(|a| a == "--settings");
            let _ = writeln!(
                out,
                "{}",
                at.and_then(|i| args.get(i + 1))
                    .cloned()
                    .unwrap_or_default()
            );
        }
        // Prints text a real CLI could echo: the harness must keep none of it.
        "leak" => {
            let _ = writeln!(
                out,
                "sk-SYNTHETIC-LEAK-0001 person@example.test Bearer abc.def.ghi"
            );
            eprintln!("sk-SYNTHETIC-LEAK-0001 person@example.test");
        }
        "flood" => {
            let line = "x".repeat(1024);
            for _ in 0..4096 {
                if writeln!(out, "{line}").is_err() {
                    break;
                }
            }
        }
        "write" => {
            if let Some(path) = args.get(1) {
                let _ = std::fs::write(path, "changed");
            }
        }
        // Starts a descendant that outlives the parent unless the whole tree is killed, reports
        // its pid, then waits.
        "grandchild" => {
            let child = Command::new(&exe)
                .arg("sleep")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            if let Ok(child) = child {
                let _ = writeln!(out, "{}", child.id());
                let _ = out.flush();
            }
            std::thread::sleep(Duration::from_secs(60));
        }
        "sleep" => std::thread::sleep(Duration::from_secs(60)),
        _ => return ExitCode::from(2),
    }
    ExitCode::SUCCESS
}
