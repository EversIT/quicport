//! Phase 1 of the Rust/QUIC rewrite of `apps/tunnel-server`: just the
//! control-plane QUIC listener, mTLS, and the in-band handshake that
//! replaces the old `/register` WS-upgrade. No HTTP/TCP forwarding yet;
//! see the plan at `happy-beaming-hummingbird.md` for the full phase
//! breakdown.

pub mod backend_client;
pub mod http_ingress;
pub mod internal;
pub mod metrics;
pub mod quic_listener;
pub mod registry;
pub mod status_page;
pub mod tcp_ingress;
pub mod tls;

pub use backend_client::{BackendClient, TokenValidator, ValidateOutcome};
pub use metrics::MetricsStore;
pub use quic_listener::{accept_handshake, bind, HandshakeAcceptError, ListenerError};
pub use registry::{ClientConnection, RoundRobinRegistry};
pub use tls::TlsError;

/// Default control-plane QUIC port if `CONTROL_QUIC_PORT` isn't set -
/// distinct from the old WS listener's `CONTROL_TLS_PORT` (8443) so both
/// can run side by side during the staged rollout (Phase 5).
pub const DEFAULT_CONTROL_QUIC_PORT: u16 = 8444;
