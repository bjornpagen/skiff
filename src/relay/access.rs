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
                "skiff doesn't answer for the host {host:?}: open it at 127.0.0.1 or localhost, at the relay's port"
            ),
            Refused::Origin(origin) => write!(
                f,
                "skiff only takes requests from its own page, not from {origin}"
            ),
        }
    }
}

/// Host names the relay answers for (`<label>.localhost` is never included).
const PAGE_NAMES: [&str; 2] = ["127.0.0.1", "localhost"];

/// Default port for plaintext HTTP/WebSocket origins (RFC 9110 §4.2, RFC 6455 §3).
pub(super) const HTTP_PORT: u16 = 80;

/// Schemes valid for an origin of this plaintext loopback HTTP relay.
/// `https` and `wss` are intentionally refused so TLS origins cannot target the plaintext relay.
const SCHEMES: [(&str, u16); 2] = [("http", HTTP_PORT), ("ws", HTTP_PORT)];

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
    Duplicate,
}

/// Lowercased authority name (at most one trailing DNS dot stripped) and port.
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
                Header::Duplicate => Err(Refused::Origin("duplicate Origin header".into())),
            };
        }
        Header::NotText => return Err(Refused::Host("a value that is not text".into())),
        Header::Duplicate => return Err(Refused::Host("duplicate Host header".into())),
        Header::Text(h) => match parse_authority(h) {
            Some(a) if page.matches(&a) => a,
            Some(_) | None => return Err(Refused::Host(h.to_string())),
        },
    };
    let origin = match origin {
        Header::Absent => return Ok(()),
        Header::NotText => return Err(Refused::Origin("a value that is not text".into())),
        Header::Duplicate => return Err(Refused::Origin("duplicate Origin header".into())),
        Header::Text(o) => o.trim(),
    };
    match split_origin(&origin.to_ascii_lowercase()) {
        Some((o, default)) if o.name == host.name && o.port.number(default) == page.port => Ok(()),
        Some(_) | None => Err(Refused::Origin(origin.to_string())),
    }
}

/// Splits a `Host` authority into its lowercase name and optional port.
///
/// Enforces strict IPv6 `[...]` framing (rejecting unclosed brackets, trailing junk, or
/// non-IPv6 bracketed names) and strips at most one trailing DNS root dot.
fn parse_authority(v: &str) -> Option<Authority> {
    let v = v.trim();
    let (name, port) = match v.strip_prefix('[') {
        Some(rest) => {
            let (ip, after) = rest.split_once(']')?;
            ip.parse::<std::net::Ipv6Addr>().ok()?;
            let port = match after {
                "" => None,
                s => Some(s.strip_prefix(':')?),
            };
            (ip, port)
        }
        None => {
            if v.contains(']') {
                return None;
            }
            match v.rsplit_once(':') {
                Some((n, p)) if !n.contains(':') => (n, Some(p)),
                Some(_) | None => (v, None),
            }
        }
    };
    let port = match port.map(str::parse) {
        None => Port::TheSchemes,
        Some(Ok(port)) => Port::Written(port),
        Some(Err(_)) => return None,
    };
    let name = name.strip_suffix('.').unwrap_or(name).to_ascii_lowercase();
    Some(Authority { name, port })
}

/// Splits an `Origin` into its authority and scheme default port.
fn split_origin(v: &str) -> Option<(Authority, u16)> {
    let (scheme, rest) = v.split_once("://")?;
    let (_, default) = SCHEMES.iter().find(|(known, _)| *known == scheme)?;
    Some((parse_authority(rest)?, *default))
}

fn header_value(req: &Request, name: HeaderName) -> Header<'_> {
    let mut values = req.headers().get_all(name).iter();
    let Some(first) = values.next() else {
        return Header::Absent;
    };
    if values.next().is_some() {
        return Header::Duplicate;
    }
    first.to_str().map_or(Header::NotText, Header::Text)
}

/// Axum middleware enforcing `Host` and `Origin` access control before any route runs.
pub async fn check(State(page): State<Page>, req: Request, next: Next) -> Response {
    let host = match (header_value(&req, header::HOST), req.uri().authority()) {
        (Header::Absent, Some(a)) => Header::Text(a.as_str()),
        (host @ Header::Absent, None) => host,
        (host @ (Header::Text(_) | Header::NotText | Header::Duplicate), Some(_) | None) => host,
    };
    if let Err(why) = admit(page, host, header_value(&req, header::ORIGIN)) {
        log::warn!("refused {} {}: {why}", req.method(), req.uri().path());
        return (StatusCode::FORBIDDEN, why.to_string()).into_response();
    }
    next.run(req).await
}
