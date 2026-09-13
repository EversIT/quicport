use serde::Deserialize;

/// tunnel-server's public bootstrap endpoint - deliberately not exposed as
/// an env var or CLI flag, same reasoning as the TS client: a customer has
/// no legitimate reason to point this anywhere else. The token is the only
/// input this process accepts from the outside.
pub const BOOTSTRAP_URL: &str = "https://tunnel.eversit.de/bootstrap";

#[derive(Debug, Clone)]
pub struct ConnectionInfo {
    pub server_host: String,
    pub quic_port: u16,
    pub client_cert: String,
    pub client_key: String,
    pub ca_cert: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BootstrapResponse {
    server_url: String,
    /// Not part of the bootstrap contract yet - the backend's
    /// `TunnelsController#bootstrap` needs an additive field for the QUIC
    /// control-plane port before this can go live for real (see the plan's
    /// "control handshake" decision). Falls back to
    /// `DEFAULT_CONTROL_QUIC_PORT` until that lands.
    #[serde(default)]
    quic_port: Option<u16>,
    client_cert: String,
    client_key: String,
    ca_cert: String,
}

#[derive(Debug, thiserror::Error)]
pub enum BootstrapError {
    #[error("failed to reach the tunnel service - check network connectivity and try again.")]
    Unreachable,
    #[error("bootstrap failed: HTTP {0} (check the token is correct and active)")]
    HttpStatus(u16),
    #[error("bootstrap response was missing required fields")]
    Malformed,
    #[error("bootstrap response had an invalid serverUrl: {0}")]
    InvalidServerUrl(String),
}

/// Ports `resolveConnectionInfo` from `apps/tunnel-client/src/main.ts`: the
/// token is the only credential this process takes from the outside -
/// everything else needed to connect (server host, mTLS client
/// certificate/key, CA) is fetched from `BOOTSTRAP_URL`, which mints a
/// fresh client certificate for this tunnel on every call. Refetched fully
/// on every process start, never cached/persisted.
pub async fn resolve_connection_info(token: &str) -> Result<ConnectionInfo, BootstrapError> {
    let client = reqwest::Client::new();
    let response = client
        .post(BOOTSTRAP_URL)
        .json(&serde_json::json!({ "token": token }))
        .send()
        .await
        .map_err(|_| BootstrapError::Unreachable)?;

    if !response.status().is_success() {
        return Err(BootstrapError::HttpStatus(response.status().as_u16()));
    }

    let body: BootstrapResponse = response
        .json()
        .await
        .map_err(|_| BootstrapError::Malformed)?;

    let server_host = extract_host(&body.server_url)
        .ok_or_else(|| BootstrapError::InvalidServerUrl(body.server_url.clone()))?;

    Ok(ConnectionInfo {
        server_host,
        quic_port: body
            .quic_port
            .unwrap_or(tunnel_server_addr::DEFAULT_CONTROL_QUIC_PORT),
        client_cert: body.client_cert,
        client_key: body.client_key,
        ca_cert: body.ca_cert,
    })
}

/// `serverUrl` today is a `wss://host[:port]/...`-shaped URL (see the TS
/// client) - only the host matters here since the QUIC port is separate.
fn extract_host(server_url: &str) -> Option<String> {
    let without_scheme = server_url.split("://").nth(1).unwrap_or(server_url);
    let host_and_maybe_port = without_scheme.split('/').next()?;
    let host = host_and_maybe_port.split(':').next()?;
    if host.is_empty() {
        None
    } else {
        Some(host.to_string())
    }
}

/// Kept as its own tiny module so `DEFAULT_CONTROL_QUIC_PORT`'s single
/// source of truth is `tunnel_server_rs`, not duplicated here - but this
/// crate can't depend on that binary crate's *library* target at normal
/// (non-dev) dependency time without risking a cycle once `tunnel_server_rs`
/// grows a dev-dependency back on this crate for integration tests, so the
/// value is just mirrored with a test asserting it stays in sync.
mod tunnel_server_addr {
    pub const DEFAULT_CONTROL_QUIC_PORT: u16 = 8444;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_host_from_a_wss_url() {
        assert_eq!(
            extract_host("wss://tunnel.eversit.de/register"),
            Some("tunnel.eversit.de".to_string())
        );
    }

    #[test]
    fn extracts_host_from_a_url_with_an_explicit_port() {
        assert_eq!(
            extract_host("wss://tunnel.eversit.de:8443/register"),
            Some("tunnel.eversit.de".to_string())
        );
    }

    #[test]
    fn default_quic_port_matches_the_server_crate() {
        assert_eq!(
            tunnel_server_addr::DEFAULT_CONTROL_QUIC_PORT,
            tunnel_server_rs::DEFAULT_CONTROL_QUIC_PORT
        );
    }
}
