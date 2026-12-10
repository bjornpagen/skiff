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

/// `Cross-Origin-Resource-Policy` header name and value.
pub const CORP_NAME: &str = "cross-origin-resource-policy";
pub const CORP_VALUE: &str = "same-origin";

/// `X-Frame-Options` header name and value.
pub const XFO_NAME: &str = "x-frame-options";
pub const XFO_VALUE: &str = "DENY";

/// `X-Content-Type-Options` header name and value.
pub const XCTO_NAME: &str = "x-content-type-options";
pub const XCTO_VALUE: &str = "nosniff";

/// `Referrer-Policy` header name and value.
pub const REFERRER_NAME: &str = "referrer-policy";
pub const REFERRER_VALUE: &str = "no-referrer";

/// `Content-Security-Policy` header name and value tailored to `web/index.html` and bundled workers.
pub const CSP_NAME: &str = "content-security-policy";
pub const CSP_VALUE: &str = "default-src 'none'; script-src 'self'; style-src 'unsafe-inline'; img-src 'self' data: blob:; worker-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";

/// `Cache-Control` directive for bundled page assets.
pub const NO_CACHE: &str = "no-cache";

/// Response middleware adding cross-origin isolation and browser hardening headers to every response.
pub async fn isolated(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(COOP_NAME, HeaderValue::from_static(COOP_VALUE));
    headers.insert(COEP_NAME, HeaderValue::from_static(COEP_VALUE));
    headers.insert(CORP_NAME, HeaderValue::from_static(CORP_VALUE));
    headers.insert(XFO_NAME, HeaderValue::from_static(XFO_VALUE));
    headers.insert(XCTO_NAME, HeaderValue::from_static(XCTO_VALUE));
    headers.insert(REFERRER_NAME, HeaderValue::from_static(REFERRER_VALUE));
    headers.insert(CSP_NAME, HeaderValue::from_static(CSP_VALUE));
    response
}
