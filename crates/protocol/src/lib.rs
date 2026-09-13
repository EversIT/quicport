//! Wire protocol shared by `tunnel-server-rs` and `tunnel-client-rs`, the
//! Rust/QUIC rewrite of `apps/tunnel-server`/`apps/tunnel-client`. Mirrors
//! `packages/tunnel-protocol`'s TS lib in scope (message shapes, route
//! settings, the HKDF/AES-256-GCM key-derivation-and-encryption scheme) but
//! adopts one QUIC bidirectional stream per HTTP request or TCP-tunnel
//! connection instead of one shared connection multiplexed by a message
//! `id` - see each module's doc comment for what changed and why.

pub mod crypto;
pub mod framing;
pub mod message;
pub mod settings;

pub use crypto::{derive_tunnel_key, CryptoError, TunnelKey};
pub use framing::{FrameError, BODY_CHUNK_BYTES, MAX_FRAME_BYTES};
pub use message::{
    ErrorMessage, HandshakeAck, HandshakeError, HandshakeMessage, HandshakeResult, RequestHeader,
    ResponseHeader, ResponseOrError, RouteConfig, StreamOpen, TcpOpen,
};
pub use settings::TunnelRouteSettings;

/// Same cap as the TS lib's `MAX_BODY_BYTES`, but now advisory/enforced by
/// forwarding logic as a total-bytes-seen counter rather than a hard
/// whole-body buffering limit, since bodies stream in `BODY_CHUNK_BYTES`
/// pieces instead of being buffered fully before sending.
pub const MAX_BODY_BYTES: u64 = 10 * 1024 * 1024;
