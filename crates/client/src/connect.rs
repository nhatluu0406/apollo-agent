use std::sync::{Arc, Mutex};

use apollo_core::protocol::{negotiate_range, Version, PROTOCOL_RANGE};
use apollo_core::provisioning::validate_opaque_id;
use apollo_core::wire::{
    AdmissionEnvelope, CapabilitiesEnvelope, ContentEnvelope, DecisionReceiptEnvelope,
    DecisionResponse, Discovery, GrantRevocationEnvelope, ProjectListEnvelope,
    ProjectRecordEnvelope, ProjectRegistrationEnvelope, RegisterProject, RegisterSource, RunState,
    RunSummaryEnvelope, RunSummaryPageEnvelope, ShutdownAckEnvelope, Snapshot, SnapshotEnvelope,
    SourceListEnvelope, SourceRecordEnvelope, SourceRegistrationEnvelope, StatusEnvelope, Submit,
};
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HOST};
use uuid::Uuid;

use crate::error::ClientError;
use crate::profile;
use crate::watch::{EventStream, RunWatcher, WatchItem};

const CLIENT_RANGE: apollo_core::protocol::Range = PROTOCOL_RANGE;

#[derive(Clone)]
pub struct ApiClient {
    state: Arc<Mutex<ClientState>>,
}

/// Pinned authenticated client transport for a single shutdown POST attempt.
#[doc(hidden)]
pub struct ShutdownTransportPin {
    pub profile_id: uuid::Uuid,
    pub instance_id: uuid::Uuid,
    pub pid: u32,
    state: ClientState,
}

struct ClientState {
    inner: reqwest::Client,
    discovery: Discovery,
    data_root: std::path::PathBuf,
    negotiated: Version,
    rediscovery_used: bool,
    rediscovery_attempts: usize,
}

impl ApiClient {
    pub async fn connect(data_root: &std::path::Path) -> Result<Self, ClientError> {
        let discovery = profile::read_discovery(data_root)?;
        // A runner that was killed, or stopped by a reboot, leaves its discovery file behind. On
        // Windows a connect to its closed loopback port takes about 2 s, so a gone process fails
        // at once with the code a refused connect has.
        if crate::process::process_gone(discovery.pid) {
            return Err(ClientError::api(
                "transport_interrupted",
                "the runner named by discovery is not running",
            ));
        }
        Self::bootstrap(data_root, discovery).await
    }

    pub async fn from_discovery(
        data_root: &std::path::Path,
        discovery: Discovery,
    ) -> Result<Self, ClientError> {
        profile::validate_discovery_tuple(&discovery)?;
        Self::bootstrap(data_root, discovery).await
    }

    async fn bootstrap(
        data_root: &std::path::Path,
        discovery: Discovery,
    ) -> Result<Self, ClientError> {
        let inner = build_reqwest_client(&discovery)?;
        let mut state = ClientState {
            inner,
            discovery: discovery.clone(),
            data_root: data_root.to_path_buf(),
            negotiated: apollo_core::protocol::PROTOCOL_VERSION,
            rediscovery_used: false,
            rediscovery_attempts: 0,
        };
        let status: StatusEnvelope = send_with_state(&state, "/v1/status", None).await?;
        Self::verify_status_ids(&discovery, &status)?;
        state.negotiated =
            negotiate_range(CLIENT_RANGE, status.data.protocol_range).map_err(|e| {
                use apollo_core::protocol::NegotiationError::{
                    MajorIncompatible, MinorUnsupported,
                };
                let (code, message) = match e {
                    MajorIncompatible => {
                        ("protocol_major_incompatible", "protocol major incompatible")
                    }
                    MinorUnsupported => {
                        ("protocol_minor_unsupported", "protocol minor unsupported")
                    }
                };
                // From the authenticated status of the discovered instance, so a caller can name
                // the runner it rejected.
                let details = serde_json::json!({
                    "service_version": status.data.service_version,
                    "protocol_range": status.data.protocol_range,
                    "schema_version": status.data.schema_version,
                });
                ClientError::api_with_details(code, message, details)
            })?;
        Ok(Self {
            state: Arc::new(Mutex::new(state)),
        })
    }

    pub async fn status(&self) -> Result<StatusEnvelope, ClientError> {
        let status: StatusEnvelope = self.get_json("/v1/status").await?;
        let discovery = self.state.lock().unwrap().discovery.clone();
        Self::verify_status_ids(&discovery, &status)?;
        Ok(status)
    }

    /// Requests authenticated runner shutdown via `POST /v1/service/shutdown`.
    ///
    /// Uses the mutation path: on transport loss, performs at most one same-profile rediscovery,
    /// never automatically resends, and returns `transport_interrupted`.
    pub async fn shutdown(&self) -> Result<ShutdownAckEnvelope, ClientError> {
        let state = self.state.lock().unwrap().clone_state();
        match post_empty_with_state(&state, "/v1/service/shutdown", None).await {
            Ok(env) => Ok(env),
            Err(err) if Self::rediscovery_eligible(&err) => {
                Err(self.handle_mutation_transport_loss(err).await)
            }
            Err(err) => Err(err),
        }
    }

    /// Snapshot of authenticated transport for one shutdown attempt (no live rediscovery on send).
    #[doc(hidden)]
    pub fn pin_shutdown_transport(&self) -> ShutdownTransportPin {
        let guard = self.state.lock().unwrap();
        let discovery = guard.discovery.clone();
        ShutdownTransportPin {
            profile_id: discovery.profile_id,
            instance_id: discovery.instance_id,
            pid: discovery.pid,
            state: guard.clone_state(),
        }
    }

    #[doc(hidden)]
    pub fn ensure_shutdown_identity_unchanged(
        &self,
        pin: &ShutdownTransportPin,
    ) -> Result<(), ClientError> {
        let guard = self.state.lock().unwrap();
        let disc = &guard.discovery;
        if disc.profile_id != pin.profile_id {
            return Err(ClientError::api_with_details(
                "instance_mismatch",
                "shutdown attachment profile_id no longer matches client discovery",
                serde_json::json!({
                    "profile_id": disc.profile_id,
                    "instance_id": disc.instance_id,
                    "pid": disc.pid,
                }),
            ));
        }
        if disc.instance_id != pin.instance_id || disc.pid != pin.pid {
            return Err(ClientError::api_with_details(
                "instance_mismatch",
                "shutdown attachment instance/pid no longer matches client discovery",
                serde_json::json!({
                    "instance_id": disc.instance_id,
                    "pid": disc.pid,
                }),
            ));
        }
        Ok(())
    }

    #[doc(hidden)]
    pub async fn shutdown_on_pinned_transport(
        &self,
        pin: &ShutdownTransportPin,
    ) -> Result<ShutdownAckEnvelope, ClientError> {
        self.ensure_shutdown_identity_unchanged(pin)?;
        match post_empty_with_state(&pin.state, "/v1/service/shutdown", None).await {
            Ok(env) => Ok(env),
            Err(err) if Self::rediscovery_eligible(&err) => Err(ClientError::api(
                "transport_interrupted",
                format!("transport interrupted during mutation: {err}"),
            )),
            Err(err) => Err(err),
        }
    }

    /// Status on the pinned TLS transport only. Used after a lost shutdown response so discovery
    /// changes cannot substitute for an authenticated answer from the target that received Stop.
    #[doc(hidden)]
    pub async fn status_on_pinned_transport(
        pin: &ShutdownTransportPin,
    ) -> Result<StatusEnvelope, ClientError> {
        let status: StatusEnvelope = send_with_state(&pin.state, "/v1/status", None).await?;
        let data = &status.data;
        if data.profile_id != pin.profile_id || data.instance_id != pin.instance_id {
            return Err(ClientError::api_with_details(
                "instance_mismatch",
                "pinned status response does not match shutdown transport",
                serde_json::json!({
                    "profile_id": data.profile_id,
                    "instance_id": data.instance_id,
                }),
            ));
        }
        Ok(status)
    }

    pub async fn capabilities(
        &self,
        version: Version,
    ) -> Result<CapabilitiesEnvelope, ClientError> {
        self.get_json_with_version("/v1/capabilities", version)
            .await
    }

    pub async fn submit_task(
        &self,
        idempotency_key: &str,
        submit: &Submit,
    ) -> Result<AdmissionEnvelope, ClientError> {
        apollo_core::admission::IdempotencyKey::parse(idempotency_key)
            .map_err(|err| ClientError::api(err.code(), err.to_string()))?;
        let state = self.state.lock().unwrap().clone_state();
        match post_json_with_state(&state, "/v1/tasks", idempotency_key, submit).await {
            Ok(env) => Ok(env),
            Err(err) if Self::rediscovery_eligible(&err) => {
                Err(self.handle_mutation_transport_loss(err).await)
            }
            Err(err) => Err(err),
        }
    }

    /// Submits a profile-selected task (`execution` member, protocol `1.1`).
    pub async fn submit_task_selected(
        &self,
        idempotency_key: &str,
        submit: &Submit,
        selection: &apollo_core::execution::ExecutionSelection,
    ) -> Result<AdmissionEnvelope, ClientError> {
        apollo_core::admission::IdempotencyKey::parse(idempotency_key)
            .map_err(|err| ClientError::api(err.code(), err.to_string()))?;
        let state = self.state.lock().unwrap().clone_state();
        if state.negotiated.minor < apollo_core::protocol::EXECUTION_MINOR {
            return Err(ClientError::api(
                "capability_unavailable",
                "execution selection requires protocol 1.1",
            ));
        }
        #[derive(serde::Serialize)]
        struct SelectedSubmit<'a> {
            #[serde(flatten)]
            submit: &'a Submit,
            execution: &'a apollo_core::execution::ExecutionSelection,
        }
        let body = SelectedSubmit {
            submit,
            execution: selection,
        };
        match post_json_with_state(&state, "/v1/tasks", idempotency_key, &body).await {
            Ok(env) => Ok(env),
            Err(err) if Self::rediscovery_eligible(&err) => {
                Err(self.handle_mutation_transport_loss(err).await)
            }
            Err(err) => Err(err),
        }
    }

    /// Submits a task with a `workflow` selection (workflows contract section 2, protocol
    /// `1.1`). Callers check `features.reviewed_report` before selecting `reviewed_report`.
    pub async fn submit_task_workflow(
        &self,
        idempotency_key: &str,
        submit: &Submit,
        workflow: &apollo_core::workflows::WorkflowSelection,
    ) -> Result<AdmissionEnvelope, ClientError> {
        apollo_core::admission::IdempotencyKey::parse(idempotency_key)
            .map_err(|err| ClientError::api(err.code(), err.to_string()))?;
        let state = self.state.lock().unwrap().clone_state();
        if state.negotiated.minor < apollo_core::protocol::EXECUTION_MINOR {
            return Err(ClientError::api(
                "capability_unavailable",
                "workflow selection requires protocol 1.1",
            ));
        }
        #[derive(serde::Serialize)]
        struct WorkflowSubmit<'a> {
            #[serde(flatten)]
            submit: &'a Submit,
            workflow: &'a apollo_core::workflows::WorkflowSelection,
        }
        let body = WorkflowSubmit { submit, workflow };
        match post_json_with_state(&state, "/v1/tasks", idempotency_key, &body).await {
            Ok(env) => Ok(env),
            Err(err) if Self::rediscovery_eligible(&err) => {
                Err(self.handle_mutation_transport_loss(err).await)
            }
            Err(err) => Err(err),
        }
    }

    /// The active revision of each profile with its readiness freshness
    /// (`GET /v1/execution/profiles`, protocol `1.1`, contract 1.3a).
    pub async fn list_execution_profiles(
        &self,
    ) -> Result<apollo_core::execution::ProfileListEnvelope, ClientError> {
        self.get_json("/v1/execution/profiles").await
    }

    /// The advisory quota observation of a profile's adapter (X1.5a).
    pub async fn get_profile_quota(
        &self,
        profile_id: &str,
    ) -> Result<apollo_core::wire::DataEnvelope<apollo_core::quota::QuotaObservation>, ClientError>
    {
        validate_opaque_id("profile_id", profile_id)
            .map_err(|err| ClientError::api("invalid_request", err.to_string()))?;
        self.get_json(&format!("/v1/execution/profiles/{profile_id}/quota"))
            .await
    }

    /// Reads one reviewed report step's `ExecutionReceipt`
    /// (`GET /v1/runs/{run_id}/steps/{step}`, protocol `1.1`).
    pub async fn get_run_step(
        &self,
        run_id: Uuid,
        step: apollo_core::workflows::StepName,
    ) -> Result<apollo_core::wire::DataEnvelope<serde_json::Value>, ClientError> {
        self.get_json(&format!("/v1/runs/{run_id}/steps/{}", step.as_str()))
            .await
    }

    /// Explicit local readiness probe for `profile_id` (no project input; protocol `1.1`).
    pub async fn probe_profile(
        &self,
        profile_id: &str,
    ) -> Result<apollo_core::execution::ProfileStatusEnvelope, ClientError> {
        validate_opaque_id("profile_id", profile_id)
            .map_err(|err| ClientError::api("invalid_request", err.to_string()))?;
        let state = self.state.lock().unwrap().clone_state();
        let path = format!("/v1/execution/profiles/{profile_id}/probe");
        match post_empty_with_state(&state, &path, None).await {
            Ok(env) => Ok(env),
            Err(err) if Self::rediscovery_eligible(&err) => {
                Err(self.handle_mutation_transport_loss(err).await)
            }
            Err(err) => Err(err),
        }
    }

    /// Creates or updates an execution profile (`PUT /v1/execution/profiles/{profile_id}`, 1.1).
    /// Re-putting identical settings returns the active revision unchanged.
    pub async fn put_execution_profile(
        &self,
        profile_id: &str,
        req: &apollo_core::execution::PutExecutionProfile,
    ) -> Result<apollo_core::execution::ExecutionProfileEnvelope, ClientError> {
        validate_opaque_id("profile_id", profile_id)
            .map_err(|err| ClientError::api("invalid_request", err.to_string()))?;
        let state = self.state.lock().unwrap().clone_state();
        let path = format!("/v1/execution/profiles/{profile_id}");
        match put_json_with_state(&state, &path, req).await {
            Ok(env) => Ok(env),
            Err(err) if Self::rediscovery_eligible(&err) => {
                Err(self.handle_mutation_transport_loss(err).await)
            }
            Err(err) => Err(err),
        }
    }

    /// Approves or revokes `(project_id, destination_id)`
    /// (`PUT /v1/projects/{project_id}/destinations/{destination_id}`, 1.1).
    pub async fn set_destination_approval(
        &self,
        project_id: &str,
        destination_id: &str,
        req: &apollo_core::execution::PutDestinationApproval,
    ) -> Result<apollo_core::execution::DestinationApprovalEnvelope, ClientError> {
        validate_opaque_id("project_id", project_id)
            .map_err(|err| ClientError::api(err.code(), err.to_string()))?;
        if !apollo_core::execution::is_canonical_destination(destination_id) {
            return Err(ClientError::api(
                "invalid_request",
                "unknown destination_id".to_string(),
            ));
        }
        let state = self.state.lock().unwrap().clone_state();
        let path = format!("/v1/projects/{project_id}/destinations/{destination_id}");
        match put_json_with_state(&state, &path, req).await {
            Ok(env) => Ok(env),
            Err(err) if Self::rediscovery_eligible(&err) => {
                Err(self.handle_mutation_transport_loss(err).await)
            }
            Err(err) => Err(err),
        }
    }

    /// One workspace or document read (documents contract 8.1). Callers check
    /// `features.workspace` or `features.documents` first.
    pub async fn documents_get(
        &self,
        path: &str,
    ) -> Result<apollo_core::wire::DataEnvelope<serde_json::Value>, ClientError> {
        check_documents_path(path)?;
        self.get_json(path).await
    }

    /// One workspace or document `POST` (documents contract 8.1). It is sent once: on transport
    /// loss the client rediscovers at most once and reports `transport_interrupted` without
    /// sending it again. Mutations carry `idempotency_key`.
    pub async fn documents_post(
        &self,
        path: &str,
        idempotency_key: Option<&str>,
        body: Option<&serde_json::Value>,
    ) -> Result<apollo_core::wire::DataEnvelope<serde_json::Value>, ClientError> {
        check_documents_path(path)?;
        if let Some(key) = idempotency_key {
            apollo_core::admission::IdempotencyKey::parse(key)
                .map_err(|err| ClientError::api(err.code(), err.to_string()))?;
        }
        let state = self.state.lock().unwrap().clone_state();
        let result = match body {
            Some(body) => post_json_optional_key(&state, path, idempotency_key, body).await,
            None => post_empty_with_state(&state, path, idempotency_key).await,
        };
        match result {
            Ok(env) => Ok(env),
            Err(err) if Self::rediscovery_eligible(&err) => {
                Err(self.handle_mutation_transport_loss(err).await)
            }
            Err(err) => Err(err),
        }
    }

    /// Sends one request at an explicit protocol version and returns the raw status and JSON
    /// body (including error envelopes). Used to prove `1.0` and `1.1` wire behavior.
    pub async fn raw_at_version(
        &self,
        method: reqwest::Method,
        path: &str,
        version: Version,
        idempotency_key: Option<&str>,
        body: Option<Vec<u8>>,
    ) -> Result<(u16, serde_json::Value), ClientError> {
        let state = self.state.lock().unwrap().clone_state();
        let url = format!(
            "https://{}:{}{}",
            state.discovery.host, state.discovery.port, path
        );
        let host = format!("{}:{}", state.discovery.host, state.discovery.port);
        let mut req = state
            .inner
            .request(method, url)
            .timeout(std::time::Duration::from_secs(15))
            .header(HOST, host)
            .header(
                AUTHORIZATION,
                format!("Bearer {}", state.discovery.bearer_token),
            )
            .header(
                "X-Apollo-Instance-Id",
                state.discovery.instance_id.to_string(),
            )
            .header(
                "X-Apollo-Protocol-Version",
                format!("{}.{}", version.major, version.minor),
            );
        if let Some(key) = idempotency_key {
            req = req.header("Idempotency-Key", key);
        }
        if let Some(bytes) = body {
            req = req.header(CONTENT_TYPE, "application/json").body(bytes);
        }
        let resp = req.send().await.map_err(ClientError::from)?;
        let status = resp.status().as_u16();
        let value = resp.json().await.unwrap_or(serde_json::Value::Null);
        Ok((status, value))
    }

    /// Reads a run snapshot with its exact execution receipt (`None` for deterministic runs).
    pub async fn get_run_execution(
        &self,
        run_id: Uuid,
    ) -> Result<(Snapshot, Option<apollo_core::execution::ExecutionReceipt>), ClientError> {
        let snapshot = self.get_run(run_id).await?.data;
        let receipt = apollo_core::execution::execution_from_snapshot(&snapshot)?;
        Ok((snapshot, receipt))
    }

    pub async fn register_project(
        &self,
        idempotency_key: &str,
        req: &RegisterProject,
    ) -> Result<ProjectRegistrationEnvelope, ClientError> {
        validate_opaque_id("project_id", &req.project_id)
            .map_err(|err| ClientError::api(err.code(), err.to_string()))?;
        apollo_core::admission::IdempotencyKey::parse(idempotency_key)
            .map_err(|err| ClientError::api(err.code(), err.to_string()))?;
        let state = self.state.lock().unwrap().clone_state();
        match post_json_with_state(&state, "/v1/projects", idempotency_key, req).await {
            Ok(env) => Ok(env),
            Err(err) if Self::rediscovery_eligible(&err) => {
                Err(self.handle_mutation_transport_loss(err).await)
            }
            Err(err) => Err(err),
        }
    }

    pub async fn list_projects(&self) -> Result<ProjectListEnvelope, ClientError> {
        self.get_json("/v1/projects").await
    }

    pub async fn get_project(
        &self,
        project_id: &str,
    ) -> Result<ProjectRecordEnvelope, ClientError> {
        validate_opaque_id("project_id", project_id)
            .map_err(|err| ClientError::api(err.code(), err.to_string()))?;
        self.get_json(&format!("/v1/projects/{project_id}")).await
    }

    pub async fn revoke_project(
        &self,
        project_id: &str,
    ) -> Result<GrantRevocationEnvelope, ClientError> {
        validate_opaque_id("project_id", project_id)
            .map_err(|err| ClientError::api(err.code(), err.to_string()))?;
        let state = self.state.lock().unwrap().clone_state();
        let path = format!("/v1/projects/{project_id}/revoke");
        match post_empty_with_state(&state, &path, None).await {
            Ok(env) => Ok(env),
            Err(err) if Self::rediscovery_eligible(&err) => {
                Err(self.handle_mutation_transport_loss(err).await)
            }
            Err(err) => Err(err),
        }
    }

    pub async fn register_source(
        &self,
        project_id: &str,
        idempotency_key: &str,
        req: &RegisterSource,
    ) -> Result<SourceRegistrationEnvelope, ClientError> {
        validate_opaque_id("project_id", project_id)
            .map_err(|err| ClientError::api(err.code(), err.to_string()))?;
        validate_opaque_id("source_id", &req.source_id)
            .map_err(|err| ClientError::api(err.code(), err.to_string()))?;
        apollo_core::admission::IdempotencyKey::parse(idempotency_key)
            .map_err(|err| ClientError::api(err.code(), err.to_string()))?;
        let state = self.state.lock().unwrap().clone_state();
        let path = format!("/v1/projects/{project_id}/sources");
        match post_json_with_state(&state, &path, idempotency_key, req).await {
            Ok(env) => Ok(env),
            Err(err) if Self::rediscovery_eligible(&err) => {
                Err(self.handle_mutation_transport_loss(err).await)
            }
            Err(err) => Err(err),
        }
    }

    pub async fn list_sources(&self, project_id: &str) -> Result<SourceListEnvelope, ClientError> {
        validate_opaque_id("project_id", project_id)
            .map_err(|err| ClientError::api(err.code(), err.to_string()))?;
        self.get_json(&format!("/v1/projects/{project_id}/sources"))
            .await
    }

    pub async fn get_source(
        &self,
        project_id: &str,
        source_id: &str,
    ) -> Result<SourceRecordEnvelope, ClientError> {
        validate_opaque_id("project_id", project_id)
            .map_err(|err| ClientError::api(err.code(), err.to_string()))?;
        validate_opaque_id("source_id", source_id)
            .map_err(|err| ClientError::api(err.code(), err.to_string()))?;
        self.get_json(&format!("/v1/projects/{project_id}/sources/{source_id}"))
            .await
    }

    pub async fn revoke_source(
        &self,
        project_id: &str,
        source_id: &str,
    ) -> Result<GrantRevocationEnvelope, ClientError> {
        validate_opaque_id("project_id", project_id)
            .map_err(|err| ClientError::api(err.code(), err.to_string()))?;
        validate_opaque_id("source_id", source_id)
            .map_err(|err| ClientError::api(err.code(), err.to_string()))?;
        let state = self.state.lock().unwrap().clone_state();
        let path = format!("/v1/projects/{project_id}/sources/{source_id}/revoke");
        match post_empty_with_state(&state, &path, None).await {
            Ok(env) => Ok(env),
            Err(err) if Self::rediscovery_eligible(&err) => {
                Err(self.handle_mutation_transport_loss(err).await)
            }
            Err(err) => Err(err),
        }
    }

    /// Requests idempotent cancellation of `run_id` via `POST /v1/runs/{run_id}/stop`.
    ///
    /// - Returns `Ok(SnapshotEnvelope)` when Stop succeeds (or is idempotently repeated on an
    ///   in-flight active run).
    /// - Returns `Err(ClientError::Api { code: "already_terminal", .. })` when the run is already
    ///   terminal; use [`ClientError::already_terminal_snapshot`] to extract the terminal snapshot
    ///   from `details`.
    /// - On transport loss, performs at most one bounded same-profile rediscovery, never
    ///   automatically resends the mutation, and returns `transport_interrupted`.
    pub async fn stop_run(&self, run_id: Uuid) -> Result<SnapshotEnvelope, ClientError> {
        let state = self.state.lock().unwrap().clone_state();
        let path = format!("/v1/runs/{run_id}/stop");
        match post_empty_with_state(&state, &path, None).await {
            Ok(env) => Ok(env),
            Err(err) if Self::rediscovery_eligible(&err) => {
                Err(self.handle_mutation_transport_loss(err).await)
            }
            Err(err) => Err(err),
        }
    }

    /// Requests an explicit idempotent retry of `run_id` via `POST /v1/runs/{run_id}/retry`.
    ///
    /// - Validates `idempotency_key` client-side before sending.
    /// - Returns `Ok(AdmissionEnvelope)` with the new attempt's `run_id` (or `replayed: true`
    ///   for an equivalent replay).
    /// - On `already_terminal` (retrying a `succeeded` run), [`ClientError::already_terminal_snapshot`]
    ///   extracts the terminal snapshot from `details`.
    /// - On transport loss, performs at most one bounded same-profile rediscovery, never
    ///   automatically resends the mutation, and returns `transport_interrupted`.
    pub async fn retry_run(
        &self,
        run_id: Uuid,
        idempotency_key: &str,
    ) -> Result<AdmissionEnvelope, ClientError> {
        apollo_core::admission::IdempotencyKey::parse(idempotency_key)
            .map_err(|err| ClientError::api(err.code(), err.to_string()))?;
        let state = self.state.lock().unwrap().clone_state();
        let path = format!("/v1/runs/{run_id}/retry");
        match post_empty_with_state(&state, &path, Some(idempotency_key)).await {
            Ok(env) => Ok(env),
            Err(err) if Self::rediscovery_eligible(&err) => {
                Err(self.handle_mutation_transport_loss(err).await)
            }
            Err(err) => Err(err),
        }
    }

    /// Submits a decision response (`select` or `deny`) to
    /// `POST /v1/runs/{run_id}/decisions/{decision_id}`.
    ///
    /// On in-flight transport loss, performs at most one same-profile rediscovery, never
    /// automatically resends the mutation, and returns `transport_interrupted`.
    pub async fn decide(
        &self,
        run_id: Uuid,
        decision_id: Uuid,
        response: &DecisionResponse,
    ) -> Result<DecisionReceiptEnvelope, ClientError> {
        let body = serde_json::to_vec(response)
            .map_err(|e| ClientError::api("invalid_request", format!("encode decision: {e}")))?;
        let state = self.state.lock().unwrap().clone_state();
        let path = format!("/v1/runs/{run_id}/decisions/{decision_id}");
        let url = format!(
            "https://{}:{}{}",
            state.discovery.host, state.discovery.port, path
        );
        let host = format!("{}:{}", state.discovery.host, state.discovery.port);
        let req = state
            .inner
            .post(url)
            .timeout(std::time::Duration::from_secs(15))
            .header(HOST, host)
            .header(
                AUTHORIZATION,
                format!("Bearer {}", state.discovery.bearer_token),
            )
            .header(
                "X-Apollo-Instance-Id",
                state.discovery.instance_id.to_string(),
            )
            .header(
                "X-Apollo-Protocol-Version",
                format!("{}.{}", state.negotiated.major, state.negotiated.minor),
            )
            .header(CONTENT_TYPE, "application/json")
            .body(body);
        let resp = match req.send().await {
            Ok(resp) => resp,
            Err(err) => {
                let client_err = ClientError::from(err);
                if Self::rediscovery_eligible(&client_err) {
                    return Err(self.handle_mutation_transport_loss(client_err).await);
                }
                return Err(client_err);
            }
        };
        let status = resp.status();
        let text = match resp.text().await {
            Ok(text) => text,
            Err(err) => {
                let client_err = ClientError::from(err);
                if Self::rediscovery_eligible(&client_err) {
                    return Err(self.handle_mutation_transport_loss(client_err).await);
                }
                return Err(client_err);
            }
        };
        if !status.is_success() {
            let err = ClientError::parse_api_body(&text);
            if Self::rediscovery_eligible(&err) {
                return Err(self.handle_mutation_transport_loss(err).await);
            }
            return Err(err);
        }
        serde_json::from_str(&text).map_err(|e| ClientError::api("invalid_response", e.to_string()))
    }

    async fn handle_mutation_transport_loss(&self, err: ClientError) -> ClientError {
        let (data_root, old_profile) = {
            let mut guard = self.state.lock().unwrap();
            if guard.rediscovery_used {
                return ClientError::api(
                    "transport_interrupted",
                    format!("transport interrupted during mutation: {err}"),
                );
            }
            guard.rediscovery_used = true;
            guard.rediscovery_attempts += 1;
            (guard.data_root.clone(), guard.discovery.profile_id)
        };

        let new_disc = match profile::read_discovery(&data_root) {
            Ok(disc) => disc,
            Err(redisc_err) => {
                return ClientError::api(
                    "transport_interrupted",
                    format!(
                        "transport interrupted during mutation; rediscovery failed ({})",
                        redisc_err.code()
                    ),
                );
            }
        };

        if new_disc.profile_id != old_profile {
            return ClientError::api(
                "transport_interrupted",
                "transport interrupted during mutation; rediscovery rejected (profile_mismatch)",
            );
        }

        match Self::bootstrap(&data_root, new_disc).await {
            Ok(rebuilt) => {
                let replacement = rebuilt.state.lock().unwrap().clone_state();
                {
                    let mut guard = self.state.lock().unwrap();
                    let attempts = guard.rediscovery_attempts;
                    *guard = replacement;
                    guard.rediscovery_attempts = attempts;
                }
                ClientError::api(
                    "transport_interrupted",
                    "transport interrupted during mutation; reattached without automatic resend",
                )
            }
            Err(redisc_err) => ClientError::api(
                "transport_interrupted",
                format!(
                    "transport interrupted during mutation; rediscovery failed ({})",
                    redisc_err.code()
                ),
            ),
        }
    }

    pub fn rediscovery_attempts(&self) -> usize {
        self.state.lock().unwrap().rediscovery_attempts
    }

    /// Lists bounded run summaries from `GET /v1/run-summaries`.
    pub async fn list_run_summaries(
        &self,
        query: &str,
    ) -> Result<RunSummaryPageEnvelope, ClientError> {
        let path = if query.is_empty() {
            "/v1/run-summaries".to_string()
        } else {
            format!("/v1/run-summaries?{query}")
        };
        self.get_json(&path).await
    }

    /// Reads one run summary from `GET /v1/run-summaries/{run_id}`.
    pub async fn get_run_summary(&self, run_id: Uuid) -> Result<RunSummaryEnvelope, ClientError> {
        self.get_json(&format!("/v1/run-summaries/{run_id}")).await
    }

    /// Reads a consistent run snapshot and cursor from `GET /v1/runs/{run_id}`.
    pub async fn get_run(&self, run_id: Uuid) -> Result<SnapshotEnvelope, ClientError> {
        self.get_json(&format!("/v1/runs/{run_id}")).await
    }

    /// Reads an exact verified report artifact from `GET /v1/runs/{run_id}/artifacts/{ref_id}`.
    pub async fn get_artifact(
        &self,
        run_id: Uuid,
        ref_id: Uuid,
    ) -> Result<ContentEnvelope, ClientError> {
        self.get_json(&format!("/v1/runs/{run_id}/artifacts/{ref_id}"))
            .await
    }

    /// Reads an exact pinned evidence snapshot from `GET /v1/runs/{run_id}/evidence/{ref_id}`.
    pub async fn get_evidence(
        &self,
        run_id: Uuid,
        ref_id: Uuid,
    ) -> Result<ContentEnvelope, ClientError> {
        self.get_json(&format!("/v1/runs/{run_id}/evidence/{ref_id}"))
            .await
    }

    /// Opens a single authenticated SSE watch stream for `run_id` starting strictly after `after`.
    /// Prefer [`ApiClient::watch_run`] for automatic same-profile reconnect and `cursor_expired`
    /// snapshot recovery.
    pub async fn open_watch(&self, run_id: Uuid, after: i64) -> Result<EventStream, ClientError> {
        let state = self.state.lock().unwrap().clone_state();
        let version = state.negotiated;
        let path = format!("/v1/runs/{run_id}/events?after={after}");
        let url = format!(
            "https://{}:{}{}",
            state.discovery.host, state.discovery.port, path
        );
        let host = format!("{}:{}", state.discovery.host, state.discovery.port);
        let resp = state
            .inner
            .get(url)
            .header(HOST, host)
            .header(
                AUTHORIZATION,
                format!("Bearer {}", state.discovery.bearer_token),
            )
            .header(
                "X-Apollo-Instance-Id",
                state.discovery.instance_id.to_string(),
            )
            .header(
                "X-Apollo-Protocol-Version",
                format!("{}.{}", version.major, version.minor),
            )
            .header(ACCEPT, "text/event-stream")
            .send()
            .await
            .map_err(ClientError::from)?;
        if !resp.status().is_success() {
            let text = resp.text().await.unwrap_or_default();
            return Err(ClientError::parse_api_body(&text));
        }
        Ok(EventStream::new(run_id, resp))
    }

    /// Creates a [`RunWatcher`] bound to this client's profile and the exact `run_id`.
    /// When `after` is `None`, streaming starts from `0` (all retained events).
    pub fn watch_run(&self, run_id: Uuid, after: Option<i64>) -> RunWatcher {
        RunWatcher::new(self.clone(), run_id, after.unwrap_or(0))
    }

    /// Creates a [`RunWatcher`] starting from an already-fetched [`Snapshot`]'s `cursor_seq`.
    pub fn watch_from_snapshot(&self, snapshot: &Snapshot) -> RunWatcher {
        RunWatcher::new(self.clone(), snapshot.run_id, snapshot.cursor_seq)
    }

    /// Implements the CLI `wait` workflow: fetches the current snapshot, returns immediately if
    /// already `waiting_for_input` or terminal, otherwise watches from `snapshot.cursor_seq` until
    /// the run reaches a current `waiting_for_input` or terminal state and returns that snapshot.
    ///
    /// If a `waiting_for_input` event is observed on the stream but a concurrent decision response
    /// has already resumed the run before the follow-up snapshot read executes, `wait_for_run`
    /// continues watching from the fresher active snapshot rather than returning an active state.
    pub async fn wait_for_run(&self, run_id: Uuid) -> Result<Snapshot, ClientError> {
        let mut current = self.get_run(run_id).await?.data;
        loop {
            if current.state == RunState::WaitingForInput || current.state.is_terminal() {
                return Ok(current);
            }
            let mut watcher = self.watch_from_snapshot(&current);
            let mut next_snapshot: Option<Snapshot> = None;
            while let Some(item) = watcher.next_item().await? {
                match item {
                    WatchItem::Event(ev) => {
                        if ev.state == RunState::WaitingForInput || ev.state.is_terminal() {
                            let snap = self.get_run(run_id).await?.data;
                            if snap.state == RunState::WaitingForInput || snap.state.is_terminal() {
                                return Ok(snap);
                            }
                            next_snapshot = Some(snap);
                            break;
                        }
                    }
                    WatchItem::SnapshotRefreshed(snap) => {
                        if snap.state == RunState::WaitingForInput || snap.state.is_terminal() {
                            return Ok(*snap);
                        }
                    }
                }
            }
            current = match next_snapshot {
                Some(snap) => snap,
                None => self.get_run(run_id).await?.data,
            };
        }
    }

    pub(crate) async fn rediscover_same_profile(
        &self,
        expected_profile: Uuid,
    ) -> Result<(), ClientError> {
        let data_root = {
            let mut guard = self.state.lock().unwrap();
            guard.rediscovery_attempts += 1;
            guard.data_root.clone()
        };
        let new_disc = profile::read_discovery(&data_root)?;
        if new_disc.profile_id != expected_profile {
            return Err(ClientError::api(
                "profile_mismatch",
                "profile mismatch on rediscovery",
            ));
        }
        let rebuilt = Self::bootstrap(&data_root, new_disc).await?;
        let replacement = rebuilt.state.lock().unwrap().clone_state();
        {
            let mut guard = self.state.lock().unwrap();
            let attempts = guard.rediscovery_attempts;
            *guard = replacement;
            guard.rediscovery_attempts = attempts;
        }
        Ok(())
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T, ClientError> {
        self.request(false, path, None).await
    }

    async fn get_json_with_version<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        version: Version,
    ) -> Result<T, ClientError> {
        self.request(false, path, Some(version)).await
    }

    async fn request<T: serde::de::DeserializeOwned>(
        &self,
        is_mutation: bool,
        path: &str,
        version_override: Option<Version>,
    ) -> Result<T, ClientError> {
        if is_mutation {
            return Err(ClientError::api(
                "invalid_request",
                "transport does not auto-replay mutations",
            ));
        }
        match self.send_once(path, version_override).await {
            Ok(value) => Ok(value),
            Err(err) if Self::rediscovery_eligible(&err) => {
                let (data_root, old_profile) = {
                    let mut guard = self.state.lock().unwrap();
                    if guard.rediscovery_used {
                        return Err(err);
                    }
                    guard.rediscovery_used = true;
                    guard.rediscovery_attempts += 1;
                    (guard.data_root.clone(), guard.discovery.profile_id)
                };
                let new_disc = profile::read_discovery(&data_root)?;
                if new_disc.profile_id != old_profile {
                    return Err(ClientError::api(
                        "profile_mismatch",
                        "profile mismatch on rediscovery",
                    ));
                }
                let rebuilt = Self::bootstrap(&data_root, new_disc).await?;
                let replacement = rebuilt.state.lock().unwrap().clone_state();
                {
                    let mut guard = self.state.lock().unwrap();
                    let attempts = guard.rediscovery_attempts;
                    *guard = replacement;
                    guard.rediscovery_attempts = attempts;
                }
                self.send_once(path, version_override).await
            }
            Err(err) => Err(err),
        }
    }

    fn rediscovery_eligible(err: &ClientError) -> bool {
        matches!(
            err.code(),
            "transport_interrupted" | "service_draining" | "instance_mismatch"
        )
    }

    async fn send_once<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        version_override: Option<Version>,
    ) -> Result<T, ClientError> {
        let state = self.state.lock().unwrap().clone_state();
        send_with_state(&state, path, version_override).await
    }

    fn verify_status_ids(
        discovery: &Discovery,
        status: &StatusEnvelope,
    ) -> Result<(), ClientError> {
        if status.data.profile_id != discovery.profile_id {
            return Err(ClientError::api("profile_mismatch", "profile id mismatch"));
        }
        if status.data.instance_id != discovery.instance_id {
            return Err(ClientError::api(
                "instance_mismatch",
                "instance id mismatch",
            ));
        }
        Ok(())
    }

    pub fn discovery(&self) -> Discovery {
        self.state.lock().unwrap().discovery.clone()
    }

    pub fn negotiated_version(&self) -> Version {
        self.state.lock().unwrap().negotiated
    }
}

async fn send_with_state<T: serde::de::DeserializeOwned>(
    state: &ClientState,
    path: &str,
    version_override: Option<Version>,
) -> Result<T, ClientError> {
    let version = version_override.unwrap_or(state.negotiated);
    let url = format!(
        "https://{}:{}{}",
        state.discovery.host, state.discovery.port, path
    );
    let host = format!("{}:{}", state.discovery.host, state.discovery.port);
    let resp = state
        .inner
        .get(url)
        .timeout(std::time::Duration::from_secs(15))
        .header(HOST, host)
        .header(
            AUTHORIZATION,
            format!("Bearer {}", state.discovery.bearer_token),
        )
        .header(
            "X-Apollo-Instance-Id",
            state.discovery.instance_id.to_string(),
        )
        .header(
            "X-Apollo-Protocol-Version",
            format!("{}.{}", version.major, version.minor),
        )
        .send()
        .await
        .map_err(ClientError::from)?;
    if !resp.status().is_success() {
        let text = resp.text().await.unwrap_or_default();
        return Err(ClientError::parse_api_body(&text));
    }
    resp.json().await.map_err(ClientError::from)
}

async fn post_json_with_state<B: serde::Serialize, T: serde::de::DeserializeOwned>(
    state: &ClientState,
    path: &str,
    idempotency_key: &str,
    body: &B,
) -> Result<T, ClientError> {
    let version = state.negotiated;
    let url = format!(
        "https://{}:{}{}",
        state.discovery.host, state.discovery.port, path
    );
    let host = format!("{}:{}", state.discovery.host, state.discovery.port);
    let body_bytes = serde_json::to_vec(body)?;
    let resp = state
        .inner
        .post(url)
        .timeout(std::time::Duration::from_secs(15))
        .header(HOST, host)
        .header(
            AUTHORIZATION,
            format!("Bearer {}", state.discovery.bearer_token),
        )
        .header(
            "X-Apollo-Instance-Id",
            state.discovery.instance_id.to_string(),
        )
        .header(
            "X-Apollo-Protocol-Version",
            format!("{}.{}", version.major, version.minor),
        )
        .header("Idempotency-Key", idempotency_key)
        .header(CONTENT_TYPE, "application/json")
        .body(body_bytes)
        .send()
        .await
        .map_err(ClientError::from)?;
    if !resp.status().is_success() {
        let text = resp.text().await.unwrap_or_default();
        return Err(ClientError::parse_api_body(&text));
    }
    resp.json().await.map_err(ClientError::from)
}

async fn put_json_with_state<B: serde::Serialize, T: serde::de::DeserializeOwned>(
    state: &ClientState,
    path: &str,
    body: &B,
) -> Result<T, ClientError> {
    let version = state.negotiated;
    let url = format!(
        "https://{}:{}{}",
        state.discovery.host, state.discovery.port, path
    );
    let host = format!("{}:{}", state.discovery.host, state.discovery.port);
    let body_bytes = serde_json::to_vec(body)?;
    let resp = state
        .inner
        .put(url)
        .timeout(std::time::Duration::from_secs(15))
        .header(HOST, host)
        .header(
            AUTHORIZATION,
            format!("Bearer {}", state.discovery.bearer_token),
        )
        .header(
            "X-Apollo-Instance-Id",
            state.discovery.instance_id.to_string(),
        )
        .header(
            "X-Apollo-Protocol-Version",
            format!("{}.{}", version.major, version.minor),
        )
        .header(CONTENT_TYPE, "application/json")
        .body(body_bytes)
        .send()
        .await
        .map_err(ClientError::from)?;
    if !resp.status().is_success() {
        let text = resp.text().await.unwrap_or_default();
        return Err(ClientError::parse_api_body(&text));
    }
    resp.json().await.map_err(ClientError::from)
}

/// Documents and profile backup routes only, so these helpers cannot reach another API family.
fn check_documents_path(path: &str) -> Result<(), ClientError> {
    let allowed = [
        "/v1/workspace",
        "/v1/collections",
        "/v1/documents",
        "/v1/profile",
    ]
    .iter()
    .any(|prefix| {
        path.strip_prefix(prefix)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '?']))
    });
    if allowed && !path.contains("..") {
        Ok(())
    } else {
        Err(ClientError::api("invalid_request", "not a documents route"))
    }
}

async fn post_json_optional_key<T: serde::de::DeserializeOwned>(
    state: &ClientState,
    path: &str,
    idempotency_key: Option<&str>,
    body: &serde_json::Value,
) -> Result<T, ClientError> {
    let version = state.negotiated;
    let url = format!(
        "https://{}:{}{}",
        state.discovery.host, state.discovery.port, path
    );
    let host = format!("{}:{}", state.discovery.host, state.discovery.port);
    let mut req = state
        .inner
        .post(url)
        .timeout(std::time::Duration::from_secs(15))
        .header(HOST, host)
        .header(
            AUTHORIZATION,
            format!("Bearer {}", state.discovery.bearer_token),
        )
        .header(
            "X-Apollo-Instance-Id",
            state.discovery.instance_id.to_string(),
        )
        .header(
            "X-Apollo-Protocol-Version",
            format!("{}.{}", version.major, version.minor),
        )
        .header(CONTENT_TYPE, "application/json")
        .body(serde_json::to_vec(body)?);
    if let Some(key) = idempotency_key {
        req = req.header("Idempotency-Key", key);
    }
    let resp = req.send().await.map_err(ClientError::from)?;
    if !resp.status().is_success() {
        let text = resp.text().await.unwrap_or_default();
        return Err(ClientError::parse_api_body(&text));
    }
    resp.json().await.map_err(ClientError::from)
}

async fn post_empty_with_state<T: serde::de::DeserializeOwned>(
    state: &ClientState,
    path: &str,
    idempotency_key: Option<&str>,
) -> Result<T, ClientError> {
    let version = state.negotiated;
    let url = format!(
        "https://{}:{}{}",
        state.discovery.host, state.discovery.port, path
    );
    let host = format!("{}:{}", state.discovery.host, state.discovery.port);
    let mut req = state
        .inner
        .post(url)
        .timeout(std::time::Duration::from_secs(15))
        .header(HOST, host)
        .header(
            AUTHORIZATION,
            format!("Bearer {}", state.discovery.bearer_token),
        )
        .header(
            "X-Apollo-Instance-Id",
            state.discovery.instance_id.to_string(),
        )
        .header(
            "X-Apollo-Protocol-Version",
            format!("{}.{}", version.major, version.minor),
        );
    if let Some(key) = idempotency_key {
        req = req.header("Idempotency-Key", key);
    }
    let resp = req.send().await.map_err(ClientError::from)?;
    if !resp.status().is_success() {
        let text = resp.text().await.unwrap_or_default();
        return Err(ClientError::parse_api_body(&text));
    }
    resp.json().await.map_err(ClientError::from)
}

impl ClientState {
    fn clone_state(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            discovery: self.discovery.clone(),
            data_root: self.data_root.clone(),
            negotiated: self.negotiated,
            rediscovery_used: self.rediscovery_used,
            rediscovery_attempts: self.rediscovery_attempts,
        }
    }
}

fn build_reqwest_client(discovery: &Discovery) -> Result<reqwest::Client, ClientError> {
    profile::validate_discovery_tuple(discovery)?;
    let tls = build_tls_config(&discovery.tls_ca_cert_pem)?;
    reqwest::Client::builder()
        .use_preconfigured_tls(tls)
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(ClientError::from)
}

fn build_tls_config(ca_pem: &str) -> Result<rustls::ClientConfig, ClientError> {
    use rustls::client::Resumption;
    crate::crypto::ensure_rustls_provider();
    let mut roots = rustls::RootCertStore::empty();
    let mut reader = std::io::Cursor::new(ca_pem.as_bytes());
    for cert in rustls_pemfile::certs(&mut reader) {
        roots
            .add(cert.map_err(|e| ClientError::api("invalid_credential", e.to_string()))?)
            .map_err(|e| ClientError::api("invalid_credential", e.to_string()))?;
    }
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let mut config = rustls::ClientConfig::builder_with_provider(provider.into())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| ClientError::api("transport_interrupted", e.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.enable_early_data = false;
    config.resumption = Resumption::disabled();
    Ok(config)
}
