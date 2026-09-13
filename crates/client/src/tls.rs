use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::{ClientConfig, RootCertStore};

pub const ALPN: &[u8] = b"eversit-tunnel/1";

#[derive(Debug, thiserror::Error)]
pub enum TlsError {
    #[error("invalid certificate PEM")]
    InvalidCert,
    #[error("invalid private key PEM")]
    InvalidKey,
    #[error(transparent)]
    Rustls(#[from] rustls::Error),
}

fn parse_certs(pem: &str) -> Result<Vec<CertificateDer<'static>>, TlsError> {
    let mut reader = pem.as_bytes();
    let certs = rustls_pemfile::certs(&mut reader)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| TlsError::InvalidCert)?;
    // See tunnel_server_rs's identical helper: garbage input parses as an
    // empty list, not an error - treat that as invalid too.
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

/// Builds the client's mTLS config: presents the bootstrap-issued
/// `client_cert`/`client_key` as its own identity, and verifies the
/// server's certificate against `ca_pem` only - not the system trust
/// store, since this is a private mTLS channel, not public HTTPS. Mirrors
/// the old `new WebSocket(url, {cert, key, ca})`.
pub fn build_client_tls_config(
    client_cert_pem: &str,
    client_key_pem: &str,
    ca_pem: &str,
) -> Result<ClientConfig, TlsError> {
    let mut roots = RootCertStore::empty();
    for cert in parse_certs(ca_pem)? {
        roots.add(cert).map_err(|_| TlsError::InvalidCert)?;
    }

    let client_certs = parse_certs(client_cert_pem)?;
    let client_key = parse_private_key(client_key_pem)?;

    let mut config = ClientConfig::builder()
        .with_root_certificates(roots)
        .with_client_auth_cert(client_certs, client_key)?;

    config.alpn_protocols = vec![ALPN.to_vec()];
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn generate_test_certs() -> (String, String, String) {
        let ca_key = rcgen::KeyPair::generate().unwrap();
        let mut ca_params = rcgen::CertificateParams::new(vec![]).unwrap();
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca_cert = ca_params.self_signed(&ca_key).unwrap();

        let client_key = rcgen::KeyPair::generate().unwrap();
        let client_params = rcgen::CertificateParams::new(vec![]).unwrap();
        let client_cert = client_params
            .signed_by(&client_key, &ca_cert, &ca_key)
            .unwrap();

        (ca_cert.pem(), client_cert.pem(), client_key.serialize_pem())
    }

    #[test]
    fn builds_a_valid_config_from_well_formed_pems() {
        let (ca_pem, client_cert_pem, client_key_pem) = generate_test_certs();
        let config = build_client_tls_config(&client_cert_pem, &client_key_pem, &ca_pem).unwrap();
        assert_eq!(config.alpn_protocols, vec![ALPN.to_vec()]);
    }

    #[test]
    fn rejects_garbage_cert_pem() {
        let (ca_pem, _, client_key_pem) = generate_test_certs();
        let err = build_client_tls_config("not a pem", &client_key_pem, &ca_pem).unwrap_err();
        assert!(matches!(err, TlsError::InvalidCert));
    }
}
