use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::settings::TunnelRouteSettings;

/// Header frame opening a QUIC stream carrying one HTTP request. Unlike the
/// old `TunnelRequestMessage`, this has no `id` and no body - the stream
/// itself is the correlation, and the body follows as raw bytes (or sealed
/// chunks, see `crate::framing`) on the same stream rather than a
/// base64-encoded field.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestHeader {
    pub method: String,
    pub path: String,
    pub headers: BTreeMap<String, String>,
    /// Which local address on the client's network to forward to - see
    /// `TunnelRouteSettings` doc comment for why this travels per-request.
    pub local_target: String,
    #[serde(default)]
    pub settings: Option<TunnelRouteSettings>,
}

/// Header frame opening the response half of the same stream.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResponseHeader {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
}

/// Sent instead of a `ResponseHeader` when the local target couldn't be
/// reached at all (mirrors the old `TunnelErrorMessage`, again without an
/// `id` since the stream is the correlation).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorMessage {
    pub message: String,
}

/// Header frame opening a QUIC stream carrying one raw TCP-tunnel
/// connection. After this frame, the stream *is* the byte pipe in both
/// directions - closing it replaces the old `tcp-close` message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TcpOpen {
    pub remote_port: u16,
    pub local_target: String,
}

/// Sent once on the long-lived control stream, immediately after the QUIC
/// handshake completes. Carries the bearer token in the clear at the app
/// layer (transport TLS 1.3 + mTLS already cover confidentiality/identity
/// here) since the AEAD key used for every later message is itself derived
/// from this token - see `crate::crypto::derive_tunnel_key`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandshakeMessage {
    pub token: String,
    pub replica_id: String,
    pub replica_hostname: String,
    pub replica_platform: String,
    pub replica_arch: String,
}

/// The first frame on every stream the server opens toward the client -
/// tags which of the two kinds of work this stream carries, since both
/// arrive the same way (`connection.accept_bi()` on the client side) and
/// need to be told apart before either header struct can be deserialized.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum StreamOpen {
    #[serde(rename = "request")]
    Request(Box<RequestHeader>),
    #[serde(rename = "tcpOpen")]
    TcpOpen(TcpOpen),
}

/// The first frame the client sends back on an HTTP-request stream, after
/// forwarding to the local target - either the response it got back, or
/// why it couldn't get one at all. Tagged for the same reason as
/// `StreamOpen`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ResponseOrError {
    #[serde(rename = "response")]
    Response(ResponseHeader),
    #[serde(rename = "error")]
    Error(ErrorMessage),
}

/// One route as sent by the backend's `validateToken` response - either an
/// HTTP route (`hostname` set) or a TCP route (`remote_port` set).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteConfig {
    pub protocol: String,
    #[serde(default)]
    pub hostname: Option<String>,
    #[serde(default)]
    pub remote_port: Option<u16>,
    pub local_target: String,
    #[serde(default)]
    pub settings: Option<TunnelRouteSettings>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandshakeAck {
    pub tunnel_id: String,
    pub routes: Vec<RouteConfig>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandshakeError {
    pub message: String,
}

/// The one frame the server sends back on the control stream after reading
/// a `HandshakeMessage` - tagged so the client can tell the two apart on
/// the wire (both are otherwise plain JSON objects with no shared shape).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum HandshakeResult {
    #[serde(rename = "ack")]
    Ack(HandshakeAck),
    #[serde(rename = "error")]
    Error(HandshakeError),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_round_trips<T>(value: T)
    where
        T: Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
    {
        let json = serde_json::to_string(&value).unwrap();
        let back: T = serde_json::from_str(&json).unwrap();
        assert_eq!(value, back);
    }

    #[test]
    fn request_header_round_trips_with_no_settings() {
        assert_round_trips(RequestHeader {
            method: "GET".to_string(),
            path: "/".to_string(),
            headers: BTreeMap::new(),
            local_target: "http://127.0.0.1:3000".to_string(),
            settings: None,
        });
    }

    #[test]
    fn request_header_round_trips_with_settings() {
        assert_round_trips(RequestHeader {
            method: "POST".to_string(),
            path: "/api/v1/thing".to_string(),
            headers: BTreeMap::from([("content-type".to_string(), "application/json".to_string())]),
            local_target: "https://127.0.0.1:8443".to_string(),
            settings: Some(TunnelRouteSettings {
                tls_skip_verify: Some(true),
                ..Default::default()
            }),
        });
    }

    #[test]
    fn response_header_round_trips() {
        assert_round_trips(ResponseHeader {
            status: 200,
            headers: BTreeMap::new(),
        });
    }

    #[test]
    fn error_message_round_trips() {
        assert_round_trips(ErrorMessage {
            message: "Local service unreachable: connect ECONNREFUSED".to_string(),
        });
    }

    #[test]
    fn tcp_open_round_trips() {
        assert_round_trips(TcpOpen {
            remote_port: 22022,
            local_target: "127.0.0.1:22".to_string(),
        });
    }

    #[test]
    fn handshake_message_round_trips() {
        assert_round_trips(HandshakeMessage {
            token: "tok_abc123".to_string(),
            replica_id: "5b3e...".to_string(),
            replica_hostname: "eversitd-7f8c9".to_string(),
            replica_platform: "linux".to_string(),
            replica_arch: "x64".to_string(),
        });
    }

    #[test]
    fn handshake_ack_round_trips_with_mixed_routes() {
        assert_round_trips(HandshakeAck {
            tunnel_id: "tun_1".to_string(),
            routes: vec![
                RouteConfig {
                    protocol: "HTTP".to_string(),
                    hostname: Some("app.example.com".to_string()),
                    remote_port: None,
                    local_target: "http://127.0.0.1:3000".to_string(),
                    settings: None,
                },
                RouteConfig {
                    protocol: "TCP".to_string(),
                    hostname: None,
                    remote_port: Some(22022),
                    local_target: "127.0.0.1:22".to_string(),
                    settings: None,
                },
            ],
        });
    }

    #[test]
    fn handshake_error_round_trips() {
        assert_round_trips(HandshakeError {
            message: "Invalid token".to_string(),
        });
    }

    #[test]
    fn stream_open_distinguishes_request_from_tcp_open_on_the_wire() {
        let request = StreamOpen::Request(Box::new(RequestHeader {
            method: "GET".to_string(),
            path: "/".to_string(),
            headers: BTreeMap::new(),
            local_target: "http://127.0.0.1:3000".to_string(),
            settings: None,
        }));
        let json = serde_json::to_string(&request).unwrap();
        assert!(json.contains("\"type\":\"request\""));
        assert_round_trips(request);

        let tcp_open = StreamOpen::TcpOpen(TcpOpen {
            remote_port: 22022,
            local_target: "127.0.0.1:22".to_string(),
        });
        let json = serde_json::to_string(&tcp_open).unwrap();
        assert!(json.contains("\"type\":\"tcpOpen\""));
        assert_round_trips(tcp_open);
    }

    #[test]
    fn response_or_error_distinguishes_response_from_error_on_the_wire() {
        let response = ResponseOrError::Response(ResponseHeader {
            status: 200,
            headers: BTreeMap::new(),
        });
        let json = serde_json::to_string(&response).unwrap();
        assert!(json.contains("\"type\":\"response\""));
        assert_round_trips(response);

        let error = ResponseOrError::Error(ErrorMessage {
            message: "Local service unreachable".to_string(),
        });
        let json = serde_json::to_string(&error).unwrap();
        assert!(json.contains("\"type\":\"error\""));
        assert_round_trips(error);
    }

    #[test]
    fn handshake_result_distinguishes_ack_from_error_on_the_wire() {
        let ack = HandshakeResult::Ack(HandshakeAck {
            tunnel_id: "tun_1".to_string(),
            routes: vec![],
        });
        let json = serde_json::to_string(&ack).unwrap();
        assert!(json.contains("\"type\":\"ack\""));
        assert_round_trips(ack);

        let error = HandshakeResult::Error(HandshakeError {
            message: "Invalid token".to_string(),
        });
        let json = serde_json::to_string(&error).unwrap();
        assert!(json.contains("\"type\":\"error\""));
        assert_round_trips(error);
    }
}
