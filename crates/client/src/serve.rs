//! Accepts streams the server opens on an established connection and
//! dispatches each to HTTP or TCP forwarding based on its `StreamOpen`
//! header frame - the client-side counterpart to the server opening one
//! QUIC stream per HTTP request or TCP-tunnel connection.

use tunnel_protocol_rs::framing::read_sealed_json_frame;
use tunnel_protocol_rs::{StreamOpen, TunnelKey};

use crate::{forward_http, forward_tcp, log, Level};

/// Runs until the connection closes (cleanly or otherwise) - the caller's
/// reconnect loop takes over once this returns.
pub async fn serve_connection(connection: quinn::Connection, key: TunnelKey) {
    loop {
        let (send, recv) = match connection.accept_bi().await {
            Ok(streams) => streams,
            Err(_) => return,
        };
        tokio::spawn(handle_stream(send, recv, key));
    }
}

async fn handle_stream(send: quinn::SendStream, mut recv: quinn::RecvStream, key: TunnelKey) {
    let open: StreamOpen = match read_sealed_json_frame(&mut recv, &key).await {
        Ok(open) => open,
        Err(err) => {
            log(
                Level::Wrn,
                "failed to read stream open frame",
                &[("error", &err.to_string())],
            );
            return;
        }
    };

    let result = match open {
        StreamOpen::Request(header) => forward_http::handle(*header, send, recv, key).await,
        StreamOpen::TcpOpen(open) => forward_tcp::handle(open, send, recv, key).await,
    };

    if let Err(err) = result {
        log(
            Level::Wrn,
            "stream forwarding failed",
            &[("error", &err.to_string())],
        );
    }
}
