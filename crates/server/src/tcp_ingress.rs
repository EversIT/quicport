use crate::backend_client::{LogEntry, LogEntryType};
use crate::logs::LogsStore;
use crate::registry::RoundRobinRegistry;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tunnel_protocol_rs::framing::{
    read_sealed_chunk_or_eof, write_sealed_chunk, write_sealed_json_frame,
};
use tunnel_protocol_rs::{StreamOpen, TcpOpen, BODY_CHUNK_BYTES};
#[derive(Default)]
pub struct TcpListenerRegistry {
    active_ports: Mutex<HashMap<u16, ()>>,
}
impl TcpListenerRegistry {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn ensure_listener(
        self: &Arc<Self>,
        port: u16,
        connections: Arc<RoundRobinRegistry<u16>>,
        logs: Arc<LogsStore>,
    ) {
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
                    continue;
                };
                let logs = logs.clone();
                tokio::spawn(async move {
                    if let Err(err) = pipe_tcp_connection(socket, connection, port, logs).await {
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
    logs: Arc<LogsStore>,
) -> anyhow::Result<()> {
    let route = connection
        .tcp_routes
        .get(&port)
        .ok_or_else(|| anyhow::anyhow!("connection has no route for port {port}"))?;
    let local_target = route.local_target.clone();
    let remote_port = port;
    let opened_at = Instant::now();
    logs.append(
        &connection.tunnel_id,
        LogEntry {
            time: chrono::Utc::now().to_rfc3339(),
            entry_type: LogEntryType::TcpOpen,
            method: None,
            path: None,
            status: None,
            remote_port: Some(remote_port),
            duration_ms: None,
        },
    );
    let result = pipe_tcp_streams(socket, &connection, port, local_target).await;
    logs.append(
        &connection.tunnel_id,
        LogEntry {
            time: chrono::Utc::now().to_rfc3339(),
            entry_type: LogEntryType::TcpClose,
            method: None,
            path: None,
            status: None,
            remote_port: Some(remote_port),
            duration_ms: Some(opened_at.elapsed().as_millis() as u64),
        },
    );
    result
}
async fn pipe_tcp_streams(
    socket: tokio::net::TcpStream,
    connection: &crate::registry::ClientConnection,
    remote_port: u16,
    local_target: String,
) -> anyhow::Result<()> {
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
