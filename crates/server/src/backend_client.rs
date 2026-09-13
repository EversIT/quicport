use async_trait::async_trait;
use serde::Deserialize;
use tunnel_protocol_rs::RouteConfig;

pub enum ValidateOutcome {
    Valid {
        tunnel_id: String,
        routes: Vec<RouteConfig>,
    },
    Invalid,
}

/// Abstracts the backend `validateToken` call so `quic_listener` can be
/// exercised in tests without a real NestJS backend - `BackendClient` is
/// the only production implementation.
#[async_trait]
pub trait TokenValidator: Send + Sync {
    async fn validate(&self, token: &str) -> ValidateOutcome;
}

pub struct BackendClient {
    http: reqwest::Client,
    backend_url: String,
    internal_secret: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ValidateTokenResponse {
    valid: bool,
    #[serde(default)]
    tunnel_id: Option<String>,
    #[serde(default)]
    routes: Option<Vec<RouteConfig>>,
}

impl BackendClient {
    pub fn new(backend_url: String, internal_secret: Option<String>) -> Self {
        Self {
            http: reqwest::Client::new(),
            backend_url,
            internal_secret,
        }
    }
}

#[async_trait]
impl TokenValidator for BackendClient {
    /// Ports `validateToken` from `apps/tunnel-server/src/main.ts`
    /// unchanged: `POST ${BACKEND_URL}/api/v1/tunnels/validate` with the
    /// internal auth header, `{valid:false}` on any non-2xx response or
    /// request failure (mirrors the TS version's catch-all - a transient
    /// backend outage should reject the connection, not crash the process).
    async fn validate(&self, token: &str) -> ValidateOutcome {
        let mut request = self
            .http
            .post(format!("{}/api/v1/tunnels/validate", self.backend_url))
            .json(&serde_json::json!({ "token": token }));

        if let Some(secret) = &self.internal_secret {
            request = request.header("x-tunnel-internal-secret", secret);
        }

        let response = match request.send().await {
            Ok(response) if response.status().is_success() => response,
            _ => return ValidateOutcome::Invalid,
        };

        let body: ValidateTokenResponse = match response.json().await {
            Ok(body) => body,
            Err(_) => return ValidateOutcome::Invalid,
        };

        match (body.valid, body.tunnel_id, body.routes) {
            (true, Some(tunnel_id), Some(routes)) => ValidateOutcome::Valid { tunnel_id, routes },
            _ => ValidateOutcome::Invalid,
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
pub mod test_support {
    use super::*;

    /// A `TokenValidator` that accepts exactly one configured token and
    /// rejects everything else - lets `quic_listener`'s handshake logic be
    /// tested without a real backend.
    pub struct FixedTokenValidator {
        pub accepted_token: String,
        pub tunnel_id: String,
        pub routes: Vec<RouteConfig>,
    }

    #[async_trait]
    impl TokenValidator for FixedTokenValidator {
        async fn validate(&self, token: &str) -> ValidateOutcome {
            if token == self.accepted_token {
                ValidateOutcome::Valid {
                    tunnel_id: self.tunnel_id.clone(),
                    routes: self.routes.clone(),
                }
            } else {
                ValidateOutcome::Invalid
            }
        }
    }
}
