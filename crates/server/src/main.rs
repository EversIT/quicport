use std::net::SocketAddr;
use std::sync::Arc;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use tunnel_server_rs::{accept_handshake, bind, BackendClient, TokenValidator};

fn decode_env_pem(name: &str) -> anyhow::Result<String> {
    let value = std::env::var(name)
        .map_err(|_| anyhow::anyhow!("{name} is required (base64-encoded PEM)"))?;
    let bytes = BASE64.decode(value)?;
    Ok(String::from_utf8(bytes)?)
}

fn env_or(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_string())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    rustls::crypto::ring::default_provider()
        .install_default()
        .expect("no other rustls crypto provider installed yet");

    let control_quic_port: u16 = env_or(
        "CONTROL_QUIC_PORT",
        &tunnel_server_rs::DEFAULT_CONTROL_QUIC_PORT.to_string(),
    )
    .parse()?;
    let server_cert_pem = decode_env_pem("TUNNEL_CONTROL_TLS_CERT")?;
    let server_key_pem = decode_env_pem("TUNNEL_CONTROL_TLS_KEY")?;
    let ca_pem = decode_env_pem("TUNNEL_CA_CERT")?;
    let backend_url =
        std::env::var("BACKEND_URL").map_err(|_| anyhow::anyhow!("BACKEND_URL is required"))?;
    let internal_secret = std::env::var("TUNNEL_INTERNAL_SECRET").ok();

    let addr: SocketAddr = format!("[::]:{control_quic_port}").parse()?;
    let endpoint = bind(addr, &server_cert_pem, &server_key_pem, &ca_pem)?;
    println!("[tunnel-server-rs] control-plane QUIC listener on [::]:{control_quic_port}");

    let validator: Arc<dyn TokenValidator> =
        Arc::new(BackendClient::new(backend_url, internal_secret));

    while let Some(incoming) = endpoint.accept().await {
        let validator = Arc::clone(&validator);
        tokio::spawn(async move {
            let connection = match incoming.await {
                Ok(connection) => connection,
                Err(err) => {
                    eprintln!("[tunnel-server-rs] connection setup failed: {err}");
                    return;
                }
            };
            let remote = connection.remote_address();

            match accept_handshake(&connection, validator.as_ref()).await {
                Ok(Ok((tunnel_id, ack))) => {
                    println!(
                        "[tunnel-server-rs] client connected (tunnel {tunnel_id}) from {remote}: {} route(s)",
                        ack.routes.len()
                    );
                    // Phase 2+ wires HTTP/TCP forwarding onto this
                    // connection; for now just keep it open until the
                    // client goes away.
                    let _ = connection.closed().await;
                    println!("[tunnel-server-rs] client disconnected (tunnel {tunnel_id})");
                }
                Ok(Err(error)) => {
                    eprintln!(
                        "[tunnel-server-rs] handshake rejected from {remote}: {}",
                        error.message
                    );
                    connection.close(4003u32.into(), b"invalid token");
                }
                Err(err) => {
                    eprintln!("[tunnel-server-rs] handshake failed from {remote}: {err}");
                }
            }
        });
    }

    Ok(())
}
