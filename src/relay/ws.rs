//! WebSocket upgrade handler, outbound [`Page`] sink, and diagnostic/hygiene helpers.

use super::session;
use crate::protocol::{Failure, MAX_MESSAGE};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::response::Response;
use futures_util::stream::SplitSink;
use futures_util::SinkExt;
use std::future::Future;
use std::sync::Arc;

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

/// Axum handler upgrading `/ws` to a binary WebSocket session bounded by [`MAX_MESSAGE`].
pub async fn upgrade(ws: WebSocketUpgrade, State(cfg): State<Arc<session::Config>>) -> Response {
    ws.max_message_size(MAX_MESSAGE)
        .on_upgrade(move |socket| session::run(socket, cfg))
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
    for b in buf {
        // SAFETY: `b` is a valid, aligned, exclusive reference into `buf`.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}
