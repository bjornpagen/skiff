//! HTTP routes for the relay's embedded web client and WebSocket endpoint.

use super::{access, headers, session, ws};
use axum::handler::Handler;
use axum::http::header;
use axum::response::IntoResponse;
use axum::routing::{get, MethodRouter};
use axum::Router;
use std::sync::Arc;

/// Serves an embedded static asset with `no-cache`.
fn asset<S: Clone + Send + Sync + 'static>(
    content_type: &'static str,
    bytes: &'static [u8],
) -> MethodRouter<S> {
    get(move || async move {
        (
            [
                (header::CONTENT_TYPE, content_type),
                (header::CACHE_CONTROL, headers::NO_CACHE),
            ],
            bytes,
        )
            .into_response()
    })
}

/// Scripts bundled from `web/src` by `build.rs`.
macro_rules! bundled {
    ($name:literal) => {
        asset(
            "text/javascript; charset=utf-8",
            include_bytes!(concat!(env!("OUT_DIR"), "/web/", $name)),
        )
    };
}

/// Builds the relay's HTTP router for `port`, mounting the production `/ws` upgrade handler.
pub fn router(sessions: Arc<session::Config>, port: u16) -> Router {
    router_with(sessions, port, ws::upgrade)
}

/// Builds the relay's HTTP router for `port`, mounting a custom `/ws` handler with `state`.
///
/// Used directly by integration tests to wire a mock control stream and mock Unix lane
/// behind the full HTTP, COOP/COEP, Host/Origin, and WebSocket stack.
pub fn router_with<S, H, T>(state: S, port: u16, ws_handler: H) -> Router
where
    S: Clone + Send + Sync + 'static,
    H: Handler<T, S>,
    T: 'static,
{
    let index = asset(
        "text/html; charset=utf-8",
        include_bytes!("../../web/index.html"),
    );
    Router::new()
        .route("/", index.clone())
        .route("/index.html", index)
        .route("/client.js", bundled!("client.js"))
        .route("/worker.js", bundled!("worker.js"))
        .route("/audio.js", bundled!("audio.js"))
        .route("/mic.js", bundled!("mic.js"))
        .route(
            "/favicon.ico",
            asset("image/x-icon", include_bytes!("../../web/favicon.ico")),
        )
        .route("/ws", get(ws_handler))
        .with_state(state)
        .layer(axum::middleware::map_response(headers::isolated))
        // Outermost layer runs first: reject bad Host / Origin before serving any asset.
        .layer(axum::middleware::from_fn_with_state(
            access::Page { port },
            access::check,
        ))
}
