//! The private CA behind the QUIC control plane: the server certificate the
//! clients pin, and the client certificates handed out on bootstrap.
use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose,
};
use sha2::{Digest, Sha256};
use time::{Duration, OffsetDateTime};

const CA_VALIDITY_DAYS: i64 = 3650;
const SERVER_CERT_VALIDITY_DAYS: i64 = 825;
const CLIENT_CERT_VALIDITY_DAYS: i64 = 365;

pub struct PemPair {
    pub cert: String,
    pub key: String,
}

fn validity(params: &mut CertificateParams, days: i64) {
    let now = OffsetDateTime::now_utc();
    // A little slack for clients whose clock runs behind.
    params.not_before = now - Duration::hours(1);
    params.not_after = now + Duration::days(days);
}

pub fn generate_ca(common_name: &str) -> Result<PemPair, rcgen::Error> {
    let key = KeyPair::generate()?;
    let mut params = CertificateParams::new(Vec::<String>::new())?;
    params
        .distinguished_name
        .push(DnType::CommonName, common_name);
    params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    params.key_usages = vec![
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::CrlSign,
        KeyUsagePurpose::DigitalSignature,
    ];
    validity(&mut params, CA_VALIDITY_DAYS);
    let cert = params.self_signed(&key)?;
    Ok(PemPair {
        cert: cert.pem(),
        key: key.serialize_pem(),
    })
}

/// A loaded CA that can sign server and client certificates.
pub struct CertAuthority {
    issuer: Issuer<'static, KeyPair>,
    cert_pem: String,
}

impl CertAuthority {
    pub fn from_pem(cert_pem: &str, key_pem: &str) -> Result<Self, rcgen::Error> {
        let key = KeyPair::from_pem(key_pem)?;
        let issuer = Issuer::from_ca_cert_pem(cert_pem, key)?;
        Ok(Self {
            issuer,
            cert_pem: cert_pem.to_string(),
        })
    }

    pub fn cert_pem(&self) -> &str {
        &self.cert_pem
    }

    /// Certificate for the QUIC control plane, valid for `hostnames`.
    pub fn issue_server(&self, hostnames: Vec<String>) -> Result<PemPair, rcgen::Error> {
        let key = KeyPair::generate()?;
        let common_name = hostnames.first().cloned().unwrap_or_default();
        let mut params = CertificateParams::new(hostnames)?;
        params
            .distinguished_name
            .push(DnType::CommonName, common_name);
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        validity(&mut params, SERVER_CERT_VALIDITY_DAYS);
        let cert = params.signed_by(&key, &self.issuer)?;
        Ok(PemPair {
            cert: cert.pem(),
            key: key.serialize_pem(),
        })
    }

    /// Client certificate for one tunnel (CN = tunnel id).
    pub fn issue_client(&self, tunnel_id: &str) -> Result<PemPair, rcgen::Error> {
        let key = KeyPair::generate()?;
        let mut params = CertificateParams::new(Vec::<String>::new())?;
        params
            .distinguished_name
            .push(DnType::CommonName, tunnel_id);
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
        validity(&mut params, CLIENT_CERT_VALIDITY_DAYS);
        let cert = params.signed_by(&key, &self.issuer)?;
        Ok(PemPair {
            cert: cert.pem(),
            key: key.serialize_pem(),
        })
    }
}

/// Tokens are stored as lowercase hex SHA-256, never in plain text.
pub fn hash_token(token: &str) -> String {
    Sha256::digest(token.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A new random token (`qp_` + 43 URL-safe base64 characters, 256 bit).
pub fn generate_token() -> String {
    use base64::Engine;
    let bytes: [u8; 32] = rand::random();
    format!(
        "qp_{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issued_certificates_chain_to_the_ca() {
        let ca = generate_ca("quicport test CA").unwrap();
        let authority = CertAuthority::from_pem(&ca.cert, &ca.key).unwrap();
        let server = authority
            .issue_server(vec!["tunnel.example.com".to_string()])
            .unwrap();
        let client = authority.issue_client("home").unwrap();
        // The server TLS config accepts both: it parses the CA as client
        // root and the server pair as its own identity.
        let _ = rustls::crypto::ring::default_provider().install_default();
        crate::tls::build_server_tls_config(&server.cert, &server.key, &ca.cert).unwrap();
        assert!(client.cert.contains("BEGIN CERTIFICATE"));
        assert!(client.key.contains("PRIVATE KEY"));
    }

    #[test]
    fn token_hash_is_hex_sha256() {
        assert_eq!(
            hash_token("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let token = generate_token();
        assert!(token.starts_with("qp_"));
        assert_eq!(token.len(), 46);
    }
}
