use quicport_client::{
    connect_quic, derive_tunnel_key, perform_handshake, serve_connection, ReplicaInfo,
};
use quicport_server::backend_client::test_support::FixedTokenValidator;
use quicport_server::{accept_handshake, bind};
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
fn install_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}
#[tokio::test]
async fn valid_token_completes_the_handshake_over_real_quic_mtls() {
    install_crypto_provider();
    let pki = generate_test_pki();
    let server_addr = "127.0.0.1:0".parse().unwrap();
    let endpoint = bind(
        server_addr,
        &pki.server_cert_pem,
        &pki.server_key_pem,
        &pki.ca_pem,
    )
    .unwrap();
    let server_port = endpoint.local_addr().unwrap().port();
    let validator = FixedTokenValidator {
        accepted_token: "test-token".to_string(),
        tunnel_id: "tun_test".to_string(),
        routes: vec![],
    };
    let server_task = tokio::spawn(async move {
        let incoming = endpoint.accept().await.expect("no incoming connection");
        let connection = incoming.await.expect("connection setup failed");
        let result = accept_handshake(&connection, &validator)
            .await
            .expect("handshake I/O failed");
        (connection, result)
    });
    let connection = connect_quic(
        "127.0.0.1",
        server_port,
        &pki.client_cert_pem,
        &pki.client_key_pem,
        &pki.ca_pem,
    )
    .await
    .expect("client failed to connect over QUIC+mTLS");
    let replica = ReplicaInfo {
        id: "replica-1".to_string(),
        hostname: "test-host".to_string(),
        platform: "linux".to_string(),
        arch: "x64".to_string(),
    };
    let client_result = perform_handshake(&connection, "test-token", &replica)
        .await
        .expect("handshake I/O failed");
    let ack = client_result.expect("server rejected a valid token");
    assert_eq!(ack.tunnel_id, "tun_test");
    let (_server_connection, server_result) = server_task.await.unwrap();
    assert_eq!(server_result.unwrap().0, "tun_test");
}
#[tokio::test]
async fn invalid_token_is_rejected_cleanly_not_with_a_panic_or_hang() {
    install_crypto_provider();
    let pki = generate_test_pki();
    let server_addr = "127.0.0.1:0".parse().unwrap();
    let endpoint = bind(
        server_addr,
        &pki.server_cert_pem,
        &pki.server_key_pem,
        &pki.ca_pem,
    )
    .unwrap();
    let server_port = endpoint.local_addr().unwrap().port();
    let validator = FixedTokenValidator {
        accepted_token: "the-real-token".to_string(),
        tunnel_id: "tun_test".to_string(),
        routes: vec![],
    };
    let server_task = tokio::spawn(async move {
        let incoming = endpoint.accept().await.expect("no incoming connection");
        let connection = incoming.await.expect("connection setup failed");
        let result = accept_handshake(&connection, &validator)
            .await
            .expect("handshake I/O failed");
        (connection, result)
    });
    let connection = connect_quic(
        "127.0.0.1",
        server_port,
        &pki.client_cert_pem,
        &pki.client_key_pem,
        &pki.ca_pem,
    )
    .await
    .expect("client failed to connect over QUIC+mTLS");
    let replica = ReplicaInfo {
        id: "replica-1".to_string(),
        hostname: "test-host".to_string(),
        platform: "linux".to_string(),
        arch: "x64".to_string(),
    };
    let client_result = perform_handshake(&connection, "wrong-token", &replica)
        .await
        .expect("handshake I/O failed");
    let error = client_result.expect_err("server accepted an invalid token");
    assert_eq!(error.message, "Invalid token");
    let (_server_connection, server_result) = server_task.await.unwrap();
    assert!(server_result.is_err());
}
#[tokio::test]
async fn shutdown_signal_closes_the_connection_promptly() {
    install_crypto_provider();
    let pki = generate_test_pki();
    let server_addr = "127.0.0.1:0".parse().unwrap();
    let endpoint = bind(
        server_addr,
        &pki.server_cert_pem,
        &pki.server_key_pem,
        &pki.ca_pem,
    )
    .unwrap();
    let server_port = endpoint.local_addr().unwrap().port();
    let validator = FixedTokenValidator {
        accepted_token: "test-token".to_string(),
        tunnel_id: "tun_test".to_string(),
        routes: vec![],
    };
    let server_task = tokio::spawn(async move {
        let incoming = endpoint.accept().await.expect("no incoming connection");
        let connection = incoming.await.expect("connection setup failed");
        accept_handshake(&connection, &validator)
            .await
            .expect("handshake I/O failed")
            .expect("server rejected a valid token");
        connection
    });
    let connection = connect_quic(
        "127.0.0.1",
        server_port,
        &pki.client_cert_pem,
        &pki.client_key_pem,
        &pki.ca_pem,
    )
    .await
    .expect("client failed to connect over QUIC+mTLS");
    let replica = ReplicaInfo {
        id: "replica-1".to_string(),
        hostname: "test-host".to_string(),
        platform: "linux".to_string(),
        arch: "x64".to_string(),
    };
    perform_handshake(&connection, "test-token", &replica)
        .await
        .expect("handshake I/O failed")
        .expect("server rejected a valid token");
    let server_connection = server_task.await.unwrap();
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let key = derive_tunnel_key("test-token");
    let client_task = tokio::spawn(serve_connection(connection, key, shutdown_rx));
    shutdown_tx.send(true).unwrap();
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        server_connection.closed(),
    )
    .await
    .expect(
        "server did not observe the connection closing within 2s of the client's shutdown signal",
    );
    client_task.await.unwrap();
}
