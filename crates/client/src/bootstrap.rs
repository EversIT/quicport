use serde::Deserialize;
/// `https://tunnel.example.com` -> `https://tunnel.example.com/bootstrap`.
/// A bare hostname gets `https://` in front.
pub fn bootstrap_url(server: &str) -> String {
    let server = server.trim().trim_end_matches('/');
    let with_scheme = if server.contains("://") {
        server.to_string()
    } else {
        format!("https://{server}")
    };
    format!("{with_scheme}/bootstrap")
}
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
pub async fn resolve_connection_info(
    server: &str,
    token: &str,
) -> Result<ConnectionInfo, BootstrapError> {
    let client = reqwest::Client::new();
    let response = client
        .post(bootstrap_url(server))
        .json(&serde_json::json!({ "token" : token }))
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
mod tunnel_server_addr {
    pub const DEFAULT_CONTROL_QUIC_PORT: u16 = 8444;
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extracts_host_from_a_wss_url() {
        assert_eq!(
            extract_host("wss://tunnel.example.com/register"),
            Some("tunnel.example.com".to_string())
        );
    }
    #[test]
    fn builds_the_bootstrap_url_from_a_server_address() {
        assert_eq!(
            bootstrap_url("tunnel.example.com"),
            "https://tunnel.example.com/bootstrap"
        );
        assert_eq!(
            bootstrap_url("https://tunnel.example.com/"),
            "https://tunnel.example.com/bootstrap"
        );
        assert_eq!(
            bootstrap_url("http://127.0.0.1:8080"),
            "http://127.0.0.1:8080/bootstrap"
        );
    }
    #[test]
    fn extracts_host_from_a_url_with_an_explicit_port() {
        assert_eq!(
            extract_host("wss://tunnel.example.com:8443/register"),
            Some("tunnel.example.com".to_string())
        );
    }
    #[test]
    fn default_quic_port_matches_the_server_crate() {
        assert_eq!(
            tunnel_server_addr::DEFAULT_CONTROL_QUIC_PORT,
            quicport_server::DEFAULT_CONTROL_QUIC_PORT
        );
    }
}
