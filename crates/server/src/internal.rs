//! Ports `checkHostnameExists`/the `/internal/ask-tls` handler from
//! `apps/tunnel-server/src/main.ts`: backs Caddy's on-demand-TLS `ask`
//! callback (see the Helm chart's Caddyfile, `on_demand_tls { ask
//! http://127.0.0.1:{INTERNAL_PORT}/internal/ask-tls }`) - without this
//! listener, Caddy's ask request fails outright and it refuses to issue or
//! serve a certificate for *any* hostname, `PUBLIC_HOSTNAME` included
//! (confirmed live: this was missing entirely, and broke TLS for the whole
//! tunnel-server, not just customer routes).
//!
//! Bound to `127.0.0.1` only, same as the old implementation - never meant
//! to be reachable except from Caddy's sidecar container sharing this
//! pod's network namespace, so it can't be used from the internet to
//! enumerate configured hostnames or spam the backend with lookups.

use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::Router;
use serde::Deserialize;

#[derive(Clone)]
pub struct InternalState {
    pub public_hostname: String,
    pub backend_url: String,
    pub internal_secret: Option<String>,
    pub http_client: reqwest::Client,
}

pub fn router(state: InternalState) -> Router {
    Router::new()
        .route("/internal/ask-tls", get(ask_tls))
        .with_state(Arc::new(state))
}

#[derive(Deserialize)]
struct AskTlsQuery {
    domain: Option<String>,
}

#[derive(Deserialize)]
struct HostnameExistsResponse {
    #[serde(default)]
    exists: bool,
}

async fn ask_tls(
    State(state): State<Arc<InternalState>>,
    Query(query): Query<AskTlsQuery>,
) -> StatusCode {
    let Some(domain) = query.domain.filter(|d| !d.is_empty()) else {
        return StatusCode::NOT_FOUND;
    };

    if domain == state.public_hostname {
        return StatusCode::OK;
    }

    if hostname_exists(&state, &domain).await {
        StatusCode::OK
    } else {
        StatusCode::NOT_FOUND
    }
}

async fn hostname_exists(state: &InternalState, hostname: &str) -> bool {
    let mut request = state.http_client.get(format!(
        "{}/api/v1/tunnels/routes/hostname-exists",
        state.backend_url
    ));
    request = request.query(&[("hostname", hostname)]);
    if let Some(secret) = &state.internal_secret {
        request = request.header("x-tunnel-internal-secret", secret);
    }

    let Ok(response) = request.send().await else {
        return false;
    };
    if !response.status().is_success() {
        return false;
    }
    response
        .json::<HostnameExistsResponse>()
        .await
        .map(|body| body.exists)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode as HttpStatusCode;

    fn test_state(backend_url: String) -> InternalState {
        InternalState {
            public_hostname: "tunnel.eversit.de".to_string(),
            backend_url,
            internal_secret: Some("test-secret".to_string()),
            http_client: reqwest::Client::new(),
        }
    }

    #[tokio::test]
    async fn public_hostname_is_always_permitted_without_calling_the_backend() {
        // Backend URL deliberately unreachable - if this hit the network at
        // all, the test would hang/fail instead of returning immediately.
        let state = test_state("http://127.0.0.1:1".to_string());
        let status = ask_tls(
            State(Arc::new(state)),
            Query(AskTlsQuery {
                domain: Some("tunnel.eversit.de".to_string()),
            }),
        )
        .await;
        assert_eq!(status, HttpStatusCode::OK);
    }

    #[tokio::test]
    async fn missing_domain_is_rejected() {
        let state = test_state("http://127.0.0.1:1".to_string());
        let status = ask_tls(State(Arc::new(state)), Query(AskTlsQuery { domain: None })).await;
        assert_eq!(status, HttpStatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn customer_hostname_is_checked_against_the_backend() {
        let backend_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let backend_port = backend_listener.local_addr().unwrap().port();
        let backend_router = axum::Router::new().route(
            "/api/v1/tunnels/routes/hostname-exists",
            get(
                |axum::extract::Query(q): axum::extract::Query<
                    std::collections::HashMap<String, String>,
                >| async move {
                    let exists = q
                        .get("hostname")
                        .map(|h| h == "customer.example.com")
                        .unwrap_or(false);
                    axum::Json(serde_json::json!({ "exists": exists }))
                },
            ),
        );
        tokio::spawn(async move {
            axum::serve(backend_listener, backend_router).await.unwrap();
        });

        let state = test_state(format!("http://127.0.0.1:{backend_port}"));

        let ok_status = ask_tls(
            State(Arc::new(InternalState {
                public_hostname: state.public_hostname.clone(),
                backend_url: state.backend_url.clone(),
                internal_secret: state.internal_secret.clone(),
                http_client: state.http_client.clone(),
            })),
            Query(AskTlsQuery {
                domain: Some("customer.example.com".to_string()),
            }),
        )
        .await;
        assert_eq!(ok_status, HttpStatusCode::OK);

        let missing_status = ask_tls(
            State(Arc::new(state)),
            Query(AskTlsQuery {
                domain: Some("unknown.example.com".to_string()),
            }),
        )
        .await;
        assert_eq!(missing_status, HttpStatusCode::NOT_FOUND);
    }
}
