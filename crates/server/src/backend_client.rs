use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tunnel_protocol_rs::RouteConfig;

use crate::metrics::Counters;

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

/// Informational replica metadata reported alongside metrics - mirrors the
/// old `ClientConnection.replica` shape exactly (dashboard's Overview tab
/// reads these fields), none of it trusted for anything security-relevant.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplicaInfo {
    pub id: String,
    pub hostname: String,
    pub platform: String,
    pub arch: String,
    pub origin_ip: String,
    pub connected_at: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PushMetricsPayload<'a> {
    tunnel_id: &'a str,
    connected_replicas: usize,
    replicas: &'a [ReplicaInfo],
    bytes_delta: u64,
    requests_total: u64,
    errors_total: u64,
}

#[derive(Debug, Deserialize, Default)]
struct PushMetricsResponse {
    #[serde(default)]
    suspended: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    pub timestamp: String,
    pub message: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PushLogsPayload<'a> {
    tunnel_id: &'a str,
    entries: &'a [LogEntry],
}

impl BackendClient {
    pub fn new(backend_url: String, internal_secret: Option<String>) -> Self {
        Self {
            http: reqwest::Client::new(),
            backend_url,
            internal_secret,
        }
    }

    fn with_internal_auth(&self, builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match &self.internal_secret {
            Some(secret) => builder.header("x-tunnel-internal-secret", secret),
            None => builder,
        }
    }

    /// Ports `pushMetrics` - pushes accumulated request/error/byte counts
    /// plus the currently-connected replica list for one tunnel, and
    /// returns whether the backend says this tunnel is billing-suspended
    /// (the caller is responsible for force-closing its connections when
    /// this is `true`, mirroring the old close-with-code-4003 behavior).
    /// Failures are swallowed (never suspend on a transient backend
    /// outage) - the next interval tries again.
    pub async fn push_metrics(
        &self,
        tunnel_id: &str,
        replicas: &[ReplicaInfo],
        bytes_delta: u64,
        counters: Counters,
    ) -> bool {
        let payload = PushMetricsPayload {
            tunnel_id,
            connected_replicas: replicas.len(),
            replicas,
            bytes_delta,
            requests_total: counters.requests_total,
            errors_total: counters.errors_total,
        };

        let request = self.with_internal_auth(
            self.http
                .post(format!(
                    "{}/api/v1/tunnels/internal/metrics",
                    self.backend_url
                ))
                .json(&payload),
        );

        match request.send().await {
            Ok(response) if response.status().is_success() => response
                .json::<PushMetricsResponse>()
                .await
                .map(|body| body.suspended)
                .unwrap_or(false),
            _ => false,
        }
    }

    /// Ports `pushLogs` - best-effort, failures are swallowed (same
    /// reasoning as `push_metrics`; logs are diagnostic, not
    /// load-bearing).
    pub async fn push_logs(&self, tunnel_id: &str, entries: &[LogEntry]) {
        if entries.is_empty() {
            return;
        }
        let payload = PushLogsPayload { tunnel_id, entries };
        let request = self.with_internal_auth(
            self.http
                .post(format!("{}/api/v1/tunnels/internal/logs", self.backend_url))
                .json(&payload),
        );
        let _ = request.send().await;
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
