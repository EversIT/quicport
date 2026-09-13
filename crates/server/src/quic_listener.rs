use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use quinn::crypto::rustls::QuicServerConfig;
use quinn::{Endpoint, ServerConfig, TransportConfig};
use tunnel_protocol_rs::framing::{read_json_frame, write_json_frame};
use tunnel_protocol_rs::{HandshakeAck, HandshakeError, HandshakeMessage, HandshakeResult};

use crate::backend_client::{TokenValidator, ValidateOutcome};
use crate::tls::TlsError;

/// QUIC's own PING/idle-timeout supersede the old WS ping/pong band-aid -
/// an idle connection is proactively kept alive, and one that's genuinely
/// gone (e.g. the client's NAT mapping died) is cleaned up automatically
/// without either side needing to notice and reconnect by hand.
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

/// Binds the control-plane QUIC endpoint on `addr`. Replaces the old
/// `https.createServer({...}) + new WebSocketServer({server, path:
/// '/register'})` pair - there's no HTTP upgrade path here, `addr` is a UDP
/// socket accepting raw QUIC connections directly.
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

/// Reads the client's `HandshakeMessage` off the first bidirectional stream
/// it opens, validates the token against the backend, and writes back a
/// `HandshakeResult` - the in-band replacement for the old WS-upgrade
/// `Authorization: Bearer <token>` + `x-replica-*` headers, since a QUIC
/// connection carries no HTTP headers at the transport level.
///
/// Returns the accepted tunnel id/routes/replica-identifying handshake
/// message on success, so the caller can go on to register this
/// connection (and report its replica info alongside metrics, mirroring
/// the old `ClientConnection.replica`) - the connection itself is left
/// open either way; on rejection the caller is responsible for closing it
/// after this returns.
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
