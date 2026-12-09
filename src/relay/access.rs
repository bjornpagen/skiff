//! Which HTTP and WebSocket requests the relay answers.
//!
//! Browsers allow any page to open a WebSocket to loopback, and a domain rebound to
//! `127.0.0.1` even appears same-origin. The relay therefore answers only for its own
//! `Host` (`127.0.0.1` or `localhost` at the relay's listening port) and refuses requests
//! whose `Origin` is not that same page. Subdomains under `localhost` (`<label>.localhost`)
//! belong to other local services and are refused. Non-browser clients that send no
//! `Origin` are admitted when `Host` matches (or when both `Host` and `Origin` are absent).

use axum::extract::{Request, State};
use axum::http::{header, HeaderName, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use std::fmt;

/// Why a request was turned away.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Refused {
    /// A `Host` other than `127.0.0.1` or `localhost` at the relay's port.
    Host(String),
    /// An `Origin` other than the relay's own page.
    Origin(String),
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refused::Host(host) => write!(
                f,
                "voxl doesn't answer for the host {host:?}: open it at 127.0.0.1 or localhost, at the relay's port"
            ),
            Refused::Origin(origin) => write!(
                f,
                "voxl only takes requests from its own page, not from {origin}"
            ),
        }
    }
}

/// Host names the relay answers for (`<label>.localhost` is never included).
const PAGE_NAMES: [&str; 2] = ["127.0.0.1", "localhost"];

/// Default ports for HTTP/WebSocket origins (RFC 9110 §4.2, RFC 6455 §3).
pub(super) const HTTP_PORT: u16 = 80;
const HTTPS_PORT: u16 = 443;

/// Schemes valid for an origin of the relay's page, each with its default port.
const SCHEMES: [(&str, u16); 4] = [
    ("http", HTTP_PORT),
    ("ws", HTTP_PORT),
    ("https", HTTPS_PORT),
    ("wss", HTTPS_PORT),
];

/// The relay's own page, identified by its listening port on `127.0.0.1` / `localhost`.
#[derive(Clone, Copy, Debug)]
pub struct Page {
    pub port: u16,
}

impl Page {
    fn matches(self, host: &Authority) -> bool {
        PAGE_NAMES.contains(&host.name.as_str()) && host.port.number(HTTP_PORT) == self.port
    }
}

/// A parsed request header as seen by the access rule.
#[derive(Clone, Copy, Debug)]
pub(super) enum Header<'a> {
    Absent,
    Text(&'a str),
    NotText,
}

/// Lowercased authority name (IPv6 brackets stripped, trailing DNS dot stripped) and port.
struct Authority {
    name: String,
    port: Port,
}

/// Authority port: explicitly written or defaulted to the scheme's port (RFC 6454 §4).
#[derive(Clone, Copy)]
enum Port {
    Written(u16),
    TheSchemes,
}

impl Port {
    fn number(self, default: u16) -> u16 {
        match self {
            Port::Written(port) => port,
            Port::TheSchemes => default,
        }
    }
}

/// Decides whether a request with these `Host` and `Origin` headers is admitted.
pub(super) fn admit(page: Page, host: Header<'_>, origin: Header<'_>) -> Result<(), Refused> {
    let host = match host {
        Header::Absent => {
            return match origin {
                Header::Absent => Ok(()),
                Header::Text(o) => Err(Refused::Origin(o.to_string())),
                Header::NotText => Err(Refused::Origin("a value that is not text".into())),
            };
        }
        Header::NotText => return Err(Refused::Host("a value that is not text".into())),
        Header::Text(h) => match parse_authority(h) {
            Some(a) if page.matches(&a) => a,
            Some(_) | None => return Err(Refused::Host(h.to_string())),
        },
    };
    let origin = match origin {
        Header::Absent => return Ok(()),
        Header::NotText => return Err(Refused::Origin("a value that is not text".into())),
        Header::Text(o) => o.trim(),
    };
    match split_origin(&origin.to_ascii_lowercase()) {
        Some((o, default))
            if o.name == host.name && o.port.number(default) == host.port.number(default) =>
        {
            Ok(())
        }
        Some(_) | None => Err(Refused::Origin(origin.to_string())),
    }
}

/// Splits a `Host` authority into its lowercase name and optional port.
fn parse_authority(v: &str) -> Option<Authority> {
    let v = v.trim();
    let (name, port) = match v.strip_prefix('[') {
        Some(rest) => match rest.split_once(']') {
            Some((ip, after)) => (ip, after.strip_prefix(':')),
            None => (rest, None),
        },
        None => match v.rsplit_once(':') {
            Some((n, p)) if !n.contains(':') => (n, Some(p)),
            Some(_) | None => (v, None),
        },
    };
    let port = match port.map(str::parse) {
        None => Port::TheSchemes,
        Some(Ok(port)) => Port::Written(port),
        Some(Err(_)) => return None,
    };
    Some(Authority {
        name: name.trim_end_matches('.').to_ascii_lowercase(),
        port,
    })
}

/// Splits an `Origin` into its authority and scheme default port.
fn split_origin(v: &str) -> Option<(Authority, u16)> {
    let (scheme, rest) = v.split_once("://")?;
    let (_, default) = SCHEMES.iter().find(|(known, _)| *known == scheme)?;
    Some((parse_authority(rest)?, *default))
}

fn header_value(req: &Request, name: HeaderName) -> Header<'_> {
    match req.headers().get(name) {
        None => Header::Absent,
        Some(v) => v.to_str().map_or(Header::NotText, Header::Text),
    }
}

/// Axum middleware enforcing `Host` and `Origin` access control before any route runs.
pub async fn check(State(page): State<Page>, req: Request, next: Next) -> Response {
    let host = match (header_value(&req, header::HOST), req.uri().authority()) {
        (Header::Absent, Some(a)) => Header::Text(a.as_str()),
        (host @ Header::Absent, None) => host,
        (host @ (Header::Text(_) | Header::NotText), Some(_) | None) => host,
    };
    if let Err(why) = admit(page, host, header_value(&req, header::ORIGIN)) {
        log::warn!("refused {} {}: {why}", req.method(), req.uri().path());
        return (StatusCode::FORBIDDEN, why.to_string()).into_response();
    }
    next.run(req).await
}
