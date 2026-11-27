use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use chrono::Utc;
use quicport_server::backend_client::ReplicaInfo;
use quicport_server::registry::{ClientConnection, RoundRobinRegistry};
use quicport_server::tcp_ingress::TcpListenerRegistry;
use quicport_server::{
    accept_handshake, bind, http_ingress, BackendClient, ControlPlane, FileControlPlane, LogsStore,
    MetricsStore, TokenValidator,
};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
mod cli;
const METRICS_PUSH_INTERVAL: Duration = Duration::from_secs(30);
const LOGS_PUSH_INTERVAL: Duration = Duration::from_secs(3);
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
    connections_by_tunnel: Mutex<HashMap<String, Vec<Arc<ClientConnection>>>>,
    metrics: Arc<MetricsStore>,
    logs: Arc<LogsStore>,
    control: Arc<dyn ControlPlane>,
}
/// Where tunnels and tokens come from, plus the TLS material for QUIC.
struct Setup {
    control: Arc<dyn ControlPlane>,
    public_hostname: String,
    server_cert_pem: String,
    server_key_pem: String,
    ca_pem: String,
}
fn setup() -> anyhow::Result<Setup> {
    let config_path = cli::arg_value("--config").or_else(|| std::env::var("QUICPORT_CONFIG").ok());
    if let Some(path) = config_path {
        let (plane, tls) = FileControlPlane::load(std::path::Path::new(&path))?;
        let public_hostname = plane.public_hostname().to_string();
        println!(
            "[quicport-server] using config file {path} ({} tunnel(s))",
            plane.tunnel_count()
        );
        return Ok(Setup {
            control: Arc::new(plane),
            public_hostname,
            server_cert_pem: tls.server_cert_pem,
            server_key_pem: tls.server_key_pem,
            ca_pem: tls.ca_cert_pem,
        });
    }
    let backend_url = std::env::var("BACKEND_URL").map_err(|_| {
        anyhow::anyhow!(
            "no control plane configured: pass --config quicport.toml (or QUICPORT_CONFIG),              or set BACKEND_URL for an HTTP control plane. `quicport-server init` creates a config."
        )
    })?;
    let internal_secret = std::env::var("TUNNEL_INTERNAL_SECRET").ok();
    println!("[quicport-server] using HTTP control plane {backend_url}");
    Ok(Setup {
        control: Arc::new(BackendClient::new(backend_url, internal_secret)),
        public_hostname: std::env::var("PUBLIC_HOSTNAME").unwrap_or_default(),
        server_cert_pem: decode_env_pem("TUNNEL_CONTROL_TLS_CERT")?,
        server_key_pem: decode_env_pem("TUNNEL_CONTROL_TLS_KEY")?,
        ca_pem: decode_env_pem("TUNNEL_CA_CERT")?,
    })
}
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    rustls::crypto::ring::default_provider()
        .install_default()
        .expect("no other rustls crypto provider installed yet");
    match std::env::args().nth(1).as_deref() {
        Some("init") => return cli::init(),
        Some("token") => return cli::token(),
        Some("--help") | Some("-h") | Some("help") => {
            cli::print_help();
            return Ok(());
        }
        _ => {}
    }
    let setup = setup()?;
    let control_quic_port: u16 = env_or(
        "CONTROL_QUIC_PORT",
        &quicport_server::DEFAULT_CONTROL_QUIC_PORT.to_string(),
    )
    .parse()?;
    let public_port: u16 = env_or("PORT", "8080").parse()?;
    let internal_port: u16 = env_or("INTERNAL_PORT", "8081").parse()?;
    let trust_proxy = env_or("TRUST_PROXY", "false") == "true";
    let rate_limit_per_minute: usize = env_or("RATE_LIMIT_PER_MINUTE", "300").parse()?;
    let public_hostname = setup.public_hostname.clone();
    let state = Arc::new(SharedState {
        http_connections: Arc::new(RoundRobinRegistry::new()),
        tcp_connections: Arc::new(RoundRobinRegistry::new()),
        tcp_listeners: Arc::new(TcpListenerRegistry::new()),
        connections_by_tunnel: Mutex::new(HashMap::new()),
        metrics: Arc::new(MetricsStore::new()),
        logs: Arc::new(LogsStore::new()),
        control: setup.control.clone(),
    });
    let ingress_state = http_ingress::HttpIngressState {
        connections: state.http_connections.clone(),
        rate_limiter: Arc::new(http_ingress::RateLimiter::new(rate_limit_per_minute)),
        trust_proxy,
        metrics: state.metrics.clone(),
        logs: state.logs.clone(),
        public_hostname: public_hostname.clone(),
        control: setup.control.clone(),
    };
    let ingress_listener = tokio::net::TcpListener::bind(("::", public_port)).await?;
    let ingress_service =
        http_ingress::router(ingress_state).into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move {
        if let Err(err) = axum::serve(ingress_listener, ingress_service).await {
            eprintln!("[quicport-server] public HTTP ingress error: {err}");
        }
    });
    println!("[quicport-server] public HTTP ingress on [::]:{public_port}");
    let internal_state = quicport_server::internal::InternalState {
        public_hostname,
        control: setup.control.clone(),
    };
    let internal_listener = tokio::net::TcpListener::bind(("127.0.0.1", internal_port)).await?;
    let internal_service = quicport_server::internal::router(internal_state).into_make_service();
    tokio::spawn(async move {
        if let Err(err) = axum::serve(internal_listener, internal_service).await {
            eprintln!("[quicport-server] internal ask-tls listener error: {err}");
        }
    });
    println!("[quicport-server] internal ask-tls listener on 127.0.0.1:{internal_port}");
    {
        let state = state.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(METRICS_PUSH_INTERVAL).await;
                push_all_metrics(&state).await;
            }
        });
    }
    {
        let state = state.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(LOGS_PUSH_INTERVAL).await;
                push_all_logs(&state).await;
            }
        });
    }
    let control_addr: SocketAddr = format!("[::]:{control_quic_port}").parse()?;
    let endpoint = bind(
        control_addr,
        &setup.server_cert_pem,
        &setup.server_key_pem,
        &setup.ca_pem,
    )?;
    println!("[quicport-server] control-plane QUIC listener on [::]:{control_quic_port}");
    let validator: Arc<dyn TokenValidator> = setup.control.clone();
    while let Some(incoming) = endpoint.accept().await {
        let state = state.clone();
        let validator = validator.clone();
        tokio::spawn(async move {
            let connection = match incoming.await {
                Ok(connection) => connection,
                Err(err) => {
                    eprintln!("[quicport-server] connection setup failed: {err}");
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
                        "[quicport-server] handshake rejected from {remote}: {}",
                        error.message
                    );
                    connection.close(4003u32.into(), b"invalid token");
                }
                Err(err) => {
                    eprintln!("[quicport-server] handshake failed from {remote}: {err}");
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
    ack: quicport_protocol::HandshakeAck,
    handshake: quicport_protocol::HandshakeMessage,
) {
    let replica = ReplicaInfo {
        id: handshake.replica_id,
        hostname: handshake.replica_hostname,
        platform: handshake.replica_platform,
        arch: handshake.replica_arch,
        // The control-plane socket is dual-stack ([::]:port), so an IPv4
        // client's address arrives as an IPv4-mapped IPv6 address
        // (::ffff:a.b.c.d) - to_canonical() unwraps that back to plain
        // IPv4 for display, matching what actually shows up everywhere
        // else (Fritzbox, curl, etc.).
        origin_ip: remote.ip().to_canonical().to_string(),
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
        key: quicport_protocol::derive_tunnel_key(&handshake.token),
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
        state.tcp_listeners.ensure_listener(
            port,
            state.tcp_connections.clone(),
            state.logs.clone(),
        );
    }
    state
        .connections_by_tunnel
        .lock()
        .unwrap()
        .entry(tunnel_id.clone())
        .or_default()
        .push(client_connection.clone());
    println!(
        "[quicport-server] client connected (tunnel {tunnel_id}) from {remote}: {} route(s)",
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
    println!("[quicport-server] client disconnected (tunnel {tunnel_id})");
}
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
            .control
            .push_metrics(&tunnel_id, &replicas, bytes, counters)
            .await;
        if suspended {
            println!(
                "[quicport-server] tunnel {tunnel_id} suspended (billing) - dropping {} connection(s)",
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
async fn push_all_logs(state: &Arc<SharedState>) {
    for (tunnel_id, entries) in state.logs.drain_all() {
        state.control.push_logs(&tunnel_id, &entries).await;
    }
}
