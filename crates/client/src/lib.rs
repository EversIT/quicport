//! Phase 1 of the Rust/QUIC rewrite of `apps/tunnel-client`: bootstrap,
//! QUIC connect, mTLS, and the in-band handshake. No HTTP/TCP forwarding
//! yet; see the plan at `happy-beaming-hummingbird.md` for the full phase
//! breakdown.

pub mod bootstrap;
pub mod connect;
pub mod forward_http;
pub mod forward_tcp;
pub mod handshake;
pub mod logging;
pub mod serve;
pub mod tls;

pub use bootstrap::{resolve_connection_info, BootstrapError, ConnectionInfo};
pub use connect::{connect as connect_quic, ConnectError};
pub use handshake::{perform_handshake, HandshakeIoError, ReplicaInfo};
pub use logging::{log, Level};
pub use serve::serve_connection;
pub use tls::TlsError;
pub use tunnel_protocol_rs::derive_tunnel_key;
