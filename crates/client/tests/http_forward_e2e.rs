use quicport_client::{
    connect_quic, derive_tunnel_key, perform_handshake, serve_connection, ReplicaInfo,
};
use quicport_protocol::RouteConfig;
use quicport_server::backend_client::test_support::FixedTokenValidator;
use quicport_server::backend_client::ReplicaInfo as ServerReplicaInfo;
use quicport_server::registry::{ClientConnection, RoundRobinRegistry};
use quicport_server::{accept_handshake, bind, http_ingress};
use std::collections::HashMap;
use std::net::TcpListener as StdTcpListener;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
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
    let ca_issuer = rcgen::Issuer::from_params(&ca_params, &ca_key);
    let server_key = rcgen::KeyPair::generate().unwrap();
    let server_params = rcgen::CertificateParams::new(vec!["127.0.0.1".to_string()]).unwrap();
    let server_cert = server_params.signed_by(&server_key, &ca_issuer).unwrap();
    let client_key = rcgen::KeyPair::generate().unwrap();
    let client_params = rcgen::CertificateParams::new(vec![]).unwrap();
    let client_cert = client_params.signed_by(&client_key, &ca_issuer).unwrap();
    TestPki {
        ca_pem: ca_cert.pem(),
        server_cert_pem: server_cert.pem(),
        server_key_pem: server_key.serialize_pem(),
        client_cert_pem: client_cert.pem(),
        client_key_pem: client_key.serialize_pem(),
    }
}
async fn spawn_mock_origin() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (mut socket, _) = match listener.accept().await {
                Ok(pair) => pair,
                Err(_) => return,
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = socket.read(&mut buf).await;
                let body = b"hello from origin";
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.write_all(body).await;
                let _ = socket.shutdown().await;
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
async fn http_request_is_forwarded_end_to_end_over_quic() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let pki = generate_test_pki();
    let origin_port = spawn_mock_origin().await;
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
            protocol: "HTTP".to_string(),
            hostname: Some("test.local".to_string()),
            remote_port: None,
            local_target: format!("http://127.0.0.1:{origin_port}"),
            settings: None,
        }],
    };
    let connections: Arc<RoundRobinRegistry<String>> = Arc::new(RoundRobinRegistry::new());
    let http_ingress_connections = connections.clone();
    let server_task = tokio::spawn(async move {
        let incoming = endpoint.accept().await.unwrap();
        let connection = incoming.await.unwrap();
        let (tunnel_id, ack, handshake) = accept_handshake(&connection, &validator)
            .await
            .unwrap()
            .unwrap();
        let origin_ip = connection.remote_address().ip().to_string();
        let mut http_routes = HashMap::new();
        for route in &ack.routes {
            if let Some(hostname) = &route.hostname {
                http_routes.insert(hostname.clone(), route.clone());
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
            http_routes,
            tcp_routes: HashMap::new(),
        });
        connections.add("test.local".to_string(), client_connection);
        std::future::pending::<()>().await;
    });
    let ingress_port = unused_tcp_port();
    let ingress_state = http_ingress::HttpIngressState {
        connections: http_ingress_connections,
        rate_limiter: Arc::new(http_ingress::RateLimiter::new(1000)),
        trust_proxy: false,
        metrics: Arc::new(quicport_server::MetricsStore::new()),
        logs: Arc::new(quicport_server::LogsStore::new()),
        public_hostname: "tunnel.test".to_string(),
        control: Arc::new(quicport_server::BackendClient::new(
            "http://127.0.0.1:1".to_string(),
            None,
        )),
    };
    let ingress_listener = TcpListener::bind(("127.0.0.1", ingress_port))
        .await
        .unwrap();
    tokio::spawn(async move {
        axum::serve(
            ingress_listener,
            http_ingress::router(ingress_state)
                .into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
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
    let http_client = reqwest::Client::new();
    let response = http_client
        .get(format!("http://127.0.0.1:{ingress_port}/some/path"))
        .header("host", "test.local")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let body = response.text().await.unwrap();
    assert_eq!(body, "hello from origin");
    server_task.abort();
}
async fn spawn_never_ending_stream_origin() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (mut socket, _) = match listener.accept().await {
                Ok(pair) => pair,
                Err(_) => return,
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = socket.read(&mut buf).await;
                let headers = "HTTP/1.1 200 OK\r\ncontent-type: audio/mpeg\r\ntransfer-encoding: chunked\r\n\r\n";
                let _ = socket.write_all(headers.as_bytes()).await;
                let _ = socket.write_all(b"6\r\nfoobar\r\n").await;
                std::future::pending::<()>().await;
            });
        }
    });
    port
}
#[tokio::test]
async fn a_never_ending_response_streams_its_first_bytes_immediately() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let pki = generate_test_pki();
    let origin_port = spawn_never_ending_stream_origin().await;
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
            protocol: "HTTP".to_string(),
            hostname: Some("stream.local".to_string()),
            remote_port: None,
            local_target: format!("http://127.0.0.1:{origin_port}"),
            settings: None,
        }],
    };
    let connections: Arc<RoundRobinRegistry<String>> = Arc::new(RoundRobinRegistry::new());
    let http_ingress_connections = connections.clone();
    let server_task = tokio::spawn(async move {
        let incoming = endpoint.accept().await.unwrap();
        let connection = incoming.await.unwrap();
        let (tunnel_id, ack, handshake) = accept_handshake(&connection, &validator)
            .await
            .unwrap()
            .unwrap();
        let origin_ip = connection.remote_address().ip().to_string();
        let mut http_routes = HashMap::new();
        for route in &ack.routes {
            if let Some(hostname) = &route.hostname {
                http_routes.insert(hostname.clone(), route.clone());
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
            http_routes,
            tcp_routes: HashMap::new(),
        });
        connections.add("stream.local".to_string(), client_connection);
        std::future::pending::<()>().await;
    });
    let ingress_port = unused_tcp_port();
    let ingress_state = http_ingress::HttpIngressState {
        connections: http_ingress_connections,
        rate_limiter: Arc::new(http_ingress::RateLimiter::new(1000)),
        trust_proxy: false,
        metrics: Arc::new(quicport_server::MetricsStore::new()),
        logs: Arc::new(quicport_server::LogsStore::new()),
        public_hostname: "tunnel.test".to_string(),
        control: Arc::new(quicport_server::BackendClient::new(
            "http://127.0.0.1:1".to_string(),
            None,
        )),
    };
    let ingress_listener = TcpListener::bind(("127.0.0.1", ingress_port))
        .await
        .unwrap();
    tokio::spawn(async move {
        axum::serve(
            ingress_listener,
            http_ingress::router(ingress_state)
                .into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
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
    let http_client = reqwest::Client::new();
    let mut response = http_client
        .get(format!("http://127.0.0.1:{ingress_port}/live"))
        .header("host", "stream.local")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let first_chunk = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            response.chunk(),
        )
        .await
        .expect(
            "first chunk did not arrive within 5s - the response is being buffered instead of streamed",
        )
        .unwrap()
        .expect("stream ended with no data at all");
    assert_eq!(&first_chunk[..], b"foobar");
    server_task.abort();
}
#[tokio::test]
async fn http_request_to_an_unreachable_local_target_returns_a_clean_error_response() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let pki = generate_test_pki();
    let dead_port = unused_tcp_port();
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
            protocol: "HTTP".to_string(),
            hostname: Some("test.local".to_string()),
            remote_port: None,
            local_target: format!("http://127.0.0.1:{dead_port}"),
            settings: None,
        }],
    };
    let connections: Arc<RoundRobinRegistry<String>> = Arc::new(RoundRobinRegistry::new());
    let http_ingress_connections = connections.clone();
    let server_task = tokio::spawn(async move {
        let incoming = endpoint.accept().await.unwrap();
        let connection = incoming.await.unwrap();
        let (tunnel_id, ack, handshake) = accept_handshake(&connection, &validator)
            .await
            .unwrap()
            .unwrap();
        let origin_ip = connection.remote_address().ip().to_string();
        let mut http_routes = HashMap::new();
        for route in &ack.routes {
            if let Some(hostname) = &route.hostname {
                http_routes.insert(hostname.clone(), route.clone());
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
            http_routes,
            tcp_routes: HashMap::new(),
        });
        connections.add("test.local".to_string(), client_connection);
        std::future::pending::<()>().await;
    });
    let ingress_port = unused_tcp_port();
    let ingress_state = http_ingress::HttpIngressState {
        connections: http_ingress_connections,
        rate_limiter: Arc::new(http_ingress::RateLimiter::new(1000)),
        trust_proxy: false,
        metrics: Arc::new(quicport_server::MetricsStore::new()),
        logs: Arc::new(quicport_server::LogsStore::new()),
        public_hostname: "tunnel.test".to_string(),
        control: Arc::new(quicport_server::BackendClient::new(
            "http://127.0.0.1:1".to_string(),
            None,
        )),
    };
    let ingress_listener = TcpListener::bind(("127.0.0.1", ingress_port))
        .await
        .unwrap();
    tokio::spawn(async move {
        axum::serve(
            ingress_listener,
            http_ingress::router(ingress_state)
                .into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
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
    let http_client = reqwest::Client::new();
    let response = http_client
        .get(format!("http://127.0.0.1:{ingress_port}/some/path"))
        .header("host", "test.local")
        .send()
        .await
        .unwrap();
    let status = response.status();
    let content_type = response
        .headers()
        .get("content-type")
        .map(|v| v.to_str().unwrap().to_string());
    eprintln!("status = {status}");
    eprintln!("content_type = {content_type:?}");
    let body = response.text().await.unwrap();
    eprintln!("body = {body:?}");
    assert_eq!(status, 504);
    assert!(content_type.is_some_and(|v| v.starts_with("text/html")));
    assert!(!body.is_empty());
    server_task.abort();
}
