//! Ports `handleHttpRequest`/`resolveLocalTarget` from
//! `apps/tunnel-server/src/main.ts`: the plain-HTTP public listener on
//! `PORT` (unrelated to QUIC - Caddy still sits in front of this,
//! terminating public TLS), which picks a connected replica for the
//! request's Host header and forwards over a QUIC stream.
//!
//! Phase 2 simplification worth flagging: request/response bodies are
//! still fully buffered in memory here (capped at `MAX_BODY_BYTES`, same
//! as the old implementation) rather than streamed byte-for-byte through
//! axum - true zero-buffering streaming end-to-end is a reasonable
//! follow-up, not attempted in this pass to keep the request/response
//! plumbing verifiable. What *did* change from the old wire protocol:
//! bodies travel as raw sealed chunks (see `tunnel_protocol_rs::framing`),
//! not base64-inflated JSON, and each request gets its own QUIC stream
//! instead of being multiplexed by `id` over one shared connection.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::Router;
use futures_util::stream;
use tunnel_protocol_rs::framing::{
    read_sealed_chunk_or_eof, read_sealed_json_frame, write_sealed_chunk, write_sealed_json_frame,
};
use tunnel_protocol_rs::{
    RequestHeader, ResponseOrError, StreamOpen, BODY_CHUNK_BYTES, MAX_BODY_BYTES,
};

use crate::registry::{ClientConnection, RoundRobinRegistry};
use crate::status_page::{send_status_page, StatusPageOptions, Step};
use uuid::Uuid;

const RATE_LIMIT_WINDOW: Duration = Duration::from_secs(60);

/// Fixed-window per-IP rate limiter - direct port of the old `isRateLimited`
/// (simpler than a sliding window/token bucket, same trade-off the TS
/// version already accepted: a burst can happen right at a window
/// boundary, judged not worth the extra complexity to avoid).
pub struct RateLimiter {
    limit_per_window: usize,
    buckets: Mutex<std::collections::HashMap<std::net::IpAddr, (Instant, usize)>>,
}

impl RateLimiter {
    pub fn new(limit_per_window: usize) -> Self {
        Self {
            limit_per_window,
            buckets: Mutex::new(std::collections::HashMap::new()),
        }
    }

    pub fn check(&self, ip: std::net::IpAddr) -> bool {
        let mut buckets = self.buckets.lock().unwrap();
        let now = Instant::now();
        let entry = buckets.entry(ip).or_insert((now, 0));
        if now.duration_since(entry.0) > RATE_LIMIT_WINDOW {
            *entry = (now, 0);
        }
        entry.1 += 1;
        entry.1 <= self.limit_per_window
    }
}

#[derive(Clone)]
pub struct HttpIngressState {
    pub connections: Arc<RoundRobinRegistry<String>>,
    pub rate_limiter: Arc<RateLimiter>,
    /// Mirrors `TRUST_PROXY` - only honor `X-Forwarded-For` when this
    /// process is known to sit behind a trusted reverse proxy (Caddy),
    /// otherwise a client could spoof it to dodge rate limiting.
    pub trust_proxy: bool,
    pub metrics: Arc<crate::metrics::MetricsStore>,
    /// Reserved path on this hostname that isn't a customer route - see
    /// `proxy_bootstrap`.
    pub public_hostname: String,
    pub backend_url: String,
    pub internal_secret: Option<String>,
    pub http_client: reqwest::Client,
}

pub fn router(state: HttpIngressState) -> Router {
    Router::new()
        .fallback(any(handle_request))
        .with_state(state)
}

fn client_ip(headers: &HeaderMap, connect_addr: SocketAddr, trust_proxy: bool) -> std::net::IpAddr {
    if trust_proxy {
        if let Some(forwarded) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
            if let Some(first) = forwarded.split(',').next() {
                if let Ok(ip) = first.trim().parse() {
                    return ip;
                }
            }
        }
    }
    connect_addr.ip()
}

async fn handle_request(
    State(state): State<HttpIngressState>,
    ConnectInfo(connect_addr): ConnectInfo<SocketAddr>,
    req: Request,
) -> Response {
    let ip = client_ip(req.headers(), connect_addr, state.trust_proxy);
    if !state.rate_limiter.check(ip) {
        return too_many_requests_response();
    }

    let hostname = req
        .headers()
        .get(axum::http::header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("")
        .to_string();

    // Reserved path on the tunnel-server's own public hostname (not a
    // customer route) - lets a tunnel-client bootstrap itself from just its
    // token by proxying straight to the backend, mirroring the old
    // `handleBootstrapRequest` special-case. Checked before the normal
    // hostname->connection routing below, which would otherwise treat this
    // exactly like an unrouted customer request.
    if hostname == state.public_hostname && req.uri().path() == "/bootstrap" {
        return proxy_bootstrap(&state, req).await;
    }

    if hostname.is_empty() {
        return unknown_hostname_response();
    }

    let Some(connection) = state.connections.pick(&hostname) else {
        return no_connection_response();
    };

    let Some(route) = connection.http_routes.get(&hostname) else {
        return no_connection_response();
    };

    let method = req.method().to_string();
    let path = req
        .uri()
        .path_and_query()
        .map(|pq| pq.as_str().to_string())
        .unwrap_or_else(|| "/".to_string());
    let mut headers = BTreeMap::new();
    for (key, value) in req.headers() {
        if key == axum::http::header::HOST {
            continue;
        }
        if let Ok(value_str) = value.to_str() {
            headers.insert(key.as_str().to_string(), value_str.to_string());
        }
    }

    let body = match axum::body::to_bytes(req.into_body(), MAX_BODY_BYTES as usize).await {
        Ok(body) => body,
        Err(_) => return payload_too_large_response(),
    };

    let header = RequestHeader {
        method,
        path,
        headers,
        local_target: route.local_target.clone(),
        settings: route.settings.clone(),
    };

    let tunnel_id = connection.tunnel_id.clone();
    let request_bytes = body.len() as u64;
    state.metrics.bump_bytes(&tunnel_id, request_bytes);
    match forward_over_quic(&state, &tunnel_id, &connection, &header, &body).await {
        Ok(response) => response,
        Err(message) => {
            eprintln!(
                "[tunnel-server-rs] forwarding failed for tunnel {tunnel_id} host {hostname}: {message}"
            );
            state.metrics.bump_request(&tunnel_id, true);
            origin_not_responding_response(&message)
        }
    }
}

/// Ports `handleBootstrapRequest`: proxies a tunnel-client's `POST
/// /bootstrap` straight through to the backend's internal endpoint, which
/// mints a fresh mTLS client certificate for the presented token. This
/// process never inspects the token or the response body - it's pure
/// reverse-proxying, guarded on the backend side by `TunnelInternalGuard`
/// (this call carries `internal_secret`, a customer's direct request to
/// this path never could).
async fn proxy_bootstrap(state: &HttpIngressState, req: Request) -> Response {
    let body = match axum::body::to_bytes(req.into_body(), MAX_BODY_BYTES as usize).await {
        Ok(body) => body,
        Err(_) => return payload_too_large_response(),
    };

    let mut request = state
        .http_client
        .post(format!("{}/api/v1/tunnels/bootstrap", state.backend_url))
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(body);
    if let Some(secret) = &state.internal_secret {
        request = request.header("x-tunnel-internal-secret", secret);
    }

    let response = match request.send().await {
        Ok(response) => response,
        Err(_) => return bad_gateway_response("failed to reach the tunnel service"),
    };

    let status = response.status().as_u16();
    let mut headers = BTreeMap::new();
    for (name, value) in response.headers() {
        // Hop-by-hop headers (RFC 9110 §7.6.1) describe THIS proxy hop, not
        // the one being relayed - forwarding them verbatim would either be
        // meaningless (e.g. a stale Connection/Transfer-Encoding) or break
        // axum's own response framing (Content-Length is recomputed from
        // the body below).
        let lower = name.as_str().to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "connection" | "transfer-encoding" | "content-length" | "keep-alive"
        ) {
            continue;
        }
        if let Ok(value_str) = value.to_str() {
            headers.insert(name.as_str().to_string(), value_str.to_string());
        }
    }
    let body = response.bytes().await.unwrap_or_default().to_vec();
    build_response(status, headers, body)
}

// Streams the response body chunk-by-chunk as it arrives from the tunnel
// client instead of buffering it into one Vec<u8> first - a long-lived
// response (an internet-radio-style continuous audio stream, SSE, chunked
// transfer-encoding with no defined end) never completes at all, so
// buffering the whole thing meant Caddy (and the browser) never got a
// single byte back and the request just hung forever. The status/headers
// are known as soon as the response frame arrives, so the axum Response
// (and its metrics/request-counted status) is built then; only the body
// itself streams in afterward.
async fn forward_over_quic(
    state: &HttpIngressState,
    tunnel_id: &str,
    connection: &ClientConnection,
    header: &RequestHeader,
    body: &Bytes,
) -> Result<Response, String> {
    let (mut send, mut recv) = connection
        .connection
        .open_bi()
        .await
        .map_err(|err| format!("failed to open a stream to the tunnel client: {err}"))?;

    write_sealed_json_frame(
        &mut send,
        &connection.key,
        &StreamOpen::Request(Box::new(header.clone())),
    )
    .await
    .map_err(|err| err.to_string())?;
    for chunk in body.chunks(BODY_CHUNK_BYTES) {
        write_sealed_chunk(&mut send, &connection.key, chunk)
            .await
            .map_err(|err| err.to_string())?;
    }
    send.finish().ok();

    let response: ResponseOrError = read_sealed_json_frame(&mut recv, &connection.key)
        .await
        .map_err(|err| err.to_string())?;
    let response_header = match response {
        ResponseOrError::Response(header) => header,
        ResponseOrError::Error(error) => return Err(error.message),
    };

    state
        .metrics
        .bump_request(tunnel_id, response_header.status >= 500);

    let key = connection.key;
    let metrics = state.metrics.clone();
    let tunnel_id = tunnel_id.to_string();
    let body_stream = stream::unfold(Some(recv), move |maybe_recv| {
        let metrics = metrics.clone();
        let tunnel_id = tunnel_id.clone();
        async move {
            let mut recv = maybe_recv?;
            match read_sealed_chunk_or_eof(&mut recv, &key).await {
                Ok(Some(chunk)) => {
                    metrics.bump_bytes(&tunnel_id, chunk.len() as u64);
                    Some((Ok::<Bytes, std::io::Error>(Bytes::from(chunk)), Some(recv)))
                }
                Ok(None) => None,
                Err(err) => Some((Err(std::io::Error::other(err.to_string())), None)),
            }
        }
    });

    Ok(build_streaming_response(
        response_header.status,
        response_header.headers,
        body_stream,
    ))
}

fn is_hop_by_hop_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "connection" | "transfer-encoding" | "content-length" | "keep-alive"
    )
}

fn build_streaming_response<S>(
    status: u16,
    headers: BTreeMap<String, String>,
    stream: S,
) -> Response
where
    S: futures_util::TryStream + Send + 'static,
    S::Ok: Into<Bytes>,
    S::Error: Into<axum::BoxError>,
{
    let mut builder =
        Response::builder().status(StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY));
    for (key, value) in headers {
        if is_hop_by_hop_header(&key) {
            continue;
        }
        if let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(key.as_bytes()),
            HeaderValue::from_str(&value),
        ) {
            builder = builder.header(name, value);
        }
    }
    builder
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| bad_gateway_response("failed to build response"))
}

fn build_response(status: u16, headers: BTreeMap<String, String>, body: Vec<u8>) -> Response {
    let mut builder =
        Response::builder().status(StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY));
    for (key, value) in headers {
        if is_hop_by_hop_header(&key) {
            continue;
        }
        if let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(key.as_bytes()),
            HeaderValue::from_str(&value),
        ) {
            builder = builder.header(name, value);
        }
    }
    builder
        .body(Body::from(body))
        .unwrap_or_else(|_| bad_gateway_response("failed to build response"))
}

// Cloudflare-style branded pages, ported verbatim (copy, styling, and the
// "You -> Eversit Tunnel -> origin" step diagram) from the old TS server's
// `renderStatusPage` - see `status_page.rs`. Kept separate from
// `no_connection_response`/`origin_not_responding_response` below matching
// the old code's own split between a request that never found a route at
// all (nothing to diagnose) and one that found a route but the client or
// its origin didn't answer (a step in the diagram is the failure).
// Plain-text fallback for failures that aren't a customer's tunnel at all
// (talking to our own backend, or building a malformed response) - the old
// TS server used plain `sendError` for these too, not the branded page.
fn bad_gateway_response(message: &str) -> Response {
    (StatusCode::BAD_GATEWAY, message.to_string()).into_response()
}

fn unknown_hostname_response() -> Response {
    send_status_page(StatusPageOptions {
        status: StatusCode::NOT_FOUND,
        title: "No tunnel configured for this address",
        description: "This hostname isn't set up as an Eversit Tunnel route. Double-check the domain in your dashboard, or that DNS has finished propagating.",
        request_id: Uuid::new_v4().to_string(),
        steps: None,
        detail: None,
    })
}

fn no_connection_response() -> Response {
    send_status_page(StatusPageOptions {
        status: StatusCode::BAD_GATEWAY,
        title: "Tunnel client is not connected",
        description: "Eversit Tunnel is routing correctly, but no tunnel-client is currently online for this address. The operator needs to start (or reconnect) their tunnel-client.",
        request_id: Uuid::new_v4().to_string(),
        steps: Some(vec![
            Step { label: "You", ok: true },
            Step { label: "Eversit Tunnel", ok: true },
            Step { label: "Tunnel Client", ok: false },
        ]),
        detail: None,
    })
}

fn origin_not_responding_response(message: &str) -> Response {
    send_status_page(StatusPageOptions {
        status: StatusCode::GATEWAY_TIMEOUT,
        title: "The server behind this tunnel did not respond",
        description: "Eversit Tunnel delivered your request to the tunnel-client, but the local server it forwards to didn't answer in time (or refused the connection). This is almost always an issue with that origin server, not with Eversit Tunnel.",
        request_id: Uuid::new_v4().to_string(),
        steps: Some(vec![
            Step { label: "You", ok: true },
            Step { label: "Eversit Tunnel", ok: true },
            Step { label: "Origin Server", ok: false },
        ]),
        detail: Some(message),
    })
}

fn payload_too_large_response() -> Response {
    (StatusCode::PAYLOAD_TOO_LARGE, "Request body too large").into_response()
}

fn too_many_requests_response() -> Response {
    (StatusCode::TOO_MANY_REQUESTS, "Rate limit exceeded").into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr};

    #[test]
    fn build_response_strips_hop_by_hop_headers_from_the_origin() {
        let mut headers = BTreeMap::new();
        headers.insert("transfer-encoding".to_string(), "chunked".to_string());
        headers.insert("content-length".to_string(), "999".to_string());
        headers.insert("connection".to_string(), "keep-alive".to_string());
        headers.insert("content-type".to_string(), "text/plain".to_string());

        let response = build_response(200, headers, b"hello".to_vec());

        assert!(response.headers().get("transfer-encoding").is_none());
        assert!(response.headers().get("connection").is_none());
        assert_eq!(
            response.headers().get("content-type").unwrap(),
            "text/plain"
        );
        // axum/hyper compute the real Content-Length from the body itself -
        // the origin's (possibly wrong, e.g. for a chunked response) value
        // must not survive into the outgoing response.
        assert_ne!(
            response
                .headers()
                .get("content-length")
                .map(|v| v.to_str().unwrap()),
            Some("999")
        );
    }

    #[test]
    fn rate_limiter_allows_up_to_the_limit_then_blocks() {
        let limiter = RateLimiter::new(3);
        let ip = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1));
        assert!(limiter.check(ip));
        assert!(limiter.check(ip));
        assert!(limiter.check(ip));
        assert!(!limiter.check(ip));
    }

    #[test]
    fn rate_limiter_tracks_ips_independently() {
        let limiter = RateLimiter::new(1);
        let a = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1));
        let b = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2));
        assert!(limiter.check(a));
        assert!(limiter.check(b));
        assert!(!limiter.check(a));
        assert!(!limiter.check(b));
    }

    #[test]
    fn client_ip_uses_socket_addr_when_not_trusting_proxy() {
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", "9.9.9.9".parse().unwrap());
        let addr: SocketAddr = "127.0.0.1:1234".parse().unwrap();
        assert_eq!(client_ip(&headers, addr, false), addr.ip());
    }

    #[test]
    fn client_ip_uses_forwarded_header_when_trusting_proxy() {
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", "9.9.9.9, 10.0.0.1".parse().unwrap());
        let addr: SocketAddr = "127.0.0.1:1234".parse().unwrap();
        assert_eq!(
            client_ip(&headers, addr, true),
            IpAddr::V4(Ipv4Addr::new(9, 9, 9, 9))
        );
    }

    /// Real end-to-end proof of the `/bootstrap` reverse-proxy: a fake
    /// "backend" that echoes back whatever body it received alongside a
    /// fixed status/header, a real `router(state)` bound to a real
    /// listener, and a real HTTP POST through it.
    #[tokio::test]
    async fn bootstrap_path_is_proxied_to_the_backend_verbatim() {
        let backend_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let backend_port = backend_listener.local_addr().unwrap().port();
        let backend_router = axum::Router::new().route(
            "/api/v1/tunnels/bootstrap",
            axum::routing::post(|headers: HeaderMap, body: Bytes| async move {
                assert_eq!(
                    headers.get("x-tunnel-internal-secret").unwrap(),
                    "test-secret"
                );
                (
                    StatusCode::OK,
                    [(axum::http::header::CONTENT_TYPE, "application/json")],
                    body,
                )
            }),
        );
        tokio::spawn(async move {
            axum::serve(backend_listener, backend_router).await.unwrap();
        });

        let state = HttpIngressState {
            connections: Arc::new(RoundRobinRegistry::new()),
            rate_limiter: Arc::new(RateLimiter::new(1000)),
            trust_proxy: false,
            metrics: Arc::new(crate::metrics::MetricsStore::new()),
            public_hostname: "tunnel.test".to_string(),
            backend_url: format!("http://127.0.0.1:{backend_port}"),
            internal_secret: Some("test-secret".to_string()),
            http_client: reqwest::Client::new(),
        };

        let ingress_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ingress_port = ingress_listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            axum::serve(
                ingress_listener,
                router(state).into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });

        let response = reqwest::Client::new()
            .post(format!("http://127.0.0.1:{ingress_port}/bootstrap"))
            .header(axum::http::header::HOST, "tunnel.test")
            .body(r#"{"token":"tok_abc"}"#)
            .send()
            .await
            .unwrap();

        assert_eq!(response.status(), 200);
        assert_eq!(response.text().await.unwrap(), r#"{"token":"tok_abc"}"#);
    }
}
