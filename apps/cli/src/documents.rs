//! `apollo-runner workspace …` and `apollo-runner doc …` (documents contract section 8.1).
//! Each command calls the same service route as Desktop and prints its envelope. A runner that
//! does not advertise `features.workspace` (or `features.documents`) is never called.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use apollo_client::connect::ApiClient;
use base64::Engine as _;
use clap::{Args, Subcommand};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[derive(Args, Clone)]
#[group(required = true, multiple = false)]
pub struct TargetArgs {
    /// The portable default `<data_root>\workspace`.
    #[arg(long)]
    portable_default: bool,
    /// An absolute external folder.
    #[arg(long, value_name = "ABSOLUTE_PATH")]
    root: Option<String>,
}

impl TargetArgs {
    fn wire(&self) -> Value {
        match &self.root {
            Some(root) => json!({ "kind": "external", "root": root }),
            None => json!({ "kind": "portable_default" }),
        }
    }
}

#[derive(Subcommand)]
pub enum WorkspaceCommands {
    Status,
    Check {
        #[command(flatten)]
        target: TargetArgs,
    },
    Select {
        #[command(flatten)]
        target: TargetArgs,
        #[arg(long, value_parser = ["create", "reuse"])]
        mode: String,
        #[arg(long)]
        expected_binding_rev: u64,
        #[arg(long)]
        key: String,
    },
    Locate {
        #[arg(long, value_name = "ABSOLUTE_PATH")]
        root: String,
        #[arg(long)]
        expected_binding_rev: u64,
        #[arg(long)]
        key: String,
    },
    Relocate {
        #[command(flatten)]
        target: TargetArgs,
        #[arg(long)]
        expected_binding_rev: u64,
        #[arg(long)]
        key: String,
    },
    Backup {
        #[command(subcommand)]
        action: BackupCommands,
    },
    Restore {
        #[arg(long, value_name = "ABSOLUTE_PATH")]
        backup: String,
        #[command(flatten)]
        target: TargetArgs,
        #[arg(long)]
        expected_binding_rev: u64,
        #[arg(long)]
        key: String,
    },
    Operation {
        id: Uuid,
    },
    Cancel {
        id: Uuid,
    },
}

#[derive(Subcommand)]
pub enum BackupCommands {
    Plan {
        #[arg(long, value_name = "ABSOLUTE_PATH")]
        destination: String,
    },
    Create {
        #[arg(long)]
        plan: Uuid,
        #[arg(long)]
        reviewed_bytes: Option<u64>,
        #[arg(long)]
        key: String,
    },
}

#[derive(Subcommand)]
pub enum DocCommands {
    Collections,
    List {
        #[arg(long)]
        collection: Uuid,
        #[arg(long, conflicts_with = "path")]
        dir: Option<String>,
        #[arg(long)]
        path: Option<String>,
        #[arg(long)]
        cursor: Option<String>,
    },
    Create {
        #[arg(long)]
        collection: Uuid,
        #[arg(long)]
        path: String,
        #[arg(long)]
        file: PathBuf,
        #[arg(long)]
        slug: Option<String>,
        #[arg(long)]
        key: String,
    },
    Show {
        doc: Uuid,
    },
    History {
        doc: Uuid,
        #[arg(long)]
        cursor: Option<String>,
    },
    Revision {
        doc: Uuid,
        revision: u64,
    },
    Content {
        doc: Uuid,
        revision: u64,
        /// Refuse with `revision_mismatch` when the recorded digest differs.
        #[arg(long)]
        sha256: Option<String>,
    },
    Write {
        doc: Uuid,
        #[arg(long)]
        expected_parent: u64,
        #[arg(long)]
        file: PathBuf,
        #[arg(long)]
        key: String,
    },
    Restore {
        doc: Uuid,
        #[arg(long)]
        revision: u64,
        #[arg(long)]
        expected_parent: u64,
        #[arg(long)]
        key: String,
    },
    Edges {
        doc: Uuid,
        #[arg(long, value_parser = ["out", "in"])]
        direction: Option<String>,
    },
}

#[derive(PartialEq, Eq)]
enum Method {
    Get,
    Post,
}

pub struct Call {
    method: Method,
    path: String,
    key: Option<String>,
    body: Option<Value>,
}

impl Call {
    /// A read needs `features.document_reads`; a write needs `features.documents`.
    pub fn feature(&self) -> &'static str {
        if self.method == Method::Get {
            "document_reads"
        } else {
            "documents"
        }
    }
}

pub(crate) fn get(path: String) -> Call {
    Call {
        method: Method::Get,
        path,
        key: None,
        body: None,
    }
}

pub(crate) fn post(path: String, key: Option<String>, body: Option<Value>) -> Call {
    Call {
        method: Method::Post,
        path,
        key,
        body,
    }
}

fn enc(raw: &str) -> String {
    super::urlencoding_encode(raw)
}

fn query(pairs: &[(&str, Option<&str>)]) -> String {
    let parts: Vec<String> = pairs
        .iter()
        .filter_map(|(k, v)| v.map(|v| format!("{k}={}", enc(v))))
        .collect();
    if parts.is_empty() {
        String::new()
    } else {
        format!("?{}", parts.join("&"))
    }
}

/// Reads a Markdown file into the base64 body and digest fields of a write.
fn file_body(file: &Path) -> Result<(String, String), ExitCode> {
    let bytes = std::fs::read(file).map_err(|_| {
        super::print_error_envelope("invalid_request", "the input file could not be read", None);
        ExitCode::from(2)
    })?;
    let digest: String = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok((
        base64::engine::general_purpose::STANDARD.encode(bytes),
        digest,
    ))
}

pub fn workspace_call(cmd: WorkspaceCommands) -> Call {
    match cmd {
        WorkspaceCommands::Status => get("/v1/workspace".into()),
        WorkspaceCommands::Check { target } => post(
            "/v1/workspace/check".into(),
            None,
            Some(json!({ "target": target.wire() })),
        ),
        WorkspaceCommands::Select {
            target,
            mode,
            expected_binding_rev,
            key,
        } => post(
            "/v1/workspace/select".into(),
            Some(key),
            Some(
                json!({ "target": target.wire(), "mode": mode, "expected_binding_rev": expected_binding_rev }),
            ),
        ),
        WorkspaceCommands::Locate {
            root,
            expected_binding_rev,
            key,
        } => post(
            "/v1/workspace/locate".into(),
            Some(key),
            Some(json!({ "root": root, "expected_binding_rev": expected_binding_rev })),
        ),
        WorkspaceCommands::Relocate {
            target,
            expected_binding_rev,
            key,
        } => post(
            "/v1/workspace/relocate".into(),
            Some(key),
            Some(json!({ "target": target.wire(), "expected_binding_rev": expected_binding_rev })),
        ),
        WorkspaceCommands::Backup {
            action: BackupCommands::Plan { destination },
        } => post(
            "/v1/workspace/backup-plans".into(),
            None,
            Some(json!({ "destination_root": destination })),
        ),
        WorkspaceCommands::Backup {
            action:
                BackupCommands::Create {
                    plan,
                    reviewed_bytes,
                    key,
                },
        } => {
            let mut body = json!({ "plan_id": plan });
            if let Some(n) = reviewed_bytes {
                body["reviewed_bytes"] = json!(n);
            }
            post("/v1/workspace/backups".into(), Some(key), Some(body))
        }
        WorkspaceCommands::Restore {
            backup,
            target,
            expected_binding_rev,
            key,
        } => post(
            "/v1/workspace/restore".into(),
            Some(key),
            Some(
                json!({ "backup_root": backup, "target": target.wire(), "expected_binding_rev": expected_binding_rev }),
            ),
        ),
        WorkspaceCommands::Operation { id } => get(format!("/v1/workspace/operations/{id}")),
        WorkspaceCommands::Cancel { id } => {
            post(format!("/v1/workspace/operations/{id}/cancel"), None, None)
        }
    }
}

pub fn doc_call(cmd: DocCommands) -> Result<Call, ExitCode> {
    Ok(match cmd {
        DocCommands::Collections => get("/v1/collections".into()),
        DocCommands::List {
            collection,
            dir,
            path,
            cursor,
        } => get(format!(
            "/v1/collections/{collection}/documents{}",
            query(&[
                ("dir", dir.as_deref()),
                ("path", path.as_deref()),
                ("cursor", cursor.as_deref())
            ])
        )),
        DocCommands::Create {
            collection,
            path,
            file,
            slug,
            key,
        } => {
            let (bytes, sha256) = file_body(&file)?;
            let mut body =
                json!({ "path": path, "encoding": "base64", "bytes": bytes, "sha256": sha256 });
            if let Some(slug) = slug {
                body["slug"] = json!(slug);
            }
            post(
                format!("/v1/collections/{collection}/documents"),
                Some(key),
                Some(body),
            )
        }
        DocCommands::Show { doc } => get(format!("/v1/documents/{doc}")),
        DocCommands::History { doc, cursor } => get(format!(
            "/v1/documents/{doc}/revisions{}",
            query(&[("cursor", cursor.as_deref())])
        )),
        DocCommands::Revision { doc, revision } => {
            get(format!("/v1/documents/{doc}/revisions/{revision}"))
        }
        DocCommands::Content {
            doc,
            revision,
            sha256,
        } => get(format!(
            "/v1/documents/{doc}/revisions/{revision}/content{}",
            query(&[("sha256", sha256.as_deref())])
        )),
        DocCommands::Write {
            doc,
            expected_parent,
            file,
            key,
        } => {
            let (bytes, sha256) = file_body(&file)?;
            post(
                format!("/v1/documents/{doc}/revisions"),
                Some(key),
                Some(
                    json!({ "expected_parent": expected_parent, "encoding": "base64", "bytes": bytes, "sha256": sha256 }),
                ),
            )
        }
        DocCommands::Restore {
            doc,
            revision,
            expected_parent,
            key,
        } => post(
            format!("/v1/documents/{doc}/restore"),
            Some(key),
            Some(json!({ "revision": revision, "expected_parent": expected_parent })),
        ),
        DocCommands::Edges { doc, direction } => get(format!(
            "/v1/documents/{doc}/edges{}",
            query(&[("direction", direction.as_deref())])
        )),
    })
}

/// Sends one call when the runner advertises `feature`, prints the envelope and maps the exit
/// code. Mutations are sent once and never replayed by the client.
pub async fn run(client: &ApiClient, feature: &str, call: Call) -> ExitCode {
    let version = client.negotiated_version();
    match client.capabilities(version).await {
        // A runner that serves document writes serves the reads too (documents 8.1).
        Ok(caps)
            if caps.data.features.get(feature).copied() == Some(true)
                || (feature == "document_reads"
                    && caps.data.features.get("documents").copied() == Some(true)) => {}
        Ok(_) => {
            super::print_error_envelope(
                "capability_unavailable",
                &format!("this runner does not offer {feature} operations yet"),
                Some(json!({ "feature": feature })),
            );
            super::support_line("capability_unavailable");
            return ExitCode::from(5);
        }
        Err(err) => return super::map_client_error(&err),
    }
    let method = match call.method {
        Method::Get => reqwest::Method::GET,
        Method::Post => reqwest::Method::POST,
    };
    let body = call
        .body
        .map(|b| serde_json::to_vec(&b).expect("serialize request"));
    match client
        .raw_at_version(method, &call.path, version, call.key.as_deref(), body)
        .await
    {
        Ok((200, value)) => {
            println!("{value}");
            ExitCode::SUCCESS
        }
        Ok((_, value)) => {
            println!("{value}");
            let code = value["error"]["code"]
                .as_str()
                .unwrap_or("internal_error")
                .to_string();
            super::support_line(&code);
            super::exit_code_for_client_error(&apollo_client::ClientError::api(
                code,
                "service error",
            ))
        }
        Err(err) => super::map_client_error(&err),
    }
}
