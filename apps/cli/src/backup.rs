//! `apollo-runner profile backup …` through the service and `apollo-runner profile restore`
//! offline (`contracts/v1/profile-backup.md` sections 3 and 6).

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Subcommand;
use serde_json::json;
use uuid::Uuid;

use crate::documents::{self, Call};

#[derive(Subcommand)]
pub enum ProfileDataCommands {
    /// Back up this profile through the running service.
    Backup {
        #[command(subcommand)]
        action: ProfileBackupCommands,
    },
    /// Restore a profile backup offline into a fresh `--data-dir` that no runner owns.
    Restore {
        /// The backup folder (`apollo-profile-…`).
        #[arg(long, value_name = "ABSOLUTE_PATH")]
        backup: PathBuf,
        /// A new, empty folder for an included external workspace.
        #[arg(long, value_name = "ABSOLUTE_PATH")]
        workspace_root: Option<PathBuf>,
        /// Print the ProfileRestoreReport JSON instead of a summary.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
pub enum ProfileBackupCommands {
    Plan {
        #[arg(long, value_name = "ABSOLUTE_PATH")]
        destination: String,
        /// Include an external workspace (after size review). The portable default is always included.
        #[arg(long)]
        include_workspace: bool,
    },
    Create {
        #[arg(long)]
        plan: Uuid,
        #[arg(long)]
        reviewed_bytes: Option<u64>,
        #[arg(long)]
        key: String,
    },
    Status {
        id: Uuid,
    },
}

pub fn backup_call(cmd: ProfileBackupCommands) -> Call {
    match cmd {
        ProfileBackupCommands::Plan {
            destination,
            include_workspace,
        } => documents::post(
            "/v1/profile/backup-plans".into(),
            None,
            Some(
                json!({ "destination_root": destination, "include_workspace": include_workspace }),
            ),
        ),
        ProfileBackupCommands::Create {
            plan,
            reviewed_bytes,
            key,
        } => {
            let mut body = json!({ "plan_id": plan });
            if let Some(n) = reviewed_bytes {
                body["reviewed_bytes"] = json!(n);
            }
            documents::post("/v1/profile/backups".into(), Some(key), Some(body))
        }
        ProfileBackupCommands::Status { id } => documents::get(format!("/v1/profile/backups/{id}")),
    }
}

/// Offline restore. It never contacts a runner; the destination's owner lock keeps one out.
pub fn run_restore(
    data_dir: Option<&Path>,
    backup: &Path,
    workspace_root: Option<&Path>,
    as_json: bool,
) -> ExitCode {
    let destination = match data_dir {
        Some(p) if p.is_absolute() => p.to_path_buf(),
        Some(_) => {
            super::print_error_envelope(
                "invalid_request",
                "data-dir must be an absolute path",
                None,
            );
            return ExitCode::from(2);
        }
        None => match apollo_client::profile::default_data_root() {
            Ok(p) => p,
            Err(err) => {
                super::print_error_envelope(err.code(), &err.message(), None);
                return ExitCode::from(2);
            }
        },
    };
    let request = apollo_service::backup::RestoreRequest {
        backup,
        data_dir: &destination,
        workspace_root,
    };
    match apollo_service::backup::restore(&request, None) {
        Ok(report) => {
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string(&report).expect("serialize report")
                );
            } else {
                println!(
                    "Restored profile {} (schema {}): {} files, {} bytes.",
                    report.profile_id, report.schema_version, report.files, report.bytes
                );
                let ws = match report.workspace.state {
                    apollo_core::backup::RestoredWorkspaceState::Restored => "restored",
                    apollo_core::backup::RestoredWorkspaceState::NotIncluded => {
                        "not included; locate or restore it after the first start"
                    }
                    apollo_core::backup::RestoredWorkspaceState::Unselected => "none selected",
                };
                println!("Workspace: {ws}.");
                println!(
                    "Connections needing their credential again: {}. Schedules stay paused.",
                    report.credential_required
                );
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            super::print_error_envelope(
                "profile_restore_refused",
                &err.message,
                Some(json!({ "reason": err.reason.as_str() })),
            );
            super::support_line("profile_restore_refused");
            ExitCode::from(5)
        }
    }
}
