//! Accepts streams the server opens on an established connection and
//! dispatches each to HTTP or TCP forwarding based on its `StreamOpen`
//! header frame - the client-side counterpart to the server opening one
//! QUIC stream per HTTP request or TCP-tunnel connection.

use tokio::sync::watch;
use tunnel_protocol_rs::framing::read_sealed_json_frame;
use tunnel_protocol_rs::{StreamOpen, TunnelKey};

use crate::{forward_http, forward_tcp, log, Level};

/// Runs until the connection closes (cleanly or otherwise) or `shutdown`
/// flips to `true` - the caller's reconnect loop takes over once this
/// returns. On shutdown, explicitly sends a QUIC CONNECTION_CLOSE frame
/// instead of just dropping the socket: without it, a stopped client (SIGTERM
/// from `docker stop`/a pod eviction, or the process just exiting) leaves the
/// server no signal at all that the client is gone until its own
/// `max_idle_timeout` (60s) elapses - the tunnel briefly keeps "handling"
/// requests that go nowhere.
pub async fn serve_connection(
    connection: quinn::Connection,
    key: TunnelKey,
    mut shutdown: watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            biased;
            _ = shutdown.wait_for(|&stop| stop) => {
                connection.close(0u32.into(), b"client shutting down");
                return;
            }
            accepted = connection.accept_bi() => {
                let (send, recv) = match accepted {
                    Ok(streams) => streams,
                    Err(_) => return,
                };
                tokio::spawn(handle_stream(send, recv, key));
            }
        }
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
