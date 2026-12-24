use std::path::PathBuf;
use std::process::ExitCode;

use apollo_client::connect::ApiClient;
use apollo_client::profile;
use apollo_client::watch::WatchItem;
use apollo_core::wire::{
    DataEnvelope, DecisionResponse, ErrorBody, ErrorEnvelopeOuter, RegisterProject, RegisterSource,
    RunState, RunSummaryEnvelope, RunSummaryPageEnvelope, Submit,
};
use clap::{Parser, Subcommand};
use uuid::Uuid;

mod backup;
mod documents;

#[derive(Parser)]
#[command(
    name = "apollo-runner",
    version,
    about = "Apollo v1 runner and CLI",
    long_about = "Apollo v1 runner and CLI. Without --data-dir, the profile root is the `data` directory beside apollo-runner.exe, independent of the working directory or PATH."
)]
struct Cli {
    /// Absolute profile root. Defaults to `data` beside apollo-runner.exe; never falls back.
    #[arg(long, global = true, value_name = "ABSOLUTE_PATH")]
    data_dir: Option<PathBuf>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    Serve,
    Status,
    Capabilities,
    /// Authenticated runner shutdown with process-handle confirmation.
    Shutdown {
        #[arg(long, default_value_t = 30)]
        timeout_secs: u64,
    },
    Submit {
        #[arg(long)]
        project: String,
        #[arg(long)]
        goal: String,
        #[arg(long = "source")]
        sources: Vec<String>,
        #[arg(long)]
        key: String,
        /// Execution profile to run with (protocol 1.1). Omit for the deterministic workflow.
        #[arg(long)]
        profile: Option<String>,
        /// Pin an exact profile revision; requires `--profile`.
        #[arg(long = "profile-revision", requires = "profile")]
        profile_revision: Option<i64>,
        /// Workflow (protocol 1.1): `comparison` (default) or `reviewed_report`.
        #[arg(long)]
        workflow: Option<String>,
        #[command(flatten)]
        report: ReportArgs,
    },
    Show {
        run: Uuid,
    },
    Watch {
        run: Uuid,
        #[arg(long)]
        after: Option<i64>,
    },
    Wait {
        run: Uuid,
    },
    Stop {
        run: Uuid,
    },
    Retry {
        run: Uuid,
        #[arg(long)]
        key: String,
    },
    Decide {
        run: Uuid,
        decision: Uuid,
        #[arg(long, conflicts_with = "deny")]
        option: Option<String>,
        #[arg(long, conflicts_with = "option")]
        deny: bool,
    },
    Artifact {
        run: Uuid,
        reference: Uuid,
    },
    Evidence {
        run: Uuid,
        reference: Uuid,
    },
    Run {
        #[command(subcommand)]
        action: RunCommands,
    },
    Project {
        #[command(subcommand)]
        action: ProjectCommands,
    },
    Source {
        #[command(subcommand)]
        action: SourceCommands,
    },
    Execution {
        #[command(subcommand)]
        action: ExecutionCommands,
    },
    Workspace {
        #[command(subcommand)]
        action: documents::WorkspaceCommands,
    },
    Doc {
        #[command(subcommand)]
        action: documents::DocCommands,
    },
    /// Profile backup through the runner and offline restore (R1.0a).
    Profile {
        #[command(subcommand)]
        action: backup::ProfileDataCommands,
    },
}

/// Reviewed report options; each needs `--workflow reviewed_report`.
#[derive(clap::Args, Default)]
struct ReportArgs {
    /// Writer execution profile.
    #[arg(long)]
    writer: Option<String>,
    #[arg(long = "writer-revision", requires = "writer")]
    writer_revision: Option<i64>,
    /// Reviewer execution profile; must differ from the Writer.
    #[arg(long)]
    reviewer: Option<String>,
    #[arg(long = "reviewer-revision", requires = "reviewer")]
    reviewer_revision: Option<i64>,
    /// Report path under the project's reports collection, such as `q4.md`.
    #[arg(long = "report-path")]
    report_path: Option<String>,
    #[arg(long = "report-slug")]
    report_slug: Option<String>,
    /// Must be 2 when given (one request per step).
    #[arg(long = "max-requests")]
    max_requests: Option<i64>,
    #[arg(long = "max-total-tokens")]
    max_total_tokens: Option<i64>,
    #[arg(long = "max-cost-micros-usd")]
    max_cost_micros_usd: Option<i64>,
}

impl ReportArgs {
    fn any(&self) -> bool {
        self.writer.is_some()
            || self.reviewer.is_some()
            || self.report_path.is_some()
            || self.report_slug.is_some()
            || self.max_total_tokens.is_some()
            || self.max_cost_micros_usd.is_some()
            || self.max_requests.is_some()
    }
}

/// Resolve `--workflow` and its options; `Err` is a usage error (exit 2).
fn workflow_selection(
    workflow: Option<&str>,
    report: ReportArgs,
    profile: bool,
) -> Result<Option<apollo_core::workflows::WorkflowSelection>, String> {
    use apollo_core::workflows::{
        ReportTarget, ReviewedReportSelection, SpendBound, WorkflowSelection,
    };
    match workflow {
        None if report.any() => Err("report options require --workflow reviewed_report".into()),
        None => Ok(None),
        Some("comparison") if report.any() => {
            Err("report options require --workflow reviewed_report".into())
        }
        // Comparison is the default workflow; it keeps the optional `--profile` selection.
        Some("comparison") => Ok(None),
        Some("reviewed_report") if profile => {
            Err("reviewed_report takes --writer and --reviewer, not --profile".into())
        }
        Some("reviewed_report") => {
            let (Some(writer), Some(reviewer), Some(path)) =
                (report.writer, report.reviewer, report.report_path)
            else {
                return Err(
                    "reviewed_report requires --writer, --reviewer and --report-path".into(),
                );
            };
            let selection = ReviewedReportSelection {
                writer: apollo_core::execution::ExecutionSelection {
                    profile_id: writer,
                    profile_revision: report.writer_revision,
                },
                reviewer: apollo_core::execution::ExecutionSelection {
                    profile_id: reviewer,
                    profile_revision: report.reviewer_revision,
                },
                report: ReportTarget {
                    path,
                    slug: report.report_slug,
                },
                spend: SpendBound {
                    max_cost_micros_usd: report.max_cost_micros_usd,
                    max_total_tokens: report.max_total_tokens,
                    max_requests: report.max_requests.unwrap_or(2),
                },
            };
            selection.validate().map_err(|e| e.to_string())?;
            Ok(Some(WorkflowSelection::ReviewedReport(selection)))
        }
        Some(other) => Err(format!("unknown workflow `{other}`")),
    }
}

#[derive(Subcommand)]
enum ExecutionCommands {
    /// Refresh local readiness for a profile (no project or source input).
    Probe { profile: String },
    /// Read the advisory quota observation of a profile's adapter. Changes nothing.
    Quota { profile: String },
    /// Manage execution profiles.
    Profile {
        #[command(subcommand)]
        action: ProfileCommands,
    },
    /// Manage per-project destination approvals.
    Destination {
        #[command(subcommand)]
        action: DestinationCommands,
    },
}

#[derive(Subcommand)]
enum ProfileCommands {
    /// List the active revision of each profile with its readiness freshness. Changes nothing.
    List,
    /// Create or update a profile; identical settings keep the active revision.
    Put {
        profile: String,
        /// Adapter kind, for example `cli:codex`.
        #[arg(long)]
        adapter: String,
        #[arg(long)]
        display_name: Option<String>,
        #[arg(long)]
        role: Option<String>,
        #[arg(long)]
        connection: Option<String>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        budget_scope: Option<String>,
        /// Per-attempt timeout in milliseconds.
        #[arg(long)]
        timeout_ms: Option<i64>,
        #[arg(long)]
        disabled: bool,
    },
}

#[derive(Subcommand)]
enum DestinationCommands {
    /// Approve or revoke one destination for one project.
    Set {
        #[arg(long)]
        project: String,
        #[arg(long)]
        destination: String,
        #[arg(long, conflicts_with = "revoke", required_unless_present = "revoke")]
        approve: bool,
        #[arg(long)]
        revoke: bool,
        #[arg(long)]
        note: Option<String>,
    },
}

#[derive(Subcommand)]
enum RunCommands {
    /// List bounded run summaries (Home/Inbox/History).
    List {
        /// Filter by run state (repeatable or comma-separated).
        #[arg(long = "state")]
        states: Vec<String>,
        #[arg(long = "task-id")]
        task_id: Option<Uuid>,
        #[arg(long = "pending-decisions", default_value_t = false)]
        pending_decisions: bool,
        #[arg(long = "terminal-only", default_value_t = false)]
        terminal_only: bool,
        #[arg(long)]
        limit: Option<i64>,
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Read one run summary by run ID.
    Summary { run: Uuid },
    /// Read a reviewed report step receipt (`write` or `review`).
    Step { run: Uuid, step: String },
}

#[derive(Subcommand)]
enum ProjectCommands {
    Register {
        #[arg(long)]
        project: String,
        #[arg(long)]
        scope_root: String,
        #[arg(long)]
        grant_read: bool,
        #[arg(long)]
        key: String,
    },
    List,
    Show {
        project: String,
    },
    Revoke {
        project: String,
    },
}

#[derive(Subcommand)]
enum SourceCommands {
    Register {
        #[arg(long)]
        project: String,
        #[arg(long)]
        source: String,
        #[arg(long)]
        path: String,
        #[arg(long)]
        grant_read: bool,
        #[arg(long)]
        key: String,
    },
    List {
        #[arg(long)]
        project: String,
    },
    Show {
        #[arg(long)]
        project: String,
        source: String,
    },
    Revoke {
        #[arg(long)]
        project: String,
        source: String,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Commands::Serve => run_serve(cli.data_dir.as_deref()).await,
        Commands::Status => run_status(cli.data_dir.as_deref()).await,
        Commands::Capabilities => run_capabilities(cli.data_dir.as_deref()).await,
        Commands::Shutdown { timeout_secs } => {
            run_shutdown(cli.data_dir.as_deref(), timeout_secs).await
        }
        Commands::Submit {
            project,
            goal,
            sources,
            key,
            profile,
            profile_revision,
            workflow,
            report,
        } => match workflow_selection(workflow.as_deref(), report, profile.is_some()) {
            Err(message) => {
                eprintln!("{message}");
                Ok(ExitCode::from(2))
            }
            Ok(workflow) => {
                run_submit(
                    cli.data_dir.as_deref(),
                    &project,
                    &goal,
                    &sources,
                    &key,
                    profile.map(|profile_id| apollo_core::execution::ExecutionSelection {
                        profile_id,
                        profile_revision,
                    }),
                    workflow,
                )
                .await
            }
        },
        Commands::Execution { action } => match action {
            ExecutionCommands::Probe { profile } => {
                run_execution_probe(cli.data_dir.as_deref(), &profile).await
            }
            ExecutionCommands::Quota { profile } => {
                run_execution_quota(cli.data_dir.as_deref(), &profile).await
            }
            ExecutionCommands::Profile {
                action: ProfileCommands::List,
            } => run_profile_list(cli.data_dir.as_deref()).await,
            ExecutionCommands::Profile {
                action:
                    ProfileCommands::Put {
                        profile,
                        adapter,
                        display_name,
                        role,
                        connection,
                        model,
                        budget_scope,
                        timeout_ms,
                        disabled,
                    },
            } => match apollo_core::execution::AdapterKind::parse(&adapter) {
                None => {
                    eprintln!("invalid_request: unknown adapter kind");
                    Ok(ExitCode::from(2))
                }
                Some(adapter_kind) => {
                    let req = apollo_core::execution::PutExecutionProfile {
                        adapter_kind,
                        display_name,
                        role_label: role,
                        connection_id: connection,
                        requested_model: model,
                        budget_scope,
                        bounds: timeout_ms.map(|timeout_ms| {
                            apollo_core::execution::ProfileBounds {
                                timeout_ms,
                                ..Default::default()
                            }
                        }),
                        enabled: Some(!disabled),
                    };
                    run_profile_put(cli.data_dir.as_deref(), &profile, &req).await
                }
            },
            ExecutionCommands::Destination {
                action:
                    DestinationCommands::Set {
                        project,
                        destination,
                        approve,
                        revoke: _,
                        note,
                    },
            } => {
                let req = apollo_core::execution::PutDestinationApproval {
                    approved: approve,
                    data_controls_note: note,
                };
                run_destination_set(cli.data_dir.as_deref(), &project, &destination, &req).await
            }
        },
        Commands::Show { run } => run_show(cli.data_dir.as_deref(), run).await,
        Commands::Watch { run, after } => run_watch(cli.data_dir.as_deref(), run, after).await,
        Commands::Wait { run } => run_wait(cli.data_dir.as_deref(), run).await,
        Commands::Stop { run } => run_stop(cli.data_dir.as_deref(), run).await,
        Commands::Retry { run, key } => run_retry(cli.data_dir.as_deref(), run, &key).await,
        Commands::Decide {
            run,
            decision,
            option,
            deny,
        } => run_decide(cli.data_dir.as_deref(), run, decision, option, deny).await,
        Commands::Artifact { run, reference } => {
            run_artifact(cli.data_dir.as_deref(), run, reference).await
        }
        Commands::Evidence { run, reference } => {
            run_evidence(cli.data_dir.as_deref(), run, reference).await
        }
        Commands::Run { action } => match action {
            RunCommands::List {
                states,
                task_id,
                pending_decisions,
                terminal_only,
                limit,
                cursor,
            } => {
                run_run_list(
                    cli.data_dir.as_deref(),
                    &states,
                    task_id,
                    pending_decisions,
                    terminal_only,
                    limit,
                    cursor.as_deref(),
                )
                .await
            }
            RunCommands::Summary { run } => run_run_summary(cli.data_dir.as_deref(), run).await,
            RunCommands::Step { run, step } => {
                run_run_step(cli.data_dir.as_deref(), run, &step).await
            }
        },

        Commands::Project { action } => match action {
            ProjectCommands::Register {
                project,
                scope_root,
                grant_read,
                key,
            } => {
                run_project_register(
                    cli.data_dir.as_deref(),
                    &project,
                    &scope_root,
                    grant_read,
                    &key,
                )
                .await
            }
            ProjectCommands::List => run_project_list(cli.data_dir.as_deref()).await,
            ProjectCommands::Show { project } => {
                run_project_show(cli.data_dir.as_deref(), &project).await
            }
            ProjectCommands::Revoke { project } => {
                run_project_revoke(cli.data_dir.as_deref(), &project).await
            }
        },
        Commands::Source { action } => match action {
            SourceCommands::Register {
                project,
                source,
                path,
                grant_read,
                key,
            } => {
                run_source_register(
                    cli.data_dir.as_deref(),
                    &project,
                    &source,
                    &path,
                    grant_read,
                    &key,
                )
                .await
            }
            SourceCommands::List { project } => {
                run_source_list(cli.data_dir.as_deref(), &project).await
            }
            SourceCommands::Show { project, source } => {
                run_source_show(cli.data_dir.as_deref(), &project, &source).await
            }
            SourceCommands::Revoke { project, source } => {
                run_source_revoke(cli.data_dir.as_deref(), &project, &source).await
            }
        },
        Commands::Workspace { action } => {
            let call = documents::workspace_call(action);
            run_documents(cli.data_dir.as_deref(), "workspace", Ok(call)).await
        }
        Commands::Doc { action } => {
            let call = documents::doc_call(action);
            let feature = call.as_ref().map_or("documents", documents::Call::feature);
            run_documents(cli.data_dir.as_deref(), feature, call).await
        }
        Commands::Profile { action } => match action {
            backup::ProfileDataCommands::Backup { action } => {
                let call = backup::backup_call(action);
                run_documents(cli.data_dir.as_deref(), "profile_backup", Ok(call)).await
            }
            backup::ProfileDataCommands::Restore {
                backup: folder,
                workspace_root,
                json,
            } => Ok(backup::run_restore(
                cli.data_dir.as_deref(),
                &folder,
                workspace_root.as_deref(),
                json,
            )),
        },
    };
    match result {
        Ok(code) => code,
        Err(_) => {
            support_line("internal_error");
            ExitCode::from(10)
        }
    }
}

async fn connect(
    data_dir: Option<&std::path::Path>,
) -> Result<(std::path::PathBuf, ApiClient), ExitCode> {
    let root = match profile::resolve_data_root(data_dir) {
        Ok(root) => root,
        Err(err) => return Err(map_client_error(&err)),
    };
    let client = match ApiClient::connect(&root).await {
        Ok(client) => client,
        Err(err) => return Err(map_client_error(&err)),
    };
    Ok((root, client))
}

async fn run_documents(
    data_dir: Option<&std::path::Path>,
    feature: &str,
    call: Result<documents::Call, ExitCode>,
) -> anyhow::Result<ExitCode> {
    let call = match call {
        Ok(call) => call,
        Err(code) => return Ok(code),
    };
    let (_root, client) = match connect(data_dir).await {
        Ok(v) => v,
        Err(code) => return Ok(code),
    };
    Ok(documents::run(&client, feature, call).await)
}

async fn run_serve(data_dir: Option<&std::path::Path>) -> anyhow::Result<ExitCode> {
    let root = match profile::resolve_data_root(data_dir) {
        Ok(root) => root,
        Err(err) => {
            print_error_envelope(err.code(), &err.message(), err.details().cloned());
            return Ok(map_client_error(&err));
        }
    };
    if let Err(err) = apollo_service::serve_foreground(&root).await {
        let code = service_error_code(&err);
        print_error_envelope(code, &err.to_string(), None);
        return Ok(map_service_error(&err));
    }
    Ok(ExitCode::SUCCESS)
}

async fn run_shutdown(
    data_dir: Option<&std::path::Path>,
    timeout_secs: u64,
) -> anyhow::Result<ExitCode> {
    let root = match profile::resolve_data_root(data_dir) {
        Ok(root) => root,
        Err(err) => {
            print_error_envelope(err.code(), &err.message(), err.details().cloned());
            return Ok(exit_code_for_client_error(&err));
        }
    };
    let client = match ApiClient::connect(&root).await {
        Ok(client) => client,
        Err(err) => {
            print_client_error_envelope(&err);
            return Ok(exit_code_for_client_error(&err));
        }
    };
    match apollo_client::process::shutdown_runner_with_wait(
        &client,
        apollo_client::process::shutdown_wait_duration(timeout_secs),
    )
    .await
    {
        Ok(env) => {
            println!("{}", serde_json::to_string(&env)?);
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => {
            print_client_error_envelope(&err);
            Ok(map_client_error(&err))
        }
    }
}

async fn run_status(data_dir: Option<&std::path::Path>) -> anyhow::Result<ExitCode> {
    let (_root, client) = match connect(data_dir).await {
        Ok(v) => v,
        Err(code) => return Ok(code),
    };
    let status = match client.status().await {
        Ok(status) => status,
        Err(err) => return Ok(map_client_error(&err)),
    };
    println!("{}", serde_json::to_string(&status)?);
    Ok(ExitCode::SUCCESS)
}

async fn run_capabilities(data_dir: Option<&std::path::Path>) -> anyhow::Result<ExitCode> {
    let (_root, client) = match connect(data_dir).await {
        Ok(v) => v,
        Err(code) => return Ok(code),
    };
    let version = client.negotiated_version();
    let caps = match client.capabilities(version).await {
        Ok(caps) => caps,
        Err(err) => return Ok(map_client_error(&err)),
    };
    println!("{}", serde_json::to_string(&caps)?);
    Ok(ExitCode::SUCCESS)
}

async fn run_submit(
    data_dir: Option<&std::path::Path>,
    project: &str,
    goal: &str,
    sources: &[String],
    key: &str,
    selection: Option<apollo_core::execution::ExecutionSelection>,
    workflow: Option<apollo_core::workflows::WorkflowSelection>,
) -> anyhow::Result<ExitCode> {
    let (_root, client) = match connect(data_dir).await {
        Ok(v) => v,
        Err(code) => return Ok(code),
    };
    let submit = Submit {
        project_id: project.to_string(),
        goal: goal.to_string(),
        source_ids: sources.to_vec(),
    };
    let result = match (&selection, &workflow) {
        (_, Some(workflow)) => client.submit_task_workflow(key, &submit, workflow).await,
        (Some(selection), None) => client.submit_task_selected(key, &submit, selection).await,
        (None, None) => client.submit_task(key, &submit).await,
    };
    match result {
        Ok(env) => {
            println!("{}", serde_json::to_string(&env)?);
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => Ok(map_client_error(&err)),
    }
}

async fn run_execution_probe(
    data_dir: Option<&std::path::Path>,
    profile: &str,
) -> anyhow::Result<ExitCode> {
    let (_root, client) = match connect(data_dir).await {
        Ok(v) => v,
        Err(code) => return Ok(code),
    };
    match client.probe_profile(profile).await {
        Ok(env) => {
            println!("{}", serde_json::to_string(&env)?);
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => Ok(map_client_error(&err)),
    }
}

async fn run_execution_quota(
    data_dir: Option<&std::path::Path>,
    profile: &str,
) -> anyhow::Result<ExitCode> {
    let (_root, client) = match connect(data_dir).await {
        Ok(v) => v,
        Err(code) => return Ok(code),
    };
    match client.get_profile_quota(profile).await {
        Ok(env) => {
            println!("{}", serde_json::to_string(&env)?);
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => Ok(map_client_error(&err)),
    }
}

async fn run_profile_list(data_dir: Option<&std::path::Path>) -> anyhow::Result<ExitCode> {
    let (_root, client) = match connect(data_dir).await {
        Ok(v) => v,
        Err(code) => return Ok(code),
    };
    match client.list_execution_profiles().await {
        Ok(env) => {
            println!("{}", serde_json::to_string(&env)?);
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => Ok(map_client_error(&err)),
    }
}

async fn run_profile_put(
    data_dir: Option<&std::path::Path>,
    profile: &str,
    req: &apollo_core::execution::PutExecutionProfile,
) -> anyhow::Result<ExitCode> {
    let (_root, client) = match connect(data_dir).await {
        Ok(v) => v,
        Err(code) => return Ok(code),
    };
    match client.put_execution_profile(profile, req).await {
        Ok(env) => {
            println!("{}", serde_json::to_string(&env)?);
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => Ok(map_client_error(&err)),
    }
}

async fn run_destination_set(
    data_dir: Option<&std::path::Path>,
    project: &str,
    destination: &str,
    req: &apollo_core::execution::PutDestinationApproval,
) -> anyhow::Result<ExitCode> {
    let (_root, client) = match connect(data_dir).await {
        Ok(v) => v,
        Err(code) => return Ok(code),
    };
    match client
        .set_destination_approval(project, destination, req)
        .await
    {
        Ok(env) => {
            println!("{}", serde_json::to_string(&env)?);
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => Ok(map_client_error(&err)),
    }
}

async fn run_show(data_dir: Option<&std::path::Path>, run_id: Uuid) -> anyhow::Result<ExitCode> {
    let (_root, client) = match connect(data_dir).await {
        Ok(v) => v,
        Err(code) => return Ok(code),
    };
    match client.get_run(run_id).await {
        Ok(env) => {
            println!("{}", serde_json::to_string(&env)?);
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => Ok(map_client_error(&err)),
    }
}

async fn run_watch(
    data_dir: Option<&std::path::Path>,
    run_id: Uuid,
    after: Option<i64>,
) -> anyhow::Result<ExitCode> {
    let (_root, client) = match connect(data_dir).await {
        Ok(v) => v,
        Err(code) => return Ok(code),
    };
    let mut watcher = client.watch_run(run_id, after);
    loop {
        match watcher.next_item().await {
            Ok(Some(item)) => {
                if let WatchItem::Event(ev) = item {
                    println!("{}", serde_json::to_string(&DataEnvelope { data: ev })?);
                }
            }
            Ok(None) => break,
            Err(err) => return Ok(map_client_error(&err)),
        }
    }
    Ok(ExitCode::SUCCESS)
}

async fn run_wait(data_dir: Option<&std::path::Path>, run_id: Uuid) -> anyhow::Result<ExitCode> {
    let (_root, client) = match connect(data_dir).await {
        Ok(v) => v,
        Err(code) => return Ok(code),
    };
    match client.wait_for_run(run_id).await {
        Ok(snap) => {
            let state = snap.state;
            println!("{}", serde_json::to_string(&DataEnvelope { data: snap })?);
            Ok(wait_exit_code(&state))
        }
        Err(err) => Ok(map_client_error(&err)),
    }
}

async fn run_stop(data_dir: Option<&std::path::Path>, run_id: Uuid) -> anyhow::Result<ExitCode> {
    let (_root, client) = match connect(data_dir).await {
        Ok(v) => v,
        Err(code) => return Ok(code),
    };
    match client.stop_run(run_id).await {
        Ok(env) => {
            println!("{}", serde_json::to_string(&env)?);
            Ok(ExitCode::SUCCESS)
        }
        Err(err) if err.code() == "already_terminal" => {
            if let Some(snap) = err.already_terminal_snapshot() {
                println!("{}", serde_json::to_string(&DataEnvelope { data: snap })?);
            }
            Ok(map_client_error(&err))
        }
        Err(err) => Ok(map_client_error(&err)),
    }
}

async fn run_retry(
    data_dir: Option<&std::path::Path>,
    run_id: Uuid,
    key: &str,
) -> anyhow::Result<ExitCode> {
    let (_root, client) = match connect(data_dir).await {
        Ok(v) => v,
        Err(code) => return Ok(code),
    };
    match client.retry_run(run_id, key).await {
        Ok(env) => {
            println!("{}", serde_json::to_string(&env)?);
            Ok(ExitCode::SUCCESS)
        }
        Err(err) if err.code() == "already_terminal" => {
            if let Some(snap) = err.already_terminal_snapshot() {
                println!("{}", serde_json::to_string(&DataEnvelope { data: snap })?);
            }
            Ok(map_client_error(&err))
        }
        Err(err) => Ok(map_client_error(&err)),
    }
}

async fn run_decide(
    data_dir: Option<&std::path::Path>,
    run_id: Uuid,
    decision_id: Uuid,
    option: Option<String>,
    deny: bool,
) -> anyhow::Result<ExitCode> {
    let response = match (option, deny) {
        (Some(option_id), false) => DecisionResponse::Select {
            action: "select".into(),
            option_id,
        },
        (None, true) => DecisionResponse::Deny {
            action: "deny".into(),
        },
        _ => {
            eprintln!("invalid_request: decide requires exactly one of --option <ID> or --deny");
            return Ok(ExitCode::from(2));
        }
    };
    let (_root, client) = match connect(data_dir).await {
        Ok(v) => v,
        Err(code) => return Ok(code),
    };
    match client.decide(run_id, decision_id, &response).await {
        Ok(env) => {
            println!("{}", serde_json::to_string(&env)?);
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => Ok(map_client_error(&err)),
    }
}

async fn run_artifact(
    data_dir: Option<&std::path::Path>,
    run_id: Uuid,
    ref_id: Uuid,
) -> anyhow::Result<ExitCode> {
    let (_root, client) = match connect(data_dir).await {
        Ok(v) => v,
        Err(code) => return Ok(code),
    };
    match client.get_artifact(run_id, ref_id).await {
        Ok(env) => {
            println!("{}", serde_json::to_string(&env)?);
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => Ok(map_client_error(&err)),
    }
}

async fn run_evidence(
    data_dir: Option<&std::path::Path>,
    run_id: Uuid,
    ref_id: Uuid,
) -> anyhow::Result<ExitCode> {
    let (_root, client) = match connect(data_dir).await {
        Ok(v) => v,
        Err(code) => return Ok(code),
    };
    match client.get_evidence(run_id, ref_id).await {
        Ok(env) => {
            println!("{}", serde_json::to_string(&env)?);
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => Ok(map_client_error(&err)),
    }
}

async fn run_project_register(
    data_dir: Option<&std::path::Path>,
    project: &str,
    scope_root: &str,
    grant_read: bool,
    key: &str,
) -> anyhow::Result<ExitCode> {
    let (_root, client) = match connect(data_dir).await {
        Ok(v) => v,
        Err(code) => return Ok(code),
    };
    let req = RegisterProject {
        project_id: project.to_string(),
        scope_root: scope_root.to_string(),
        grant_read,
    };
    match client.register_project(key, &req).await {
        Ok(env) => {
            println!("{}", serde_json::to_string(&env)?);
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => Ok(map_client_error(&err)),
    }
}

fn urlencoding_encode(raw: &str) -> String {
    let mut out = String::new();
    for b in raw.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

async fn run_run_list(
    data_dir: Option<&std::path::Path>,
    states: &[String],
    task_id: Option<Uuid>,
    pending_decisions: bool,
    terminal_only: bool,
    limit: Option<i64>,
    cursor: Option<&str>,
) -> anyhow::Result<ExitCode> {
    let (_root, client) = match connect(data_dir).await {
        Ok(v) => v,
        Err(code) => return Ok(code),
    };
    let mut parts = Vec::new();
    let mut state_tokens = Vec::new();
    for state in states {
        for token in state.split(',') {
            let token = token.trim();
            if !token.is_empty() {
                state_tokens.push(token.to_string());
            }
        }
    }
    if !state_tokens.is_empty() {
        parts.push(format!(
            "state={}",
            urlencoding_encode(&state_tokens.join(","))
        ));
    }
    if let Some(task_id) = task_id {
        parts.push(format!("task_id={task_id}"));
    }
    if pending_decisions {
        parts.push("pending_decisions=true".into());
    }
    if terminal_only {
        parts.push("terminal_only=true".into());
    }
    if let Some(limit) = limit {
        parts.push(format!("limit={limit}"));
    }
    if let Some(cursor) = cursor {
        parts.push(format!("cursor={}", urlencoding_encode(cursor)));
    }
    let query = parts.join("&");
    match client.list_run_summaries(&query).await {
        Ok(env) => {
            let _: &RunSummaryPageEnvelope = &env;
            println!("{}", serde_json::to_string(&env)?);
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => Ok(map_client_error(&err)),
    }
}

async fn run_run_summary(
    data_dir: Option<&std::path::Path>,
    run: Uuid,
) -> anyhow::Result<ExitCode> {
    let (_root, client) = match connect(data_dir).await {
        Ok(v) => v,
        Err(code) => return Ok(code),
    };
    match client.get_run_summary(run).await {
        Ok(env) => {
            let _: &RunSummaryEnvelope = &env;
            println!("{}", serde_json::to_string(&env)?);
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => Ok(map_client_error(&err)),
    }
}

async fn run_run_step(
    data_dir: Option<&std::path::Path>,
    run: Uuid,
    step: &str,
) -> anyhow::Result<ExitCode> {
    let step = match step {
        "write" => apollo_core::workflows::StepName::Write,
        "review" => apollo_core::workflows::StepName::Review,
        other => {
            eprintln!("unknown step `{other}`; expected `write` or `review`");
            return Ok(ExitCode::from(2));
        }
    };
    let (_root, client) = match connect(data_dir).await {
        Ok(v) => v,
        Err(code) => return Ok(code),
    };
    match client.get_run_step(run, step).await {
        Ok(env) => {
            println!("{}", serde_json::to_string(&env)?);
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => Ok(map_client_error(&err)),
    }
}

async fn run_project_list(data_dir: Option<&std::path::Path>) -> anyhow::Result<ExitCode> {
    let (_root, client) = match connect(data_dir).await {
        Ok(v) => v,
        Err(code) => return Ok(code),
    };
    match client.list_projects().await {
        Ok(env) => {
            println!("{}", serde_json::to_string(&env)?);
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => Ok(map_client_error(&err)),
    }
}

async fn run_project_show(
    data_dir: Option<&std::path::Path>,
    project: &str,
) -> anyhow::Result<ExitCode> {
    let (_root, client) = match connect(data_dir).await {
        Ok(v) => v,
        Err(code) => return Ok(code),
    };
    match client.get_project(project).await {
        Ok(env) => {
            println!("{}", serde_json::to_string(&env)?);
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => Ok(map_client_error(&err)),
    }
}

async fn run_project_revoke(
    data_dir: Option<&std::path::Path>,
    project: &str,
) -> anyhow::Result<ExitCode> {
    let (_root, client) = match connect(data_dir).await {
        Ok(v) => v,
        Err(code) => return Ok(code),
    };
    match client.revoke_project(project).await {
        Ok(env) => {
            println!("{}", serde_json::to_string(&env)?);
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => Ok(map_client_error(&err)),
    }
}

async fn run_source_register(
    data_dir: Option<&std::path::Path>,
    project: &str,
    source: &str,
    path: &str,
    grant_read: bool,
    key: &str,
) -> anyhow::Result<ExitCode> {
    let (_root, client) = match connect(data_dir).await {
        Ok(v) => v,
        Err(code) => return Ok(code),
    };
    let req = RegisterSource {
        source_id: source.to_string(),
        path: path.to_string(),
        grant_read,
    };
    match client.register_source(project, key, &req).await {
        Ok(env) => {
            println!("{}", serde_json::to_string(&env)?);
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => Ok(map_client_error(&err)),
    }
}

async fn run_source_list(
    data_dir: Option<&std::path::Path>,
    project: &str,
) -> anyhow::Result<ExitCode> {
    let (_root, client) = match connect(data_dir).await {
        Ok(v) => v,
        Err(code) => return Ok(code),
    };
    match client.list_sources(project).await {
        Ok(env) => {
            println!("{}", serde_json::to_string(&env)?);
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => Ok(map_client_error(&err)),
    }
}

async fn run_source_show(
    data_dir: Option<&std::path::Path>,
    project: &str,
    source: &str,
) -> anyhow::Result<ExitCode> {
    let (_root, client) = match connect(data_dir).await {
        Ok(v) => v,
        Err(code) => return Ok(code),
    };
    match client.get_source(project, source).await {
        Ok(env) => {
            println!("{}", serde_json::to_string(&env)?);
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => Ok(map_client_error(&err)),
    }
}

async fn run_source_revoke(
    data_dir: Option<&std::path::Path>,
    project: &str,
    source: &str,
) -> anyhow::Result<ExitCode> {
    let (_root, client) = match connect(data_dir).await {
        Ok(v) => v,
        Err(code) => return Ok(code),
    };
    match client.revoke_source(project, source).await {
        Ok(env) => {
            println!("{}", serde_json::to_string(&env)?);
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => Ok(map_client_error(&err)),
    }
}

fn wait_exit_code(state: &RunState) -> ExitCode {
    match state {
        RunState::Succeeded => ExitCode::SUCCESS,
        RunState::WaitingForInput => ExitCode::from(6),
        RunState::Failed => ExitCode::from(7),
        RunState::Cancelled => ExitCode::from(8),
        RunState::Interrupted => ExitCode::from(9),
        _ => ExitCode::from(10),
    }
}

fn exit_code_for_client_error(err: &apollo_client::ClientError) -> ExitCode {
    match err.code() {
        "invalid_request" | "invalid_cursor" | "workspace_root_invalid" => ExitCode::from(2),
        "profile_locked"
        | "profile_acl_unsafe"
        | "profile_path_reparse_point"
        | "profile_owner_mismatch"
        | "profile_identity_missing"
        | "profile_path_missing"
        | "discovery_unreadable"
        | "transport_interrupted"
        | "service_unavailable"
        | "service_draining"
        | "shutdown_unconfirmed" => ExitCode::from(3),
        "invalid_credential"
        | "instance_mismatch"
        | "invalid_host"
        | "origin_not_allowed"
        | "grant_revoked"
        | "destination_not_approved"
        | "not_signed_in"
        | "auth_status_unknown"
        | "scope_escape"
        | "protocol_major_incompatible"
        | "protocol_minor_unsupported" => ExitCode::from(4),
        "not_found"
        | "idempotency_conflict"
        | "already_exists"
        | "cursor_expired"
        | "evidence_unavailable"
        | "stale_attempt"
        | "run_already_active"
        | "already_terminal"
        | "reconciliation_required"
        | "decision_conflict"
        | "decision_closed"
        | "capability_unavailable"
        | "profile_not_found"
        | "profile_disabled"
        | "profile_revision_mismatch"
        | "execution_binding_changed"
        | "readiness_unknown"
        | "readiness_stale"
        | "control_unverified"
        | "usage_cap_reached"
        | "concurrency_limit_reached"
        | "workspace_unselected"
        | "workspace_unavailable"
        | "workspace_busy"
        | "workspace_already_selected"
        | "binding_conflict"
        | "workspace_mismatch"
        | "workspace_foreign"
        | "operation_committed"
        | "backup_plan_stale"
        | "backup_busy"
        | "profile_restore_refused"
        | "backup_incompatible"
        | "revision_conflict"
        | "path_occupied"
        | "revision_mismatch"
        | "revision_unavailable"
        | "user_section_modified" => ExitCode::from(5),
        "internal_error" | "shutdown_failed" => ExitCode::from(10),
        _ => ExitCode::from(3),
    }
}

fn map_client_error(err: &apollo_client::ClientError) -> ExitCode {
    support_line(err.code());
    exit_code_for_client_error(err)
}

fn print_client_error_envelope(err: &apollo_client::ClientError) {
    print_error_envelope(err.code(), &err.message(), err.details().cloned());
}

fn print_error_envelope(code: &str, message: &str, details: Option<serde_json::Value>) {
    let body = ErrorEnvelopeOuter {
        error: ErrorBody {
            code: code.into(),
            message: message.into(),
            details: details.unwrap_or_else(|| serde_json::json!({})),
        },
    };
    println!(
        "{}",
        serde_json::to_string(&body).expect("serialize error envelope")
    );
}

fn service_error_code(err: &anyhow::Error) -> &'static str {
    let text = err.to_string();
    if text.contains("invalid_request") {
        "invalid_request"
    } else if text.contains("profile_locked") {
        "profile_locked"
    } else {
        "service_unavailable"
    }
}

fn map_service_error(err: &anyhow::Error) -> ExitCode {
    let code = service_error_code(err);
    support_line(code);
    if code == "invalid_request" {
        ExitCode::from(2)
    } else {
        ExitCode::from(3)
    }
}

/// One stderr line for a support request: the typed code and fixed text. Client, service and OS
/// error text can name paths, so it stays out (O1.3). Stdout envelopes keep their contract.
fn support_line(code: &str) {
    let code = safe_code(code);
    eprintln!("{code}: {}", support_message(code));
}

fn safe_code(code: &str) -> &str {
    let typed = (1..=64).contains(&code.len())
        && code.as_bytes()[0].is_ascii_lowercase()
        && code
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    if typed {
        code
    } else {
        "unrecognized"
    }
}

fn support_message(code: &str) -> &'static str {
    match code {
        "invalid_request" | "invalid_cursor" => "The request is not valid.",
        "profile_locked" => "Another Apollo runner already uses this data folder.",
        code if code.starts_with("profile_") => "The Apollo data folder could not be used.",
        "service_unavailable" | "discovery_unreadable" | "transport_interrupted" => {
            "The Apollo runner is not available."
        }
        "service_draining" => "The Apollo runner is stopping.",
        "invalid_credential" | "instance_mismatch" | "invalid_host" | "origin_not_allowed" => {
            "The Apollo runner did not accept this connection."
        }
        "protocol_major_incompatible" | "protocol_minor_unsupported" => {
            "This apollo-runner.exe and the runner use different protocol versions."
        }
        "grant_revoked" => "Access to this project or note has been revoked.",
        "scope_escape" => "The path is outside the authorized folder.",
        "not_found" => "Nothing matches this identifier.",
        "already_terminal" => "The attempt has already finished.",
        "shutdown_unconfirmed" => "The runner accepted shutdown but has not exited yet.",
        "shutdown_failed" => "The runner exited with an error after shutdown.",
        "internal_error" => "Apollo reported an internal error.",
        "capability_unavailable" => "This runner does not offer this feature yet.",
        "workspace_root_invalid" => "The folder cannot be used as an Apollo workspace.",
        "workspace_unselected" => "No Apollo workspace has been chosen yet.",
        "workspace_unavailable" => "The Apollo workspace folder is not available.",
        "workspace_busy" => "Another workspace operation is running.",
        "workspace_already_selected" | "binding_conflict" => {
            "The workspace changed since it was last read. Check its status and try again."
        }
        "workspace_mismatch" | "workspace_foreign" => {
            "This folder belongs to a different Apollo workspace."
        }
        "operation_committed" => "The operation has already committed and cannot be cancelled.",
        "backup_plan_stale" => "The backup plan is out of date. Create a new plan.",
        "backup_incompatible" => "This backup cannot be restored here.",
        "revision_conflict" => "The document changed since it was read.",
        "path_occupied" => "Another document already uses this path.",
        "revision_mismatch" => "The revision content does not match its recorded digest.",
        "revision_unavailable" => "This revision's content is not available.",
        _ => "See the error code.",
    }
}
