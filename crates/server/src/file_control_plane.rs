//! Self-hosted mode: tunnels, tokens and routes come from a TOML file and
//! the server signs client certificates with its own CA. See
//! `examples/quicport.toml` for the format.
use crate::backend_client::{TokenValidator, ValidateOutcome};
use crate::control_plane::{BootstrapReply, ControlPlane};
use crate::pki::{hash_token, CertAuthority};
use async_trait::async_trait;
use quicport_protocol::RouteConfig;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileConfig {
    pub server: ServerSection,
    #[serde(default, rename = "tunnel")]
    pub tunnels: Vec<TunnelSection>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerSection {
    /// Hostname clients bootstrap against and dial for QUIC.
    pub public_hostname: String,
    /// QUIC port announced to clients (default 8444).
    #[serde(default)]
    pub quic_port: Option<u16>,
    /// PEM files, relative to the config file.
    pub ca_cert: PathBuf,
    pub ca_key: PathBuf,
    pub server_cert: PathBuf,
    pub server_key: PathBuf,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TunnelSection {
    pub id: String,
    /// `quicport-server token` prints a token and its hash.
    pub token_sha256: String,
    #[serde(default, rename = "route")]
    pub routes: Vec<RouteSection>,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum RouteProtocol {
    Http,
    Tcp,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RouteSection {
    pub protocol: RouteProtocol,
    /// HTTP routes: public hostname.
    #[serde(default)]
    pub hostname: Option<String>,
    /// TCP routes: public port on the server.
    #[serde(default)]
    pub remote_port: Option<u16>,
    /// Where the client forwards to: `http://127.0.0.1:3000` for HTTP
    /// (`127.0.0.1:3000` works too), `127.0.0.1:22` for TCP.
    pub local_target: String,
}

/// PEM material the server needs at startup.
pub struct TlsMaterial {
    pub ca_cert_pem: String,
    pub server_cert_pem: String,
    pub server_key_pem: String,
}

struct Tunnel {
    id: String,
    routes: Vec<RouteConfig>,
}

pub struct FileControlPlane {
    public_hostname: String,
    quic_port: u16,
    ca: CertAuthority,
    by_token_hash: HashMap<String, Tunnel>,
    hostnames: HashSet<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read {0}: {1}")]
    Read(PathBuf, std::io::Error),
    #[error("invalid config: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("invalid config: {0}")]
    Invalid(String),
    #[error("invalid CA: {0}")]
    Ca(#[from] rcgen::Error),
}

fn read(base: &Path, file: &Path) -> Result<String, ConfigError> {
    let path = if file.is_absolute() {
        file.to_path_buf()
    } else {
        base.join(file)
    };
    std::fs::read_to_string(&path).map_err(|err| ConfigError::Read(path, err))
}

impl FileControlPlane {
    pub fn load(path: &Path) -> Result<(Self, TlsMaterial), ConfigError> {
        let text =
            std::fs::read_to_string(path).map_err(|err| ConfigError::Read(path.into(), err))?;
        let config: FileConfig = toml::from_str(&text)?;
        let base = path.parent().unwrap_or(Path::new("."));
        let tls = TlsMaterial {
            ca_cert_pem: read(base, &config.server.ca_cert)?,
            server_cert_pem: read(base, &config.server.server_cert)?,
            server_key_pem: read(base, &config.server.server_key)?,
        };
        let ca_key_pem = read(base, &config.server.ca_key)?;
        let plane = Self::from_config(config, &tls.ca_cert_pem, &ca_key_pem)?;
        Ok((plane, tls))
    }

    pub fn from_config(
        config: FileConfig,
        ca_cert_pem: &str,
        ca_key_pem: &str,
    ) -> Result<Self, ConfigError> {
        let invalid = |msg: String| Err(ConfigError::Invalid(msg));
        let public_hostname = config.server.public_hostname.trim().to_ascii_lowercase();
        if public_hostname.is_empty() {
            return invalid("server.public_hostname is empty".into());
        }
        let mut ids = HashSet::new();
        let mut by_token_hash = HashMap::new();
        let mut hostnames = HashSet::new();
        let mut ports = HashSet::new();
        for tunnel in config.tunnels {
            if !ids.insert(tunnel.id.clone()) {
                return invalid(format!("tunnel id {:?} is used twice", tunnel.id));
            }
            let hash = tunnel.token_sha256.trim().to_ascii_lowercase();
            if hash.len() != 64 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
                return invalid(format!(
                    "tunnel {:?}: token_sha256 must be 64 hex characters",
                    tunnel.id
                ));
            }
            let mut routes = Vec::new();
            for route in tunnel.routes {
                let (hostname, remote_port) = match route.protocol {
                    RouteProtocol::Http => {
                        let Some(host) = route.hostname.map(|h| h.trim().to_ascii_lowercase())
                        else {
                            return invalid(format!(
                                "tunnel {:?}: http routes need a hostname",
                                tunnel.id
                            ));
                        };
                        if host == public_hostname {
                            return invalid(format!(
                                "tunnel {:?}: {host} is the server's own hostname",
                                tunnel.id
                            ));
                        }
                        if !hostnames.insert(host.clone()) {
                            return invalid(format!("hostname {host} is routed twice"));
                        }
                        (Some(host), None)
                    }
                    RouteProtocol::Tcp => {
                        let Some(port) = route.remote_port else {
                            return invalid(format!(
                                "tunnel {:?}: tcp routes need a remote_port",
                                tunnel.id
                            ));
                        };
                        if !ports.insert(port) {
                            return invalid(format!("remote_port {port} is routed twice"));
                        }
                        (None, Some(port))
                    }
                };
                // HTTP targets are URLs for the client; accept host:port too.
                let local_target = match route.protocol {
                    RouteProtocol::Http if !route.local_target.contains("://") => {
                        format!("http://{}", route.local_target.trim())
                    }
                    _ => route.local_target.trim().to_string(),
                };
                routes.push(RouteConfig {
                    protocol: match route.protocol {
                        RouteProtocol::Http => "HTTP".to_string(),
                        RouteProtocol::Tcp => "TCP".to_string(),
                    },
                    hostname,
                    remote_port,
                    local_target,
                    settings: None,
                });
            }
            if by_token_hash
                .insert(
                    hash,
                    Tunnel {
                        id: tunnel.id.clone(),
                        routes,
                    },
                )
                .is_some()
            {
                return invalid(format!(
                    "tunnel {:?} reuses another tunnel's token",
                    tunnel.id
                ));
            }
        }
        Ok(Self {
            public_hostname,
            quic_port: config
                .server
                .quic_port
                .unwrap_or(crate::DEFAULT_CONTROL_QUIC_PORT),
            ca: CertAuthority::from_pem(ca_cert_pem, ca_key_pem)?,
            by_token_hash,
            hostnames,
        })
    }

    pub fn public_hostname(&self) -> &str {
        &self.public_hostname
    }

    pub fn tunnel_count(&self) -> usize {
        self.by_token_hash.len()
    }

    fn find(&self, token: &str) -> Option<&Tunnel> {
        self.by_token_hash.get(&hash_token(token))
    }
}

#[async_trait]
impl TokenValidator for FileControlPlane {
    async fn validate(&self, token: &str) -> ValidateOutcome {
        match self.find(token) {
            Some(tunnel) => ValidateOutcome::Valid {
                tunnel_id: tunnel.id.clone(),
                routes: tunnel.routes.clone(),
            },
            None => ValidateOutcome::Invalid,
        }
    }
}

#[derive(Deserialize)]
struct BootstrapRequest {
    token: String,
}

#[async_trait]
impl ControlPlane for FileControlPlane {
    async fn hostname_exists(&self, hostname: &str) -> bool {
        self.hostnames.contains(&hostname.to_ascii_lowercase())
    }

    async fn bootstrap(&self, request_body: &[u8]) -> BootstrapReply {
        let Ok(request) = serde_json::from_slice::<BootstrapRequest>(request_body) else {
            return BootstrapReply::json(400, &serde_json::json!({ "valid": false }));
        };
        let Some(tunnel) = self.find(&request.token) else {
            return BootstrapReply::json(401, &serde_json::json!({ "valid": false }));
        };
        match self.ca.issue_client(&tunnel.id) {
            Ok(pair) => BootstrapReply::json(
                200,
                &serde_json::json!({
                    "valid": true,
                    "tunnelId": tunnel.id,
                    "serverUrl": format!("https://{}", self.public_hostname),
                    "quicPort": self.quic_port,
                    "clientCert": pair.cert,
                    "clientKey": pair.key,
                    "caCert": self.ca.cert_pem(),
                }),
            ),
            Err(err) => {
                eprintln!("[quicport-server] issuing a client certificate failed: {err}");
                BootstrapReply::json(500, &serde_json::json!({ "valid": false }))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pki::generate_ca;

    fn plane(toml_text: &str) -> Result<FileControlPlane, ConfigError> {
        let ca = generate_ca("test").unwrap();
        FileControlPlane::from_config(toml::from_str(toml_text)?, &ca.cert, &ca.key)
    }

    const CONFIG: &str = r#"
        [server]
        public_hostname = "Tunnel.Example.com"
        ca_cert = "ca.pem"
        ca_key = "ca.key"
        server_cert = "server.pem"
        server_key = "server.key"

        [[tunnel]]
        id = "home"
        token_sha256 = "0000000000000000000000000000000000000000000000000000000000000000"

        [[tunnel.route]]
        protocol = "http"
        hostname = "App.Example.com"
        local_target = "127.0.0.1:3000"

        [[tunnel.route]]
        protocol = "tcp"
        remote_port = 2222
        local_target = "127.0.0.1:22"
    "#;

    fn config_with_real_hash() -> String {
        CONFIG.replace(
            "0000000000000000000000000000000000000000000000000000000000000000",
            &hash_token("secret-token"),
        )
    }

    #[tokio::test]
    async fn validates_tokens_by_hash_and_returns_routes() {
        let plane = plane(&config_with_real_hash()).unwrap();
        match plane.validate("secret-token").await {
            ValidateOutcome::Valid { tunnel_id, routes } => {
                assert_eq!(tunnel_id, "home");
                assert_eq!(routes.len(), 2);
                assert_eq!(routes[0].protocol, "HTTP");
                assert_eq!(routes[0].hostname.as_deref(), Some("app.example.com"));
                assert_eq!(routes[0].local_target, "http://127.0.0.1:3000");
                assert_eq!(routes[1].local_target, "127.0.0.1:22");
                assert_eq!(routes[1].remote_port, Some(2222));
            }
            ValidateOutcome::Invalid => panic!("token should be valid"),
        }
        assert!(matches!(
            plane.validate("wrong").await,
            ValidateOutcome::Invalid
        ));
    }

    #[tokio::test]
    async fn only_routed_hostnames_may_get_certificates() {
        let plane = plane(&config_with_real_hash()).unwrap();
        assert!(plane.hostname_exists("APP.example.com").await);
        assert!(!plane.hostname_exists("other.example.com").await);
    }

    #[tokio::test]
    async fn bootstrap_issues_a_client_certificate() {
        let plane = plane(&config_with_real_hash()).unwrap();
        let reply = plane.bootstrap(br#"{"token":"secret-token"}"#).await;
        assert_eq!(reply.status, 200);
        let body: serde_json::Value = serde_json::from_slice(&reply.body).unwrap();
        assert_eq!(body["tunnelId"], "home");
        assert_eq!(body["serverUrl"], "https://tunnel.example.com");
        assert_eq!(body["quicPort"], 8444);
        assert!(body["clientCert"]
            .as_str()
            .unwrap()
            .contains("BEGIN CERTIFICATE"));

        assert_eq!(plane.bootstrap(br#"{"token":"nope"}"#).await.status, 401);
        assert_eq!(plane.bootstrap(b"not json").await.status, 400);
    }

    #[test]
    fn rejects_duplicate_hostnames_and_missing_fields() {
        let hash = hash_token("a");
        let base = r#"
            [server]
            public_hostname = "t.example.com"
            ca_cert = "a"
            ca_key = "a"
            server_cert = "a"
            server_key = "a"
        "#;
        let dup = format!(
            r#"{base}
            [[tunnel]]
            id = "a"
            token_sha256 = "{hash}"
            [[tunnel.route]]
            protocol = "http"
            hostname = "x.example.com"
            local_target = "127.0.0.1:1"
            [[tunnel.route]]
            protocol = "http"
            hostname = "X.example.com"
            local_target = "127.0.0.1:2"
            "#
        );
        assert!(matches!(plane(&dup), Err(ConfigError::Invalid(_))));
        let no_port = format!(
            r#"{base}
            [[tunnel]]
            id = "a"
            token_sha256 = "{hash}"
            [[tunnel.route]]
            protocol = "tcp"
            local_target = "127.0.0.1:1"
            "#
        );
        assert!(matches!(plane(&no_port), Err(ConfigError::Invalid(_))));
        let own_host = format!(
            r#"{base}
            [[tunnel]]
            id = "a"
            token_sha256 = "{hash}"
            [[tunnel.route]]
            protocol = "http"
            hostname = "t.example.com"
            local_target = "127.0.0.1:1"
            "#
        );
        assert!(matches!(plane(&own_host), Err(ConfigError::Invalid(_))));
    }
}
