use crate::metrics::Counters;
use async_trait::async_trait;
use quicport_protocol::RouteConfig;
use serde::{Deserialize, Serialize};
pub enum ValidateOutcome {
    Valid {
        tunnel_id: String,
        routes: Vec<RouteConfig>,
    },
    Invalid,
}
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
    status2xx: u64,
    status3xx: u64,
    status4xx: u64,
    status5xx: u64,
}
#[derive(Debug, Deserialize, Default)]
struct PushMetricsResponse {
    #[serde(default)]
    suspended: bool,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    pub time: String,
    #[serde(rename = "type")]
    pub entry_type: LogEntryType,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}
#[derive(Serialize, Clone, Copy)]
#[serde(rename_all = "kebab-case")]
pub enum LogEntryType {
    Http,
    TcpOpen,
    TcpClose,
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
            status2xx: counters.status_2xx,
            status3xx: counters.status_3xx,
            status4xx: counters.status_4xx,
            status5xx: counters.status_5xx,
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
            Ok(response) => {
                eprintln!(
                    "[quicport-server] push_metrics for tunnel {tunnel_id} rejected by backend: {}",
                    response.status()
                );
                false
            }
            Err(err) => {
                eprintln!("[quicport-server] push_metrics for tunnel {tunnel_id} failed: {err}");
                false
            }
        }
    }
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
        match request.send().await {
            Ok(response) if response.status().is_success() => {}
            Ok(response) => {
                eprintln!(
                    "[quicport-server] push_logs for tunnel {tunnel_id} rejected by backend: {}",
                    response.status()
                );
            }
            Err(err) => {
                eprintln!("[quicport-server] push_logs for tunnel {tunnel_id} failed: {err}");
            }
        }
    }
}
#[async_trait]
impl TokenValidator for BackendClient {
    async fn validate(&self, token: &str) -> ValidateOutcome {
        let mut request = self
            .http
            .post(format!("{}/api/v1/tunnels/validate", self.backend_url))
            .json(&serde_json::json!({ "token" : token }));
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
#[derive(Debug, Deserialize)]
struct HostnameExistsResponse {
    #[serde(default)]
    exists: bool,
}

#[async_trait]
impl crate::control_plane::ControlPlane for BackendClient {
    async fn hostname_exists(&self, hostname: &str) -> bool {
        let request = self.with_internal_auth(
            self.http
                .get(format!(
                    "{}/api/v1/tunnels/routes/hostname-exists",
                    self.backend_url
                ))
                .query(&[("hostname", hostname)]),
        );
        let Ok(response) = request.send().await else {
            return false;
        };
        if !response.status().is_success() {
            return false;
        }
        response
            .json::<HostnameExistsResponse>()
            .await
            .map(|body| body.exists)
            .unwrap_or(false)
    }

    /// Passes the request through to the backend unchanged.
    async fn bootstrap(&self, request_body: &[u8]) -> crate::control_plane::BootstrapReply {
        let request = self.with_internal_auth(
            self.http
                .post(format!("{}/api/v1/tunnels/bootstrap", self.backend_url))
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(request_body.to_vec()),
        );
        let response = match request.send().await {
            Ok(response) => response,
            Err(_) => {
                return crate::control_plane::BootstrapReply::json(
                    502,
                    &serde_json::json!({ "error": "failed to reach the control plane" }),
                )
            }
        };
        let status = response.status().as_u16();
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/json")
            .to_string();
        let body = response.bytes().await.unwrap_or_default().to_vec();
        crate::control_plane::BootstrapReply {
            status,
            content_type,
            body,
        }
    }

    async fn push_metrics(
        &self,
        tunnel_id: &str,
        replicas: &[ReplicaInfo],
        bytes_delta: u64,
        counters: Counters,
    ) -> bool {
        BackendClient::push_metrics(self, tunnel_id, replicas, bytes_delta, counters).await
    }

    async fn push_logs(&self, tunnel_id: &str, entries: &[LogEntry]) {
        BackendClient::push_logs(self, tunnel_id, entries).await
    }
}

#[cfg(any(test, feature = "test-support"))]
pub mod test_support {
    use super::*;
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
