use std::sync::Arc;

use anyhow::{Context, Result};
use rcgen::{CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair, SanType};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::{RootCertStore, ServerConfig};
use tokio_rustls::TlsAcceptor;

pub struct InstanceTls {
    pub ca_cert_pem: String,
    pub acceptor: TlsAcceptor,
}

pub fn generate_instance_tls() -> Result<(InstanceTls, String)> {
    apollo_client::crypto::ensure_rustls_provider();
    let mut ca_params = CertificateParams::default();
    ca_params.is_ca = IsCa::Ca(rcgen::BasicConstraints::Constrained(0));
    ca_params
        .distinguished_name
        .push(DnType::CommonName, "apollo-instance-ca");
    let ca_key = KeyPair::generate()?;
    let issuer = Issuer::from_params(&ca_params, &ca_key);
    let ca_cert = ca_params.self_signed(&ca_key)?;

    let mut leaf_params = CertificateParams::default();
    leaf_params.is_ca = IsCa::NoCa;
    leaf_params
        .distinguished_name
        .push(DnType::CommonName, "apollo-loopback");
    leaf_params
        .subject_alt_names
        .push(SanType::IpAddress(std::net::IpAddr::V4(
            std::net::Ipv4Addr::LOCALHOST,
        )));
    leaf_params
        .extended_key_usages
        .push(ExtendedKeyUsagePurpose::ServerAuth);
    let leaf_key = KeyPair::generate()?;
    let leaf_cert = leaf_params.signed_by(&leaf_key, &issuer)?;

    let ca_pem = ca_cert.pem();
    let leaf_pem = leaf_cert.pem();

    let leaf_der = CertificateDer::from(leaf_cert.der().to_vec());
    let ca_der = CertificateDer::from(ca_cert.der().to_vec());
    let key_der = PrivateKeyDer::Pkcs8(leaf_key.serialize_der().into());

    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let mut server_config = ServerConfig::builder_with_provider(provider.into())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .context("tls protocol versions")?
        .with_no_client_auth()
        .with_single_cert(vec![leaf_der, ca_der], key_der)
        .context("tls server config")?;
    server_config.alpn_protocols = vec![b"http/1.1".to_vec()];
    server_config.max_early_data_size = 0;
    server_config.send_tls13_tickets = 0;

    let acceptor = TlsAcceptor::from(Arc::new(server_config));

    Ok((
        InstanceTls {
            ca_cert_pem: ca_pem,
            acceptor,
        },
        leaf_pem,
    ))
}

pub fn ca_root_store(pem: &str) -> Result<RootCertStore> {
    let mut roots = RootCertStore::empty();
    let mut reader = std::io::Cursor::new(pem.as_bytes());
    for cert in rustls_pemfile::certs(&mut reader) {
        roots.add(cert?)?;
    }
    Ok(roots)
}
