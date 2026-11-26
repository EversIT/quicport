use crate::backend_client::ReplicaInfo;
use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Arc, Mutex};
use tunnel_protocol_rs::{RouteConfig, TunnelKey};
pub struct ClientConnection {
    pub connection: quinn::Connection,
    pub tunnel_id: String,
    pub key: TunnelKey,
    pub replica: ReplicaInfo,
    pub http_routes: HashMap<String, RouteConfig>,
    pub tcp_routes: HashMap<u16, RouteConfig>,
}
pub struct RoundRobinRegistry<K: Eq + Hash + Clone> {
    members: Mutex<HashMap<K, Vec<Arc<ClientConnection>>>>,
    cursors: Mutex<HashMap<K, usize>>,
}
impl<K: Eq + Hash + Clone> Default for RoundRobinRegistry<K> {
    fn default() -> Self {
        Self {
            members: Mutex::new(HashMap::new()),
            cursors: Mutex::new(HashMap::new()),
        }
    }
}
impl<K: Eq + Hash + Clone> RoundRobinRegistry<K> {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn add(&self, key: K, connection: Arc<ClientConnection>) {
        self.members
            .lock()
            .unwrap()
            .entry(key)
            .or_default()
            .push(connection);
    }
    pub fn remove(&self, key: &K, connection: &Arc<ClientConnection>) {
        let mut members = self.members.lock().unwrap();
        if let Some(list) = members.get_mut(key) {
            list.retain(|c| !Arc::ptr_eq(c, connection));
            if list.is_empty() {
                members.remove(key);
                self.cursors.lock().unwrap().remove(key);
            }
        }
    }
    pub fn pick(&self, key: &K) -> Option<Arc<ClientConnection>> {
        let members = self.members.lock().unwrap();
        let list = members.get(key)?;
        if list.is_empty() {
            return None;
        }
        let mut cursors = self.cursors.lock().unwrap();
        let cursor = cursors.entry(key.clone()).or_insert(0);
        let picked = list[*cursor % list.len()].clone();
        *cursor = (*cursor + 1) % list.len();
        Some(picked)
    }
    pub fn count(&self, key: &K) -> usize {
        self.members
            .lock()
            .unwrap()
            .get(key)
            .map(|list| list.len())
            .unwrap_or(0)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    async fn dummy_connection() -> quinn::Connection {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let ca_key = rcgen::KeyPair::generate().unwrap();
        let mut ca_params = rcgen::CertificateParams::new(vec![]).unwrap();
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca_cert = ca_params.self_signed(&ca_key).unwrap();
        let ca_issuer = rcgen::Issuer::from_params(&ca_params, &ca_key);
        let server_key = rcgen::KeyPair::generate().unwrap();
        let server_params = rcgen::CertificateParams::new(vec!["127.0.0.1".to_string()]).unwrap();
        let server_cert = server_params.signed_by(&server_key, &ca_issuer).unwrap();
        let server_tls = crate::tls::build_server_tls_config(
            &server_cert.pem(),
            &server_key.serialize_pem(),
            &ca_cert.pem(),
        )
        .unwrap();
        let quic_server_crypto: quinn::crypto::rustls::QuicServerConfig =
            server_tls.try_into().unwrap();
        let server_config = quinn::ServerConfig::with_crypto(Arc::new(quic_server_crypto));
        let endpoint =
            quinn::Endpoint::server(server_config, "127.0.0.1:0".parse().unwrap()).unwrap();
        let server_port = endpoint.local_addr().unwrap().port();
        let server_task = tokio::spawn(async move {
            let incoming = endpoint.accept().await.unwrap();
            incoming.await.unwrap()
        });
        let client_key = rcgen::KeyPair::generate().unwrap();
        let client_params = rcgen::CertificateParams::new(vec![]).unwrap();
        let client_cert = client_params.signed_by(&client_key, &ca_issuer).unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(ca_cert.der().clone()).unwrap();
        let mut client_tls = rustls::ClientConfig::builder()
            .with_root_certificates(roots)
            .with_client_auth_cert(
                vec![client_cert.der().clone()],
                rustls::pki_types::PrivateKeyDer::try_from(client_key.serialize_der()).unwrap(),
            )
            .unwrap();
        client_tls.alpn_protocols = vec![crate::tls::ALPN.to_vec()];
        let quic_client_crypto: quinn::crypto::rustls::QuicClientConfig =
            client_tls.try_into().unwrap();
        let mut client_endpoint = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
        client_endpoint
            .set_default_client_config(quinn::ClientConfig::new(Arc::new(quic_client_crypto)));
        let client_connection = client_endpoint
            .connect(
                format!("127.0.0.1:{server_port}").parse().unwrap(),
                "127.0.0.1",
            )
            .unwrap()
            .await
            .unwrap();
        server_task.await.unwrap();
        client_connection
    }
    async fn fake_connection(tunnel_id: &str) -> Arc<ClientConnection> {
        Arc::new(ClientConnection {
            connection: dummy_connection().await,
            tunnel_id: tunnel_id.to_string(),
            key: [0u8; 32],
            replica: ReplicaInfo {
                id: "replica-1".to_string(),
                hostname: "test-host".to_string(),
                platform: "linux".to_string(),
                arch: "x64".to_string(),
                origin_ip: "127.0.0.1".to_string(),
                connected_at: "2026-01-01T00:00:00Z".to_string(),
            },
            http_routes: HashMap::new(),
            tcp_routes: HashMap::new(),
        })
    }
    #[tokio::test]
    async fn pick_returns_none_for_an_unknown_key() {
        let registry: RoundRobinRegistry<String> = RoundRobinRegistry::new();
        assert!(registry.pick(&"example.com".to_string()).is_none());
    }
    #[tokio::test]
    async fn add_then_pick_returns_the_single_member() {
        let registry: RoundRobinRegistry<String> = RoundRobinRegistry::new();
        let conn = fake_connection("tun_1").await;
        registry.add("example.com".to_string(), conn.clone());
        let picked = registry.pick(&"example.com".to_string()).unwrap();
        assert_eq!(picked.tunnel_id, "tun_1");
        assert_eq!(registry.count(&"example.com".to_string()), 1);
    }
    #[tokio::test]
    async fn pick_round_robins_across_members() {
        let registry: RoundRobinRegistry<String> = RoundRobinRegistry::new();
        let a = fake_connection("tun_a").await;
        let b = fake_connection("tun_b").await;
        registry.add("example.com".to_string(), a.clone());
        registry.add("example.com".to_string(), b.clone());
        let first = registry.pick(&"example.com".to_string()).unwrap();
        let second = registry.pick(&"example.com".to_string()).unwrap();
        let third = registry.pick(&"example.com".to_string()).unwrap();
        assert_ne!(first.tunnel_id, second.tunnel_id);
        assert_eq!(first.tunnel_id, third.tunnel_id);
    }
    #[tokio::test]
    async fn remove_only_removes_the_matching_connection_by_identity() {
        let registry: RoundRobinRegistry<String> = RoundRobinRegistry::new();
        let a = fake_connection("tun_a").await;
        let b = fake_connection("tun_a").await;
        registry.add("example.com".to_string(), a.clone());
        registry.add("example.com".to_string(), b.clone());
        assert_eq!(registry.count(&"example.com".to_string()), 2);
        registry.remove(&"example.com".to_string(), &a);
        assert_eq!(registry.count(&"example.com".to_string()), 1);
        let remaining = registry.pick(&"example.com".to_string()).unwrap();
        assert!(Arc::ptr_eq(&remaining, &b));
    }
    #[tokio::test]
    async fn removing_the_last_member_clears_the_key_entirely() {
        let registry: RoundRobinRegistry<String> = RoundRobinRegistry::new();
        let a = fake_connection("tun_a").await;
        registry.add("example.com".to_string(), a.clone());
        registry.remove(&"example.com".to_string(), &a);
        assert_eq!(registry.count(&"example.com".to_string()), 0);
        assert!(registry.pick(&"example.com".to_string()).is_none());
    }
}
