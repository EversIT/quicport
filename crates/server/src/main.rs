use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use chrono::Utc;
use tunnel_server::backend_client::ReplicaInfo;
use tunnel_server::registry::{ClientConnection, RoundRobinRegistry};
use tunnel_server::tcp_ingress::TcpListenerRegistry;
use tunnel_server::{
    accept_handshake, bind, http_ingress, BackendClient, MetricsStore, TokenValidator,
};

const METRICS_PUSH_INTERVAL: Duration = Duration::from_secs(30);

fn decode_env_pem(name: &str) -> anyhow::Result<String> {
    let value = std::env::var(name)
        .map_err(|_| anyhow::anyhow!("{name} is required (base64-encoded PEM)"))?;
    let bytes = BASE64.decode(value)?;
    Ok(String::from_utf8(bytes)?)
}

fn env_or(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_string())
}

struct SharedState {
    http_connections: Arc<RoundRobinRegistry<String>>,
    tcp_connections: Arc<RoundRobinRegistry<u16>>,
    tcp_listeners: Arc<TcpListenerRegistry>,
    /// tunnel id -> every currently-connected replica for that tunnel -
    /// port of the old `connectionsByTunnel`, used only for metrics
    /// reporting and billing-suspension force-close, not for picking a
    /// connection to forward a request to (that's `http_connections`/
    /// `tcp_connections`).
    connections_by_tunnel: Mutex<HashMap<String, Vec<Arc<ClientConnection>>>>,
    metrics: Arc<MetricsStore>,
    backend: Arc<BackendClient>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    rustls::crypto::ring::default_provider()
        .install_default()
        .expect("no other rustls crypto provider installed yet");

    let control_quic_port: u16 = env_or(
        "CONTROL_QUIC_PORT",
        &tunnel_server::DEFAULT_CONTROL_QUIC_PORT.to_string(),
    )
    .parse()?;
    let public_port: u16 = env_or("PORT", "8080").parse()?;
    let internal_port: u16 = env_or("INTERNAL_PORT", "8081").parse()?;
    let server_cert_pem = decode_env_pem("TUNNEL_CONTROL_TLS_CERT")?;
    let server_key_pem = decode_env_pem("TUNNEL_CONTROL_TLS_KEY")?;
    let ca_pem = decode_env_pem("TUNNEL_CA_CERT")?;
    let backend_url =
        std::env::var("BACKEND_URL").map_err(|_| anyhow::anyhow!("BACKEND_URL is required"))?;
    let internal_secret = std::env::var("TUNNEL_INTERNAL_SECRET").ok();
    let trust_proxy = env_or("TRUST_PROXY", "false") == "true";
    let rate_limit_per_minute: usize = env_or("RATE_LIMIT_PER_MINUTE", "300").parse()?;
    let public_hostname = std::env::var("PUBLIC_HOSTNAME").unwrap_or_default();

    let state = Arc::new(SharedState {
        http_connections: Arc::new(RoundRobinRegistry::new()),
        tcp_connections: Arc::new(RoundRobinRegistry::new()),
        tcp_listeners: Arc::new(TcpListenerRegistry::new()),
        connections_by_tunnel: Mutex::new(HashMap::new()),
        metrics: Arc::new(MetricsStore::new()),
        backend: Arc::new(BackendClient::new(
            backend_url.clone(),
            internal_secret.clone(),
        )),
    });

    // Public HTTP ingress - plain HTTP, Caddy sits in front terminating
    // public TLS; entirely unrelated to the QUIC control plane below.
    let ingress_state = http_ingress::HttpIngressState {
        connections: state.http_connections.clone(),
        rate_limiter: Arc::new(http_ingress::RateLimiter::new(rate_limit_per_minute)),
        trust_proxy,
        metrics: state.metrics.clone(),
        public_hostname: public_hostname.clone(),
        backend_url: backend_url.clone(),
        internal_secret: internal_secret.clone(),
        http_client: reqwest::Client::new(),
    };
    let ingress_listener = tokio::net::TcpListener::bind(("::", public_port)).await?;
    let ingress_service =
        http_ingress::router(ingress_state).into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move {
        if let Err(err) = axum::serve(ingress_listener, ingress_service).await {
            eprintln!("[tunnel-server-rs] public HTTP ingress error: {err}");
        }
    });
    println!("[tunnel-server-rs] public HTTP ingress on [::]:{public_port}");

    // Loopback-only internal listener backing Caddy's on-demand-TLS `ask`
    // callback (see `internal` module doc comment) - never reachable except
    // from this same pod's network namespace.
    let internal_state = tunnel_server::internal::InternalState {
        public_hostname,
        backend_url: backend_url.clone(),
        internal_secret: internal_secret.clone(),
        http_client: reqwest::Client::new(),
    };
    let internal_listener = tokio::net::TcpListener::bind(("127.0.0.1", internal_port)).await?;
    let internal_service = tunnel_server::internal::router(internal_state).into_make_service();
    tokio::spawn(async move {
        if let Err(err) = axum::serve(internal_listener, internal_service).await {
            eprintln!("[tunnel-server-rs] internal ask-tls listener error: {err}");
        }
    });
    println!("[tunnel-server-rs] internal ask-tls listener on 127.0.0.1:{internal_port}");

    // Periodic metrics/logs push loop - same interval as the old
    // `METRICS_PUSH_INTERVAL_MS`.
    {
        let state = state.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(METRICS_PUSH_INTERVAL).await;
                push_all_metrics(&state).await;
            }
        });
    }

    let control_addr: SocketAddr = format!("[::]:{control_quic_port}").parse()?;
    let endpoint = bind(control_addr, &server_cert_pem, &server_key_pem, &ca_pem)?;
    println!("[tunnel-server-rs] control-plane QUIC listener on [::]:{control_quic_port}");

    let validator: Arc<dyn TokenValidator> =
        Arc::new(BackendClient::new(backend_url, internal_secret));

    while let Some(incoming) = endpoint.accept().await {
        let state = state.clone();
        let validator = validator.clone();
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
                Ok(Ok((tunnel_id, ack, handshake))) => {
                    handle_registered_connection(
                        &state, connection, remote, tunnel_id, ack, handshake,
                    )
                    .await;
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

async fn handle_registered_connection(
    state: &Arc<SharedState>,
    connection: quinn::Connection,
    remote: SocketAddr,
    tunnel_id: String,
    ack: tunnel_protocol_rs::HandshakeAck,
    handshake: tunnel_protocol_rs::HandshakeMessage,
) {
    let replica = ReplicaInfo {
        id: handshake.replica_id,
        hostname: handshake.replica_hostname,
        platform: handshake.replica_platform,
        arch: handshake.replica_arch,
        origin_ip: remote.ip().to_string(),
        connected_at: Utc::now().to_rfc3339(),
    };

    let mut http_routes = HashMap::new();
    let mut tcp_routes = HashMap::new();
    for route in &ack.routes {
        match route.protocol.as_str() {
            "HTTP" => {
                if let Some(hostname) = &route.hostname {
                    http_routes.insert(hostname.clone(), route.clone());
                }
            }
            "TCP" => {
                if let Some(port) = route.remote_port {
                    tcp_routes.insert(port, route.clone());
                }
            }
            _ => {}
        }
    }

    let client_connection = Arc::new(ClientConnection {
        connection: connection.clone(),
        tunnel_id: tunnel_id.clone(),
        key: tunnel_protocol_rs::derive_tunnel_key(&handshake.token),
        replica,
        http_routes: http_routes.clone(),
        tcp_routes: tcp_routes.clone(),
    });

    for hostname in http_routes.keys() {
        state
            .http_connections
            .add(hostname.clone(), client_connection.clone());
    }
    for &port in tcp_routes.keys() {
        state.tcp_connections.add(port, client_connection.clone());
        state
            .tcp_listeners
            .ensure_listener(port, state.tcp_connections.clone());
    }
    state
        .connections_by_tunnel
        .lock()
        .unwrap()
        .entry(tunnel_id.clone())
        .or_default()
        .push(client_connection.clone());

    println!(
        "[tunnel-server-rs] client connected (tunnel {tunnel_id}) from {remote}: {} route(s)",
        ack.routes.len()
    );

    connection.closed().await;

    for hostname in http_routes.keys() {
        state.http_connections.remove(hostname, &client_connection);
    }
    for &port in tcp_routes.keys() {
        state.tcp_connections.remove(&port, &client_connection);
    }
    {
        let mut by_tunnel = state.connections_by_tunnel.lock().unwrap();
        if let Some(list) = by_tunnel.get_mut(&tunnel_id) {
            list.retain(|c| !Arc::ptr_eq(c, &client_connection));
            if list.is_empty() {
                by_tunnel.remove(&tunnel_id);
            }
        }
    }
    println!("[tunnel-server-rs] client disconnected (tunnel {tunnel_id})");
}

/// Ports the periodic `pushMetrics` loop: reports counters/bytes/replica
/// list for every currently-connected tunnel, and force-closes a tunnel's
/// connections if the backend reports it billing-suspended (mirrors the
/// old close-with-code-4003 behavior).
async fn push_all_metrics(state: &Arc<SharedState>) {
    let tunnels: Vec<(String, Vec<Arc<ClientConnection>>)> = {
        let by_tunnel = state.connections_by_tunnel.lock().unwrap();
        by_tunnel
            .iter()
            .map(|(id, connections)| (id.clone(), connections.clone()))
            .collect()
    };

    for (tunnel_id, connections) in tunnels {
        let replicas: Vec<ReplicaInfo> = connections.iter().map(|c| c.replica.clone()).collect();
        let (counters, bytes) = state.metrics.drain(&tunnel_id);
        let suspended = state
            .backend
            .push_metrics(&tunnel_id, &replicas, bytes, counters)
            .await;

        if suspended {
            println!(
                "[tunnel-server-rs] tunnel {tunnel_id} suspended (billing) - dropping {} connection(s)",
                connections.len()
            );
            for connection in &connections {
                connection
                    .connection
                    .close(4003u32.into(), b"account suspended");
            }
        }
    }
}
