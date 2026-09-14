//! Ports `forwardToLocalTarget` from `apps/tunnel-client/src/main.ts`.
//!
//! Phase 2 simplifications worth flagging (see `http_ingress`'s doc
//! comment on the server side for the matching ones): the request/response
//! body is still fully buffered in memory here rather than streamed
//! byte-for-byte to/from the local target, and a fresh `reqwest::Client`
//! is built per request rather than pooled per (host, port, settings) the
//! way the old `agentCache`/`getAgentFor` did - both are reasonable
//! follow-ups, not attempted in this pass. `tlsServerName`/`tlsCaPem`/
//! `keepAlive*`/`tcpKeepAliveIntervalMs` route settings are also not yet
//! wired up (only `tlsSkipVerify` and `connectTimeoutMs` have an effect
//! today) - tracked as the same kind of follow-up.

use std::collections::BTreeMap;
use std::time::Duration;

use futures_util::StreamExt;
use quinn::{RecvStream, SendStream};
use tunnel_protocol_rs::framing::{
    read_sealed_chunk_or_eof, write_sealed_chunk, write_sealed_json_frame,
};
use tunnel_protocol_rs::{
    ErrorMessage, RequestHeader, ResponseHeader, ResponseOrError, TunnelKey, BODY_CHUNK_BYTES,
    MAX_BODY_BYTES,
};

fn build_target_url(local_target: &str, path: &str) -> String {
    format!("{}{}", local_target.trim_end_matches('/'), path)
}

pub async fn handle(
    header: RequestHeader,
    mut send: SendStream,
    mut recv: RecvStream,
    key: TunnelKey,
) -> anyhow::Result<()> {
    let mut body = Vec::new();
    while let Some(chunk) = read_sealed_chunk_or_eof(&mut recv, &key).await? {
        body.extend_from_slice(&chunk);
        if body.len() as u64 > MAX_BODY_BYTES {
            send_error(&mut send, &key, "Request body too large").await?;
            return Ok(());
        }
    }

    let settings = header.settings.clone().unwrap_or_default();
    let target_url = build_target_url(&header.local_target, &header.path);

    let method = match reqwest::Method::from_bytes(header.method.as_bytes()) {
        Ok(method) => method,
        Err(_) => {
            send_error(
                &mut send,
                &key,
                &format!("Invalid method: {}", header.method),
            )
            .await?;
            return Ok(());
        }
    };

    // Without a default, reqwest has no connect timeout at all - a local
    // target that accepts TCP but never completes its side of the handshake
    // (or a route pointed at a host that silently black-holes the SYN)
    // would hang this stream indefinitely instead of surfacing a clean
    // error back through the tunnel.
    const DEFAULT_CONNECT_TIMEOUT_MS: u64 = 10_000;
    let connect_timeout_ms = settings
        .connect_timeout_ms
        .unwrap_or(DEFAULT_CONNECT_TIMEOUT_MS);
    let client_builder = reqwest::Client::builder()
        .danger_accept_invalid_certs(settings.tls_skip_verify.unwrap_or(false))
        .connect_timeout(Duration::from_millis(connect_timeout_ms));
    let client = match client_builder.build() {
        Ok(client) => client,
        Err(err) => {
            send_error(
                &mut send,
                &key,
                &format!("Local service unreachable: {err}"),
            )
            .await?;
            return Ok(());
        }
    };

    let mut request_builder = client.request(method, &target_url);
    for (name, value) in &header.headers {
        request_builder = request_builder.header(name, value);
    }
    if let Some(host_header) = &settings.host_header {
        request_builder = request_builder.header(reqwest::header::HOST, host_header);
    }
    request_builder = request_builder.body(body);

    let response = match request_builder.send().await {
        Ok(response) => response,
        Err(err) => {
            send_error(
                &mut send,
                &key,
                &format!("Local service unreachable: {err}"),
            )
            .await?;
            return Ok(());
        }
    };

    let status = response.status().as_u16();
    let mut response_headers = BTreeMap::new();
    for (name, value) in response.headers() {
        if let Ok(value_str) = value.to_str() {
            response_headers.insert(name.as_str().to_string(), value_str.to_string());
        }
    }

    write_sealed_json_frame(
        &mut send,
        &key,
        &ResponseOrError::Response(ResponseHeader {
            status,
            headers: response_headers,
        }),
    )
    .await?;

    // Streamed chunk-by-chunk as bytes arrive from the origin, not buffered
    // into one `response.bytes()` call - a long-lived response (an
    // internet-radio-style continuous audio stream, SSE, chunked
    // transfer-encoding with no defined end) never completes at all, so
    // buffering the whole thing first meant the browser never got a single
    // byte back and the request just hung forever.
    let mut byte_stream = response.bytes_stream();
    while let Some(chunk) = byte_stream.next().await {
        let chunk = match chunk {
            Ok(chunk) => chunk,
            Err(_) => break,
        };
        for sub_chunk in chunk.chunks(BODY_CHUNK_BYTES) {
            write_sealed_chunk(&mut send, &key, sub_chunk).await?;
        }
    }
    send.finish().ok();
    Ok(())
}

async fn send_error(send: &mut SendStream, key: &TunnelKey, message: &str) -> anyhow::Result<()> {
    write_sealed_json_frame(
        send,
        key,
        &ResponseOrError::Error(ErrorMessage {
            message: message.to_string(),
        }),
    )
    .await?;
    send.finish().ok();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_target_url_joins_local_target_and_path() {
        assert_eq!(
            build_target_url("http://127.0.0.1:3000", "/api/foo?x=1"),
            "http://127.0.0.1:3000/api/foo?x=1"
        );
    }

    #[test]
    fn build_target_url_strips_a_trailing_slash_on_local_target() {
        assert_eq!(
            build_target_url("http://127.0.0.1:3000/", "/api/foo"),
            "http://127.0.0.1:3000/api/foo"
        );
    }
}
