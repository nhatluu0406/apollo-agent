use std::sync::{Arc, Mutex};

use apollo_core::protocol::{negotiate_range, Version, PROTOCOL_RANGE};
use apollo_core::wire::{
    AdmissionEnvelope, CapabilitiesEnvelope, Discovery, StatusEnvelope, Submit,
};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HOST};

use crate::error::ClientError;
use crate::profile;

const CLIENT_RANGE: apollo_core::protocol::Range = PROTOCOL_RANGE;

#[derive(Clone)]
pub struct ApiClient {
    state: Arc<Mutex<ClientState>>,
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
            negotiate_range(CLIENT_RANGE, status.data.protocol_range).map_err(|e| match e {
                apollo_core::protocol::NegotiationError::MajorIncompatible => {
                    ClientError::api("protocol_major_incompatible", "protocol major incompatible")
                }
                apollo_core::protocol::NegotiationError::MinorUnsupported => {
                    ClientError::api("protocol_minor_unsupported", "protocol minor unsupported")
                }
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
                let (data_root, old_profile) = {
                    let mut guard = self.state.lock().unwrap();
                    if guard.rediscovery_used {
                        return Err(ClientError::api(
                            "transport_interrupted",
                            format!("transport interrupted during mutation: {err}"),
                        ));
                    }
                    guard.rediscovery_used = true;
                    guard.rediscovery_attempts += 1;
                    (guard.data_root.clone(), guard.discovery.profile_id)
                };

                let new_disc = match profile::read_discovery(&data_root) {
                    Ok(disc) => disc,
                    Err(redisc_err) => {
                        return Err(ClientError::api(
                            "transport_interrupted",
                            format!(
                                "transport interrupted during mutation; rediscovery failed ({})",
                                redisc_err.code()
                            ),
                        ));
                    }
                };

                if new_disc.profile_id != old_profile {
                    return Err(ClientError::api(
                        "transport_interrupted",
                        "transport interrupted during mutation; rediscovery rejected (profile_mismatch)",
                    ));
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
                        Err(ClientError::api(
                            "transport_interrupted",
                            "transport interrupted during mutation; reattached without automatic resend",
                        ))
                    }
                    Err(redisc_err) => Err(ClientError::api(
                        "transport_interrupted",
                        format!(
                            "transport interrupted during mutation; rediscovery failed ({})",
                            redisc_err.code()
                        ),
                    )),
                }
            }
            Err(err) => Err(err),
        }
    }

    pub fn rediscovery_attempts(&self) -> usize {
        self.state.lock().unwrap().rediscovery_attempts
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
        .timeout(std::time::Duration::from_secs(15))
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
