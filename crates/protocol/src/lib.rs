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
pub const MAX_BODY_BYTES: u64 = 10 * 1024 * 1024;
