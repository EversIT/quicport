use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::WebPkiClientVerifier;
use rustls::{RootCertStore, ServerConfig};
use std::sync::Arc;
pub const ALPN: &[u8] = b"eversit-tunnel/1";
#[derive(Debug, thiserror::Error)]
pub enum TlsError {
    #[error("invalid certificate PEM")]
    InvalidCert,
    #[error("invalid private key PEM")]
    InvalidKey,
    #[error("rustls config error: {0}")]
    Rustls(#[from] rustls::Error),
    #[error("failed to build the client certificate verifier")]
    VerifierBuild,
}
fn parse_certs(pem: &str) -> Result<Vec<CertificateDer<'static>>, TlsError> {
    let mut reader = pem.as_bytes();
    let certs = rustls_pemfile::certs(&mut reader)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| TlsError::InvalidCert)?;
    if certs.is_empty() {
        return Err(TlsError::InvalidCert);
    }
    Ok(certs)
}
fn parse_private_key(pem: &str) -> Result<PrivateKeyDer<'static>, TlsError> {
    let mut reader = pem.as_bytes();
    rustls_pemfile::private_key(&mut reader)
        .map_err(|_| TlsError::InvalidKey)?
        .ok_or(TlsError::InvalidKey)
}
pub fn build_server_tls_config(
    server_cert_pem: &str,
    server_key_pem: &str,
    ca_pem: &str,
) -> Result<ServerConfig, TlsError> {
    let mut roots = RootCertStore::empty();
    for cert in parse_certs(ca_pem)? {
        roots.add(cert).map_err(|_| TlsError::InvalidCert)?;
    }
    let client_verifier = WebPkiClientVerifier::builder(Arc::new(roots))
        .build()
        .map_err(|_| TlsError::VerifierBuild)?;
    let server_certs = parse_certs(server_cert_pem)?;
    let server_key = parse_private_key(server_key_pem)?;
    let mut config = ServerConfig::builder()
        .with_client_cert_verifier(client_verifier)
        .with_single_cert(server_certs, server_key)?;
    config.alpn_protocols = vec![ALPN.to_vec()];
    Ok(config)
}
#[cfg(test)]
mod tests {
    use super::*;
    struct TestCerts {
        ca_pem: String,
        server_cert_pem: String,
        server_key_pem: String,
    }
    fn generate_test_certs() -> TestCerts {
        let ca_key = rcgen::KeyPair::generate().unwrap();
        let mut ca_params = rcgen::CertificateParams::new(vec![]).unwrap();
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca_cert = ca_params.self_signed(&ca_key).unwrap();
        let ca_issuer = rcgen::Issuer::from_params(&ca_params, &ca_key);
        let server_key = rcgen::KeyPair::generate().unwrap();
        let server_params = rcgen::CertificateParams::new(vec!["tunnel.test".to_string()]).unwrap();
        let server_cert = server_params.signed_by(&server_key, &ca_issuer).unwrap();
        TestCerts {
            ca_pem: ca_cert.pem(),
            server_cert_pem: server_cert.pem(),
            server_key_pem: server_key.serialize_pem(),
        }
    }
    #[test]
    fn builds_a_valid_config_from_well_formed_pems() {
        let certs = generate_test_certs();
        let config =
            build_server_tls_config(&certs.server_cert_pem, &certs.server_key_pem, &certs.ca_pem)
                .unwrap();
        assert_eq!(config.alpn_protocols, vec![ALPN.to_vec()]);
    }
    #[test]
    fn rejects_garbage_cert_pem() {
        let certs = generate_test_certs();
        let err =
            build_server_tls_config("not a pem", &certs.server_key_pem, &certs.ca_pem).unwrap_err();
        assert!(matches!(err, TlsError::InvalidCert));
    }
    #[test]
    fn rejects_garbage_key_pem() {
        let certs = generate_test_certs();
        let err = build_server_tls_config(&certs.server_cert_pem, "not a pem", &certs.ca_pem)
            .unwrap_err();
        assert!(matches!(err, TlsError::InvalidKey));
    }
}
