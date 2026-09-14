//! End-to-end proof that Phase 1's actual goal works: a real QUIC
//! connection, real mTLS (client cert presented, server cert verified,
//! both against a private CA - no system trust store involved), and the
//! in-band handshake, all running locally with no staging backend or
//! network access required. This is the automated stand-in for the plan's
//! "successful registration end-to-end" and "bad/expired token produces a
//! clean HandshakeError" verification steps; the plan's third check (the
//! connection surviving a real path/IP change) needs an actual network
//! move and is a manual Phase-1 step, not something this test can exercise.

use tunnel_client::{
    connect_quic, derive_tunnel_key, perform_handshake, serve_connection, ReplicaInfo,
};
use tunnel_server::backend_client::test_support::FixedTokenValidator;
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

fn install_crypto_provider() {
    // Multiple tests in this binary would each try to install the process-
    // wide default rustls crypto provider - installing it twice is an
    // error, not installing it at all is fatal, so only the first caller
    // should win and everyone else should just proceed.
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
        // Return the connection itself rather than dropping it here -
        // dropping immediately after `write_json_frame` sends a
        // CONNECTION_CLOSE frame that can race ahead of the still-in-flight
        // response bytes, closing the connection before the client gets to
        // read them (unlike a TCP FIN, QUIC's connection close is not a
        // graceful "no more writes, but drain what's already sent").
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

/// Proves the actual fix for "the server takes forever to notice a stopped
/// client": without an explicit CONNECTION_CLOSE, the server only learns a
/// client is gone via `max_idle_timeout` (60s) - `serve_connection` must
/// close the connection itself the moment its shutdown signal fires, so the
/// server sees it (`connection.closed()` here stands in for the server's own
/// `accept_bi()` erroring out) well within a couple of seconds, not a minute.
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
