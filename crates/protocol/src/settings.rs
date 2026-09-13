use serde::{Deserialize, Serialize};

/// Per-route "additional application settings", mirrors
/// `packages/tunnel-protocol/src/lib/tunnel-protocol.ts`'s `TunnelRouteSettings`
/// field-for-field (same camelCase JSON keys, since this struct is
/// deserialized straight from the NestJS backend's route config, which is
/// unaffected by this rewrite). All fields are optional and only meaningful
/// for HTTP routes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TunnelRouteSettings {
    pub host_header: Option<String>,
    pub tls_skip_verify: Option<bool>,
    pub tls_server_name: Option<String>,
    pub tls_match_sni_to_host: Option<bool>,
    pub tls_ca_pem: Option<String>,
    pub connect_timeout_ms: Option<u64>,
    pub tls_timeout_ms: Option<u64>,
    pub http2_origin: Option<bool>,
    pub keep_alive_timeout_ms: Option<u64>,
    pub keep_alive_connections: Option<u32>,
    pub tcp_keep_alive_interval_ms: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_with_every_field_none() {
        let settings = TunnelRouteSettings::default();
        let json = serde_json::to_string(&settings).unwrap();
        let back: TunnelRouteSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(settings, back);
    }

    #[test]
    fn deserializes_from_empty_object() {
        // The backend may omit a settings object entirely, or send `{}` -
        // both must produce all-None, not an error.
        let settings: TunnelRouteSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(settings, TunnelRouteSettings::default());
    }

    #[test]
    fn deserializes_partial_object() {
        let settings: TunnelRouteSettings =
            serde_json::from_str(r#"{"tlsSkipVerify":true,"hostHeader":"internal.local"}"#)
                .unwrap();
        assert_eq!(settings.tls_skip_verify, Some(true));
        assert_eq!(settings.host_header, Some("internal.local".to_string()));
        assert_eq!(settings.tls_server_name, None);
    }
}
