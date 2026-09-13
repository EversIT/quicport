//! Ports `ensureTcpListener`/the TCP-tunnel-route flow from
//! `apps/tunnel-server/src/main.ts`: one shared `TcpListener` per
//! registered remote port (bound once, not per connection, and shared
//! across every replica that registers the same port), piping each
//! inbound TCP connection to a QUIC stream on whichever replica the
//! registry picks.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tunnel_protocol_rs::framing::{
    read_sealed_chunk_or_eof, write_sealed_chunk, write_sealed_json_frame,
};
use tunnel_protocol_rs::{StreamOpen, TcpOpen, BODY_CHUNK_BYTES};

use crate::registry::RoundRobinRegistry;

/// Tracks the one `TcpListener` bound per port, so registering the same
/// port from a second replica doesn't try to bind it twice.
#[derive(Default)]
pub struct TcpListenerRegistry {
    active_ports: Mutex<HashMap<u16, ()>>,
}

impl TcpListenerRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Binds a listener for `port` the first time it's asked for; a second
    /// call for a port already being served is a no-op (the existing
    /// listener already forwards to whichever replica the registry picks,
    /// which now includes the newly-registered one).
    pub fn ensure_listener(self: &Arc<Self>, port: u16, connections: Arc<RoundRobinRegistry<u16>>) {
        let mut active = self.active_ports.lock().unwrap();
        if active.contains_key(&port) {
            return;
        }
        active.insert(port, ());
        drop(active);

        let registry_self = Arc::clone(self);
        tokio::spawn(async move {
            let addr: SocketAddr = format!("[::]:{port}").parse().expect("valid port");
            let listener = match TcpListener::bind(addr).await {
                Ok(listener) => listener,
                Err(err) => {
                    eprintln!("[tunnel-server-rs] failed to bind TCP tunnel port {port}: {err}");
                    registry_self.active_ports.lock().unwrap().remove(&port);
                    return;
                }
            };
            println!("[tunnel-server-rs] TCP tunnel listening on [::]:{port}");

            loop {
                let (socket, _peer) = match listener.accept().await {
                    Ok(pair) => pair,
                    Err(err) => {
                        eprintln!("[tunnel-server-rs] TCP accept error on port {port}: {err}");
                        continue;
                    }
                };
                let Some(connection) = connections.pick(&port) else {
                    // No replica currently serves this port - drop the
                    // connection rather than hold it open with nowhere to
                    // send it.
                    continue;
                };
                tokio::spawn(async move {
                    if let Err(err) = pipe_tcp_connection(socket, connection, port).await {
                        eprintln!("[tunnel-server-rs] TCP tunnel stream error: {err}");
                    }
                });
            }
        });
    }
}

async fn pipe_tcp_connection(
    socket: tokio::net::TcpStream,
    connection: Arc<crate::registry::ClientConnection>,
    port: u16,
) -> anyhow::Result<()> {
    let route = connection
        .tcp_routes
        .get(&port)
        .ok_or_else(|| anyhow::anyhow!("connection has no route for port {port}"))?;
    let local_target = route.local_target.clone();
    let remote_port = port;

    let (mut send, mut recv) = connection.connection.open_bi().await?;
    write_sealed_json_frame(
        &mut send,
        &connection.key,
        &StreamOpen::TcpOpen(TcpOpen {
            remote_port,
            local_target,
        }),
    )
    .await?;

    let (mut socket_read, mut socket_write) = socket.into_split();
    let key_for_write = connection.key;
    let key_for_read = connection.key;

    let upload = async move {
        let mut buf = vec![0u8; BODY_CHUNK_BYTES];
        loop {
            let n = socket_read.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            write_sealed_chunk(&mut send, &key_for_write, &buf[..n]).await?;
        }
        send.finish().ok();
        Ok::<(), anyhow::Error>(())
    };

    let download = async move {
        while let Some(chunk) = read_sealed_chunk_or_eof(&mut recv, &key_for_read).await? {
            socket_write.write_all(&chunk).await?;
        }
        Ok::<(), anyhow::Error>(())
    };

    let (upload_result, download_result) = tokio::join!(upload, download);
    upload_result?;
    download_result?;
    Ok(())
}
