//! End-to-end proof that raw TCP tunneling works: a public TCP connection
//! into the server's `tcp_ingress` listener, over a real QUIC+mTLS stream,
//! forwarded by the client to a local TCP echo server, with bytes flowing
//! byte-exact in both directions - entirely local, no staging backend.

use std::collections::HashMap;
use std::net::TcpListener as StdTcpListener;
use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tunnel_client::{
    connect_quic, derive_tunnel_key, perform_handshake, serve_connection, ReplicaInfo,
};
use tunnel_protocol_rs::RouteConfig;
use tunnel_server::backend_client::test_support::FixedTokenValidator;
use tunnel_server::backend_client::ReplicaInfo as ServerReplicaInfo;
use tunnel_server::registry::{ClientConnection, RoundRobinRegistry};
use tunnel_server::tcp_ingress::TcpListenerRegistry;
use tunnel_server::{accept_handshake, bind};

struct TestPki {
    ca_pem: String,
    server_cert_pem: String,
    server_key_pem: String,
    client_cert_pem: String,
    client_key_pem: String,
}

fn generate_test_pki() -> TestPki {
    let ca_key = rcgen::KeyPair::generate().unwrap();
    let mut ca_params = rcgen::CertificateParams::new(vec![]).unwrap();
    ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let ca_cert = ca_params.self_signed(&ca_key).unwrap();

    let server_key = rcgen::KeyPair::generate().unwrap();
    let server_params = rcgen::CertificateParams::new(vec!["127.0.0.1".to_string()]).unwrap();
    let server_cert = server_params
        .signed_by(&server_key, &ca_cert, &ca_key)
        .unwrap();

    let client_key = rcgen::KeyPair::generate().unwrap();
    let client_params = rcgen::CertificateParams::new(vec![]).unwrap();
    let client_cert = client_params
        .signed_by(&client_key, &ca_cert, &ca_key)
        .unwrap();

    TestPki {
        ca_pem: ca_cert.pem(),
        server_cert_pem: server_cert.pem(),
        server_key_pem: server_key.serialize_pem(),
        client_cert_pem: client_cert.pem(),
        client_key_pem: client_key.serialize_pem(),
    }
}

/// Echoes back whatever it receives, byte for byte, until the peer closes
/// its write half.
async fn spawn_echo_server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (mut socket, _) = match listener.accept().await {
                Ok(pair) => pair,
                Err(_) => return,
            };
            tokio::spawn(async move {
                let (mut read_half, mut write_half) = socket.split();
                let _ = tokio::io::copy(&mut read_half, &mut write_half).await;
            });
        }
    });
    port
}

fn unused_tcp_port() -> u16 {
    let listener = StdTcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

#[tokio::test]
async fn tcp_connection_is_forwarded_end_to_end_over_quic() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let pki = generate_test_pki();

    let echo_port = spawn_echo_server().await;
    let public_tcp_port = unused_tcp_port();

    let server_addr = "127.0.0.1:0".parse().unwrap();
    let endpoint = bind(
        server_addr,
        &pki.server_cert_pem,
        &pki.server_key_pem,
        &pki.ca_pem,
    )
    .unwrap();
    let quic_port = endpoint.local_addr().unwrap().port();

    let validator = FixedTokenValidator {
        accepted_token: "test-token".to_string(),
        tunnel_id: "tun_test".to_string(),
        routes: vec![RouteConfig {
            protocol: "TCP".to_string(),
            hostname: None,
            remote_port: Some(public_tcp_port),
            local_target: format!("127.0.0.1:{echo_port}"),
            settings: None,
        }],
    };

    let tcp_connections: Arc<RoundRobinRegistry<u16>> = Arc::new(RoundRobinRegistry::new());
    let listener_registry = Arc::new(TcpListenerRegistry::new());
    listener_registry.ensure_listener(public_tcp_port, tcp_connections.clone());

    let server_task = tokio::spawn(async move {
        let incoming = endpoint.accept().await.unwrap();
        let connection = incoming.await.unwrap();
        let (tunnel_id, ack, handshake) = accept_handshake(&connection, &validator)
            .await
            .unwrap()
            .unwrap();
        let origin_ip = connection.remote_address().ip().to_string();

        let mut tcp_routes = HashMap::new();
        for route in &ack.routes {
            if let Some(remote_port) = route.remote_port {
                tcp_routes.insert(remote_port, route.clone());
            }
        }

        let client_connection = Arc::new(ClientConnection {
            connection,
            tunnel_id,
            key: derive_tunnel_key("test-token"),
            replica: ServerReplicaInfo {
                id: handshake.replica_id,
                hostname: handshake.replica_hostname,
                platform: handshake.replica_platform,
                arch: handshake.replica_arch,
                origin_ip,
                connected_at: "2026-01-01T00:00:00Z".to_string(),
            },
            http_routes: HashMap::new(),
            tcp_routes,
        });
        tcp_connections.add(public_tcp_port, client_connection);

        std::future::pending::<()>().await;
    });

    let connection = connect_quic(
        "127.0.0.1",
        quic_port,
        &pki.client_cert_pem,
        &pki.client_key_pem,
        &pki.ca_pem,
    )
    .await
    .unwrap();
    let replica = ReplicaInfo {
        id: "replica-1".to_string(),
        hostname: "test-host".to_string(),
        platform: "linux".to_string(),
        arch: "x64".to_string(),
    };
    perform_handshake(&connection, "test-token", &replica)
        .await
        .unwrap()
        .unwrap();
    let key = derive_tunnel_key("test-token");
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    tokio::spawn(serve_connection(connection, key, shutdown_rx));

    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    // The server binds its TCP tunnel listener on the dual-stack wildcard
    // `[::]` (matching production - see `tcp_ingress`'s doc comment on why),
    // which Windows only accepts IPv6 connections on unless the
    // IPV4V6-mapping socket option is set explicitly (unlike Linux, where
    // `[::]` is dual-stack by default) - connect via `::1` rather than
    // `127.0.0.1` so this test passes on both.
    let mut public_socket = TcpStream::connect(("::1", public_tcp_port)).await.unwrap();
    public_socket
        .write_all(b"hello over the tunnel")
        .await
        .unwrap();
    public_socket.shutdown().await.unwrap();

    let mut received = Vec::new();
    public_socket.read_to_end(&mut received).await.unwrap();
    assert_eq!(received, b"hello over the tunnel");

    server_task.abort();
}
