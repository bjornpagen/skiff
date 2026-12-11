//! Strict `http://` / `https://` URL boundary validator.

use super::{ProtocolError, Url};
use std::net::Ipv6Addr;

fn is_reg_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"-._~%!$&'()*+,;=".contains(&b)
}

/// Validates a wire `Url`: 1..=8192 bytes of printable ASCII (`0x21..=0x7E`), lowercase
/// `http://` or `https://` scheme, valid `%XX` hex escapes, valid non-empty host (IPv6
/// `[...]` or reg-name), and valid optional `:port` (`0..=65535`).
pub(crate) fn validate_http_url(s: &str) -> Result<(), ProtocolError> {
    if s.is_empty() || s.len() > Url::MAX_LEN {
        return Err(ProtocolError::InvalidLength("url.raw"));
    }
    if !s.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(ProtocolError::UrlInvalid);
    }
    let rest = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"))
        .ok_or(ProtocolError::UrlScheme)?;
    let bytes = rest.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'%'
            && !bytes
                .get(i + 1..i + 3)
                .is_some_and(|h| h[0].is_ascii_hexdigit() && h[1].is_ascii_hexdigit())
        {
            return Err(ProtocolError::UrlInvalid);
        }
    }
    let authority = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
    let hostport = match authority.rsplit_once('@') {
        Some((userinfo, hp)) if !userinfo.contains('@') => hp,
        Some(_) => return Err(ProtocolError::UrlInvalid),
        None => authority,
    };
    if hostport.is_empty() {
        return Err(ProtocolError::UrlWithoutHost);
    }
    let port = if let Some(after_open) = hostport.strip_prefix('[') {
        let (addr, after_close) = after_open
            .split_once(']')
            .ok_or(ProtocolError::UrlInvalid)?;
        let ipv6 = match addr.split_once("%25") {
            Some((ip, zone)) if !zone.is_empty() => ip,
            Some(_) => return Err(ProtocolError::UrlInvalid),
            None => addr,
        };
        if ipv6.parse::<Ipv6Addr>().is_err() {
            return Err(ProtocolError::UrlInvalid);
        }
        match after_close {
            "" => None,
            p => Some(p.strip_prefix(':').ok_or(ProtocolError::UrlInvalid)?),
        }
    } else {
        let (host, port) = hostport
            .split_once(':')
            .map_or((hostport, None), |(h, p)| (h, Some(p)));
        if host.is_empty() {
            return Err(ProtocolError::UrlWithoutHost);
        }
        if !host.bytes().all(is_reg_name_byte) {
            return Err(ProtocolError::UrlInvalid);
        }
        port
    };
    if port.is_some_and(|p| {
        !p.is_empty() && (!p.bytes().all(|b| b.is_ascii_digit()) || p.parse::<u16>().is_err())
    }) {
        return Err(ProtocolError::UrlInvalid);
    }
    Ok(())
}
