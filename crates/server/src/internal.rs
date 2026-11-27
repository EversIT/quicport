use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::Router;
use serde::Deserialize;
use std::sync::Arc;
#[derive(Clone)]
pub struct InternalState {
    pub public_hostname: String,
    pub control: Arc<dyn crate::control_plane::ControlPlane>,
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
/// Caddy's `on_demand_tls { ask ... }`: 200 = may issue a certificate.
async fn ask_tls(
    State(state): State<Arc<InternalState>>,
    Query(query): Query<AskTlsQuery>,
) -> StatusCode {
    let Some(domain) = query.domain.filter(|d| !d.is_empty()) else {
        return StatusCode::NOT_FOUND;
    };
    if domain.eq_ignore_ascii_case(&state.public_hostname) {
        return StatusCode::OK;
    }
    if state.control.hostname_exists(&domain).await {
        StatusCode::OK
    } else {
        StatusCode::NOT_FOUND
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode as HttpStatusCode;
    fn test_state(backend_url: String) -> InternalState {
        let _ = rustls::crypto::ring::default_provider().install_default();
        InternalState {
            public_hostname: "tunnel.example.com".to_string(),
            control: Arc::new(crate::BackendClient::new(
                backend_url,
                Some("test-secret".to_string()),
            )),
        }
    }
    #[tokio::test]
    async fn public_hostname_is_always_permitted_without_calling_the_backend() {
        let state = test_state("http://127.0.0.1:1".to_string());
        let status = ask_tls(
            State(Arc::new(state)),
            Query(AskTlsQuery {
                domain: Some("tunnel.example.com".to_string()),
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
                    axum::Json(serde_json::json!({ "exists" : exists }))
                },
            ),
        );
        tokio::spawn(async move {
            axum::serve(backend_listener, backend_router).await.unwrap();
        });
        let state = test_state(format!("http://127.0.0.1:{backend_port}"));
        let ok_status = ask_tls(
            State(Arc::new(state.clone())),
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
