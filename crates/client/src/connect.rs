use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use apollo_core::protocol::Version;
use apollo_core::wire::{CapabilitiesEnvelope, Discovery, StatusEnvelope};
use reqwest::header::{AUTHORIZATION, HOST};

use crate::error::ClientError;
use crate::profile;

#[derive(Clone)]
pub struct ApiClient {
    inner: reqwest::Client,
    discovery: Discovery,
    data_root: std::path::PathBuf,
    rediscovery_used: Arc<AtomicBool>,
}

impl ApiClient {
    pub async fn connect(data_root: &std::path::Path) -> Result<Self, ClientError> {
        let discovery = profile::read_discovery(data_root)?;
        Self::from_discovery(data_root, discovery).await
    }

    pub async fn from_discovery(
        data_root: &std::path::Path,
        discovery: Discovery,
    ) -> Result<Self, ClientError> {
        let inner = build_client(&discovery)?;
        Ok(Self {
            inner,
            discovery,
            data_root: data_root.to_path_buf(),
            rediscovery_used: Arc::new(AtomicBool::new(false)),
        })
    }

    pub async fn status(&self) -> Result<StatusEnvelope, ClientError> {
        self.get_json("/v1/status").await
    }

    pub async fn capabilities(
        &self,
        _version: Version,
    ) -> Result<CapabilitiesEnvelope, ClientError> {
        self.get_json("/v1/capabilities").await
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T, ClientError> {
        self.request(false, path).await
    }

    async fn request<T: serde::de::DeserializeOwned>(
        &self,
        is_mutation: bool,
        path: &str,
    ) -> Result<T, ClientError> {
        if is_mutation {
            return Err(ClientError::Message(
                "transport does not auto-replay mutations".into(),
            ));
        }
        match self.send_once(path).await {
            Ok(value) => Ok(value),
            Err(err) => {
                if self.rediscovery_used.swap(true, Ordering::SeqCst) {
                    return Err(err);
                }
                let discovery = profile::read_discovery(&self.data_root)?;
                if discovery.profile_id != self.discovery.profile_id {
                    return Err(ClientError::Message(
                        "profile mismatch on rediscovery".into(),
                    ));
                }
                Err(err)
            }
        }
    }

    async fn send_once<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
    ) -> Result<T, ClientError> {
        let url = format!(
            "https://{}:{}{}",
            self.discovery.host, self.discovery.port, path
        );
        let host = format!("{}:{}", self.discovery.host, self.discovery.port);
        let resp = self
            .inner
            .get(url)
            .header(HOST, host)
            .header(
                AUTHORIZATION,
                format!("Bearer {}", self.discovery.bearer_token),
            )
            .header(
                "X-Apollo-Instance-Id",
                self.discovery.instance_id.to_string(),
            )
            .header(
                "X-Apollo-Protocol-Version",
                format!(
                    "{}.{}",
                    self.discovery.protocol_version.major, self.discovery.protocol_version.minor
                ),
            )
            .send()
            .await
            .map_err(ClientError::from)?;
        if !resp.status().is_success() {
            let text = resp.text().await.unwrap_or_default();
            return Err(ClientError::Message(text));
        }
        resp.json().await.map_err(ClientError::from)
    }

    pub fn discovery(&self) -> &Discovery {
        &self.discovery
    }
}

fn build_client(discovery: &Discovery) -> Result<reqwest::Client, ClientError> {
    crate::crypto::ensure_rustls_provider();
    let cert = reqwest::Certificate::from_pem(discovery.tls_ca_cert_pem.as_bytes())
        .map_err(|e| ClientError::Message(e.to_string()))?;
    let client = reqwest::Client::builder()
        .use_rustls_tls()
        .tls_built_in_root_certs(false)
        .add_root_certificate(cert)
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(ClientError::from)?;
    Ok(client)
}
