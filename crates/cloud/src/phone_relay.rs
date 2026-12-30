//! Tickets for Zuse Relay (`internal-docs/remote.md`). The relay is a program of
//! its own: this only says which account a computer belongs to.
use crate::{access::AccessKind, error::ApiError, routes::AppState};
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, header},
    response::{IntoResponse, Response},
    routing::post,
};
use zuse_protocol::phone_relay::{DISABLED, TICKET_PATH, Ticket};

/// The relay's address. The relay is offered once this is set.
pub const ORIGIN: &str = "ZUSE_CLOUD_RELAY_ORIGIN";

pub fn routes() -> Router<AppState> {
    let origin = std::env::var(ORIGIN)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .and_then(|value| {
            let origin = relay_origin(value.trim());
            if origin.is_none() {
                tracing::error!("{ORIGIN} must be an HTTPS origin; Zuse Relay is off");
            }
            origin
        });
    serving(origin)
}
fn serving(origin: Option<String>) -> Router<AppState> {
    Router::new().route(
        TICKET_PATH,
        post(move |state, headers| ticket(origin, state, headers)),
    )
}
fn relay_origin(value: &str) -> Option<String> {
    let url = reqwest::Url::parse(value).ok()?;
    let local = matches!(url.host_str()?, "127.0.0.1" | "localhost");
    let origin = url.origin().ascii_serialization();
    ((url.scheme() == "https" || local) && value.trim_end_matches('/') == origin).then_some(origin)
}
async fn ticket(
    origin: Option<String>,
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let (Some(origin), Some(runtime)) = (origin, state.runtime.as_ref()) else {
        return Err(ApiError::unavailable(DISABLED));
    };
    let ticket = runtime.relay_ticket(&access.actor.account_id)?;
    let headers = [(header::CACHE_CONTROL, "no-store")];
    Ok((headers, Json(Ticket { origin, ticket })).into_response())
}

#[cfg(test)]
mod tests {
    use super::relay_origin;

    #[test]
    fn only_a_plain_https_origin_turns_the_relay_on() {
        let kept = Some("https://relay.example.test".to_owned());
        assert_eq!(relay_origin("https://relay.example.test"), kept);
        assert_eq!(relay_origin("https://relay.example.test/"), kept);
        assert!(relay_origin("http://127.0.0.1:27657").is_some());
        for wrong in [
            "http://relay.example.test",
            "https://relay.example.test/x",
            "relay",
        ] {
            assert_eq!(relay_origin(wrong), None, "{wrong}");
        }
    }
}
