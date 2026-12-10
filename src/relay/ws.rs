//! WebSocket upgrade handler, outbound [`Page`] sink, and diagnostic/hygiene helpers.

use super::session;
use crate::protocol::{Capability, Failure, MAX_MESSAGE};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use futures_util::stream::SplitSink;
use futures_util::SinkExt;
use std::future::Future;
use std::sync::Arc;

/// Maximum concurrent WebSocket sessions accepted on `/ws`.
pub const MAX_CONCURRENT_SESSIONS: usize = 16;

/// Outbound WebSocket sink abstraction (real `WebSocket` in production, channel in unit tests).
pub trait Page {
    fn send(&mut self, msg: Message) -> impl Future<Output = Result<(), session::SessionEnd>>;
}

impl Page for SplitSink<WebSocket, Message> {
    async fn send(&mut self, msg: Message) -> Result<(), session::SessionEnd> {
        SinkExt::send(self, msg)
            .await
            .map_err(session::SessionEnd::PageLost)
    }
}

/// Axum handler upgrading `/ws` to a binary WebSocket session bounded by [`MAX_MESSAGE`]
/// (both message and individual frame sizes) and [`MAX_CONCURRENT_SESSIONS`].
pub async fn upgrade(ws: WebSocketUpgrade, State(cfg): State<Arc<session::Config>>) -> Response {
    let Ok(permit) = cfg.ws_permits.clone().try_acquire_owned() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "too many concurrent WebSocket sessions",
        )
            .into_response();
    };
    ws.max_message_size(MAX_MESSAGE)
        .max_frame_size(MAX_MESSAGE)
        .on_upgrade(move |socket| async move {
            let _permit = permit;
            session::run(socket, cfg).await;
        })
}

/// Constructs a valid [`Failure`] (`1..=1024` Unicode scalar values) from any diagnostic text.
pub fn failure(detail: impl AsRef<str>) -> Failure {
    let text = detail.as_ref();
    let bounded: String = if text.is_empty() {
        "relay error".to_string()
    } else {
        text.chars().take(Failure::MAX_LEN).collect()
    };
    Failure::new(bounded).expect("non-empty string truncated to Failure::MAX_LEN")
}

/// Overwrites `buf` with zeroes using volatile writes (scrubs transient capability buffers).
pub fn zeroize(buf: &mut [u8]) {
    Capability::scrub(buf);
}
