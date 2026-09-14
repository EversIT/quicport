use crate::backend_client::{TokenValidator, ValidateOutcome};
use crate::tls::TlsError;
use quinn::crypto::rustls::QuicServerConfig;
use quinn::{Endpoint, ServerConfig, TransportConfig};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tunnel_protocol_rs::framing::{read_json_frame, write_json_frame};
use tunnel_protocol_rs::{HandshakeAck, HandshakeError, HandshakeMessage, HandshakeResult};
const MAX_IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const KEEP_ALIVE_INTERVAL: Duration = Duration::from_secs(15);
const MAX_CONCURRENT_BIDI_STREAMS: u32 = 1000;
#[derive(Debug, thiserror::Error)]
pub enum ListenerError {
    #[error(transparent)]
    Tls(#[from] TlsError),
    #[error(transparent)]
    Rustls(#[from] rustls::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    NoInitialCipherSuite(#[from] quinn::crypto::rustls::NoInitialCipherSuite),
}
fn transport_config() -> TransportConfig {
    let mut transport = TransportConfig::default();
    transport.max_idle_timeout(Some(MAX_IDLE_TIMEOUT.try_into().unwrap()));
    transport.keep_alive_interval(Some(KEEP_ALIVE_INTERVAL));
    transport.max_concurrent_bidi_streams(MAX_CONCURRENT_BIDI_STREAMS.into());
    transport
}
pub fn bind(
    addr: SocketAddr,
    server_cert_pem: &str,
    server_key_pem: &str,
    ca_pem: &str,
) -> Result<Endpoint, ListenerError> {
    let rustls_config =
        crate::tls::build_server_tls_config(server_cert_pem, server_key_pem, ca_pem)?;
    let quic_crypto: QuicServerConfig = rustls_config.try_into()?;
    let mut server_config = ServerConfig::with_crypto(Arc::new(quic_crypto));
    server_config.transport_config(Arc::new(transport_config()));
    Ok(Endpoint::server(server_config, addr)?)
}
#[derive(Debug, thiserror::Error)]
pub enum HandshakeAcceptError {
    #[error("connection closed before a handshake stream was opened")]
    NoHandshakeStream,
    #[error(transparent)]
    Connection(#[from] quinn::ConnectionError),
    #[error(transparent)]
    Framing(#[from] tunnel_protocol_rs::FrameError),
}
pub async fn accept_handshake(
    connection: &quinn::Connection,
    validator: &dyn TokenValidator,
) -> Result<Result<(String, HandshakeAck, HandshakeMessage), HandshakeError>, HandshakeAcceptError>
{
    let (mut send, mut recv) = connection
        .accept_bi()
        .await
        .map_err(HandshakeAcceptError::Connection)?;
    let handshake: HandshakeMessage = read_json_frame(&mut recv).await?;
    let outcome = validator.validate(&handshake.token).await;
    let result = match outcome {
        ValidateOutcome::Valid { tunnel_id, routes } => {
            let ack = HandshakeAck {
                tunnel_id: tunnel_id.clone(),
                routes,
            };
            write_json_frame(&mut send, &HandshakeResult::Ack(ack.clone())).await?;
            Ok((tunnel_id, ack, handshake))
        }
        ValidateOutcome::Invalid => {
            let error = HandshakeError {
                message: "Invalid token".to_string(),
            };
            write_json_frame(&mut send, &HandshakeResult::Error(error.clone())).await?;
            Err(error)
        }
    };
    send.finish().ok();
    Ok(result)
}
