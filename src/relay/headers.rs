//! Security and cross-origin isolation headers for every HTTP response from the relay.
//!
//! Cross-origin isolation (COOP `same-origin`, COEP `require-corp`) enables
//! `window.crossOriginIsolated`, `SharedArrayBuffer` / `Atomics` in `web/src/stats.ts`
//! and `web/src/client/main.ts`, microsecond `performance.now()` timing, and audio
//! worklets. Every asset the page loads is served directly by the relay.

use axum::http::HeaderValue;
use axum::response::Response;

/// `Cross-Origin-Opener-Policy` header name and value.
pub const COOP_NAME: &str = "cross-origin-opener-policy";
pub const COOP_VALUE: &str = "same-origin";

/// `Cross-Origin-Embedder-Policy` header name and value.
pub const COEP_NAME: &str = "cross-origin-embedder-policy";
pub const COEP_VALUE: &str = "require-corp";

/// `Cache-Control` directive for bundled page assets.
pub const NO_CACHE: &str = "no-cache";

/// Response middleware adding COOP and COEP headers to every relay response.
pub async fn isolated(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(COOP_NAME, HeaderValue::from_static(COOP_VALUE));
    headers.insert(COEP_NAME, HeaderValue::from_static(COEP_VALUE));
    response
}
