use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use quinn::crypto::rustls::QuicClientConfig;
use quinn::{ClientConfig, Endpoint, TransportConfig};

use crate::tls::TlsError;

const MAX_IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const KEEP_ALIVE_INTERVAL: Duration = Duration::from_secs(15);

#[derive(Debug, thiserror::Error)]
pub enum ConnectError {
    #[error(transparent)]
    Tls(#[from] TlsError),
    #[error(transparent)]
    Rustls(#[from] rustls::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Connect(#[from] quinn::ConnectError),
    #[error(transparent)]
    Connection(#[from] quinn::ConnectionError),
    #[error("no DNS record resolved for {0}")]
    NoAddress(String),
    #[error(transparent)]
    NoInitialCipherSuite(#[from] quinn::crypto::rustls::NoInitialCipherSuite),
}

fn transport_config() -> TransportConfig {
    let mut transport = TransportConfig::default();
    transport.max_idle_timeout(Some(MAX_IDLE_TIMEOUT.try_into().unwrap()));
    transport.keep_alive_interval(Some(KEEP_ALIVE_INTERVAL));
    transport
}

/// Dials the tunnel-server's control-plane QUIC endpoint at
/// `host:quic_port`, presenting the bootstrap-issued client identity and
/// verifying the server against the private CA. Mirrors the old `new
/// WebSocket(url, {cert, key, ca})` connect step.
pub async fn connect(
    host: &str,
    quic_port: u16,
    client_cert_pem: &str,
    client_key_pem: &str,
    ca_pem: &str,
) -> Result<quinn::Connection, ConnectError> {
    let rustls_config =
        crate::tls::build_client_tls_config(client_cert_pem, client_key_pem, ca_pem)?;
    let quic_crypto: QuicClientConfig = rustls_config.try_into()?;
    let mut client_config = ClientConfig::new(Arc::new(quic_crypto));
    client_config.transport_config(Arc::new(transport_config()));

    let remote: SocketAddr = tokio::net::lookup_host((host, quic_port))
        .await?
        .next()
        .ok_or_else(|| ConnectError::NoAddress(host.to_string()))?;

    // Binds an ephemeral local UDP socket - unlike a TCP client this
    // doesn't need to match the remote's address family ahead of time in
    // any special way, quinn handles v4/v6 per the resolved `remote`.
    let bind_addr: SocketAddr = if remote.is_ipv6() {
        "[::]:0".parse().unwrap()
    } else {
        "0.0.0.0:0".parse().unwrap()
    };
    let mut endpoint = Endpoint::client(bind_addr)?;
    endpoint.set_default_client_config(client_config);

    let connection = endpoint.connect(remote, host)?.await?;
    Ok(connection)
}
