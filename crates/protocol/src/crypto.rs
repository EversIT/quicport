use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use hkdf::Hkdf;
use sha2::Sha256;
const HKDF_SALT: &[u8] = b"eversit-tunnel-e2e-v1";
const HKDF_INFO: &[u8] = b"tunnel-message-key";
const NONCE_BYTES: usize = 12;
const TAG_BYTES: usize = 16;
pub type TunnelKey = [u8; 32];
#[derive(Debug, thiserror::Error)]
pub enum CryptoError {
    #[error("ciphertext too short to contain a nonce and auth tag")]
    CiphertextTooShort,
    #[error("AEAD open failed (tampered ciphertext or wrong key)")]
    OpenFailed,
}
pub fn derive_tunnel_key(token: &str) -> TunnelKey {
    let hk = Hkdf::<Sha256>::new(Some(HKDF_SALT), token.as_bytes());
    let mut out = [0u8; 32];
    hk.expand(HKDF_INFO, &mut out)
        .expect("32 bytes is a valid HKDF-SHA256 output length");
    out
}
pub fn seal(key: &TunnelKey, plaintext: &[u8]) -> Vec<u8> {
    let cipher = Aes256Gcm::new(&Key::<Aes256Gcm>::from(*key));
    let mut nonce_bytes = [0u8; NONCE_BYTES];
    rand::fill(&mut nonce_bytes);
    let nonce = Nonce::from(nonce_bytes);
    let ciphertext = cipher
        .encrypt(&nonce, plaintext)
        .expect("encryption with a fresh random nonce and valid key cannot fail");
    let mut out = Vec::with_capacity(NONCE_BYTES + ciphertext.len());
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ciphertext);
    out
}
pub fn open(key: &TunnelKey, sealed: &[u8]) -> Result<Vec<u8>, CryptoError> {
    if sealed.len() < NONCE_BYTES + TAG_BYTES {
        return Err(CryptoError::CiphertextTooShort);
    }
    let (nonce_bytes, ciphertext) = sealed.split_at(NONCE_BYTES);
    let cipher = Aes256Gcm::new(&Key::<Aes256Gcm>::from(*key));
    let nonce = Nonce::try_from(nonce_bytes).map_err(|_| CryptoError::CiphertextTooShort)?;
    cipher
        .decrypt(&nonce, ciphertext)
        .map_err(|_| CryptoError::OpenFailed)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn derive_tunnel_key_is_deterministic() {
        let a = derive_tunnel_key("tok_abc123");
        let b = derive_tunnel_key("tok_abc123");
        assert_eq!(a, b);
    }
    #[test]
    fn derive_tunnel_key_differs_per_token() {
        let a = derive_tunnel_key("tok_abc123");
        let b = derive_tunnel_key("tok_xyz789");
        assert_ne!(a, b);
    }
    #[test]
    fn seal_open_round_trips() {
        let key = derive_tunnel_key("tok_abc123");
        let plaintext = b"{\"method\":\"GET\",\"path\":\"/\"}";
        let sealed = seal(&key, plaintext);
        let opened = open(&key, &sealed).unwrap();
        assert_eq!(opened, plaintext);
    }
    #[test]
    fn seal_open_round_trips_empty_plaintext() {
        let key = derive_tunnel_key("tok_abc123");
        let sealed = seal(&key, b"");
        let opened = open(&key, &sealed).unwrap();
        assert_eq!(opened, b"");
    }
    #[test]
    fn seal_produces_a_different_nonce_each_time() {
        let key = derive_tunnel_key("tok_abc123");
        let a = seal(&key, b"same plaintext");
        let b = seal(&key, b"same plaintext");
        assert_ne!(
            a, b,
            "reused nonces would break AES-GCM's security guarantees"
        );
    }
    #[test]
    fn open_rejects_wrong_key() {
        let key_a = derive_tunnel_key("tok_abc123");
        let key_b = derive_tunnel_key("tok_xyz789");
        let sealed = seal(&key_a, b"secret");
        assert!(matches!(
            open(&key_b, &sealed),
            Err(CryptoError::OpenFailed)
        ));
    }
    #[test]
    fn open_rejects_tampered_ciphertext() {
        let key = derive_tunnel_key("tok_abc123");
        let mut sealed = seal(&key, b"secret");
        let last = sealed.len() - 1;
        sealed[last] ^= 0xFF;
        assert!(matches!(open(&key, &sealed), Err(CryptoError::OpenFailed)));
    }
    #[test]
    fn open_rejects_too_short_input() {
        let key = derive_tunnel_key("tok_abc123");
        assert!(matches!(
            open(&key, b"short"),
            Err(CryptoError::CiphertextTooShort)
        ));
    }
}
