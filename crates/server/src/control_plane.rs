//! Everything the server needs to ask "the outside world": which tokens are
//! valid, which hostnames may get a certificate, how a client bootstraps,
//! and where metrics/logs go.
//!
//! Two implementations ship with quicport:
//! - [`crate::file_control_plane::FileControlPlane`]: tunnels and routes from
//!   a TOML file, client certificates signed locally. No other service.
//! - [`crate::backend_client::BackendClient`]: delegates to an HTTP API, for
//!   operators who manage tunnels in their own backend (see `docs/http-control-plane.md`).
use crate::backend_client::{LogEntry, ReplicaInfo, TokenValidator};
use crate::metrics::Counters;
use async_trait::async_trait;

/// Raw HTTP answer to `POST /bootstrap` on the public hostname.
pub struct BootstrapReply {
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
}

impl BootstrapReply {
    pub fn json(status: u16, value: &serde_json::Value) -> Self {
        Self {
            status,
            content_type: "application/json".to_string(),
            body: serde_json::to_vec(value).unwrap_or_default(),
        }
    }
}

#[async_trait]
pub trait ControlPlane: TokenValidator {
    /// Whether the TLS terminator (Caddy `on_demand_tls`) may request a
    /// certificate for this hostname.
    async fn hostname_exists(&self, hostname: &str) -> bool;

    /// Answers a client's bootstrap request (`{"token": "..."}`) with its
    /// connection info and a fresh client certificate.
    async fn bootstrap(&self, request_body: &[u8]) -> BootstrapReply;

    /// Periodic traffic counters per tunnel. Returning `true` tells the
    /// server to disconnect the tunnel (e.g. suspended by the operator).
    async fn push_metrics(
        &self,
        _tunnel_id: &str,
        _replicas: &[ReplicaInfo],
        _bytes_delta: u64,
        _counters: Counters,
    ) -> bool {
        false
    }

    /// Request/connection log lines per tunnel.
    async fn push_logs(&self, _tunnel_id: &str, _entries: &[LogEntry]) {}
}
