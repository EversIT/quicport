use std::time::Duration;

use tokio::sync::watch;
use tunnel_client::{
    connect_quic, log, perform_handshake, resolve_connection_info, serve_connection, Level,
    ReplicaInfo,
};

/// Resolves once a shutdown signal (SIGTERM, or Ctrl+C for interactive use)
/// arrives - lets the main loop close the QUIC connection cleanly instead of
/// just letting the process die and leaving the server to notice via its
/// idle timeout.
async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .expect("failed to install SIGTERM handler");
        tokio::select! {
            _ = terminate.recv() => {}
            _ = tokio::signal::ctrl_c() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

/// Reads `--flag value` from argv - lets `docker run eversit/eversitd
/// --token xxx` work (Docker appends any trailing args to the image's
/// CMD), not just `-e TUNNEL_TOKEN=xxx`.
fn arg_value(flag: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter()
        .position(|arg| arg == flag)
        .and_then(|index| args.get(index + 1))
        .cloned()
}

#[tokio::main]
async fn main() {
    rustls::crypto::ring::default_provider()
        .install_default()
        .expect("no other rustls crypto provider installed yet");

    let token = arg_value("--token")
        .or_else(|| std::env::var("TUNNEL_TOKEN").ok())
        .unwrap_or_else(|| {
            log(
                Level::Err,
                "A connection token is required: --token xxx, or TUNNEL_TOKEN (get it from the dashboard when creating a tunnel).",
                &[],
            );
            std::process::exit(1);
        });

    let info = match resolve_connection_info(&token).await {
        Ok(info) => info,
        Err(err) => {
            log(Level::Err, &err.to_string(), &[]);
            std::process::exit(1);
        }
    };

    let replica = ReplicaInfo {
        id: uuid::Uuid::new_v4().to_string(),
        hostname: hostname::get()
            .ok()
            .and_then(|h| h.into_string().ok())
            .unwrap_or_else(|| "-".to_string()),
        platform: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
    };

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    tokio::spawn(async move {
        wait_for_shutdown_signal().await;
        let _ = shutdown_tx.send(true);
    });

    loop {
        if *shutdown_rx.borrow() {
            return;
        }

        // Regenerated per attempt, mirroring cloudflared's own "connection"
        // field - it identifies this specific QUIC connection, not the
        // replica (that's `replica.id`) or the tunnel.
        let connection_id = uuid::Uuid::new_v4().to_string();

        match run_connection(&info, &token, &replica, &connection_id, shutdown_rx.clone()).await {
            Ok(()) => {}
            Err(message) => {
                log(
                    Level::Err,
                    "connection error",
                    &[("connection", &connection_id), ("error", &message)],
                );
            }
        }

        if *shutdown_rx.borrow() {
            log(Level::Inf, "Shutting down", &[]);
            return;
        }

        log(
            Level::Inf,
            "Retrying connection in 3s",
            &[("connection", &connection_id)],
        );
        let mut shutdown_wait = shutdown_rx.clone();
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(3)) => {}
            _ = shutdown_wait.wait_for(|&stop| stop) => {
                log(Level::Inf, "Shutting down", &[]);
                return;
            }
        }
    }
}

async fn run_connection(
    info: &tunnel_client::ConnectionInfo,
    token: &str,
    replica: &ReplicaInfo,
    connection_id: &str,
    shutdown: watch::Receiver<bool>,
) -> Result<(), String> {
    let connection = connect_quic(
        &info.server_host,
        info.quic_port,
        &info.client_cert,
        &info.client_key,
        &info.ca_cert,
    )
    .await
    .map_err(|err| err.to_string())?;

    match perform_handshake(&connection, token, replica)
        .await
        .map_err(|err| err.to_string())?
    {
        Ok(ack) => {
            log(
                Level::Inf,
                "Registered tunnel connection",
                &[
                    ("connection", connection_id),
                    ("tunnelId", &ack.tunnel_id),
                    ("ip", &info.server_host),
                    ("protocol", "quic"),
                ],
            );
        }
        Err(error) => {
            return Err(format!("handshake rejected: {}", error.message));
        }
    }

    // The AEAD key is a pure function of the token (see
    // `tunnel_protocol_rs::derive_tunnel_key`) - both sides derive it
    // independently, no exchange happens over the wire.
    let key = tunnel_client::derive_tunnel_key(token);
    serve_connection(connection, key, shutdown).await;
    Ok(())
}
