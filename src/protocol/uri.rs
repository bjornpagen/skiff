//! RFC 3986 (+ RFC 6874 IPv6 zone identifier) URI parser matching `protovalidate` `string.uri`.

use std::net::Ipv6Addr;

/// Parses an RFC 3986 URI and, on success, returns the `host` slice if an authority was present.
pub(crate) fn parse_rfc3986_uri(s: &str) -> Option<Option<&str>> {
    if !s.is_ascii() {
        return None;
    }
    let mut p = Parser {
        b: s.as_bytes(),
        i: 0,
        pct_encoded_found: false,
        host: None,
    };
    if p.uri() {
        Some(p.host.map(|(a, b)| &s[a..b]))
    } else {
        None
    }
}

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
    pct_encoded_found: bool,
    host: Option<(usize, usize)>,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn take(&mut self, c: u8) -> bool {
        if self.peek() == Some(c) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn alpha(&mut self) -> bool {
        if self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn digit(&mut self) -> bool {
        if self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn hexdig(&mut self) -> bool {
        if self.peek().is_some_and(|c| c.is_ascii_hexdigit()) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn unreserved(&mut self) -> bool {
        if self
            .peek()
            .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.' | b'_' | b'~'))
        {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn sub_delims(&mut self) -> bool {
        if self.peek().is_some_and(|c| {
            matches!(
                c,
                b'!' | b'$' | b'&' | b'\'' | b'(' | b')' | b'*' | b'+' | b',' | b';' | b'='
            )
        }) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn pct_encoded(&mut self) -> bool {
        let start = self.i;
        if self.take(b'%') && self.hexdig() && self.hexdig() {
            self.pct_encoded_found = true;
            return true;
        }
        self.i = start;
        false
    }

    fn pchar(&mut self) -> bool {
        self.unreserved()
            || self.pct_encoded()
            || self.sub_delims()
            || self.take(b':')
            || self.take(b'@')
    }

    fn uri(&mut self) -> bool {
        let start = self.i;
        if !(self.scheme() && self.take(b':') && self.hier_part()) {
            self.i = start;
            return false;
        }
        if self.take(b'?') && !self.query() {
            return false;
        }
        if self.take(b'#') && !self.fragment() {
            return false;
        }
        self.i == self.b.len()
    }

    fn scheme(&mut self) -> bool {
        let start = self.i;
        if self.alpha() {
            while self.alpha()
                || self.digit()
                || self.take(b'+')
                || self.take(b'-')
                || self.take(b'.')
            {}
            if self.peek() == Some(b':') {
                return true;
            }
        }
        self.i = start;
        false
    }

    fn hier_part(&mut self) -> bool {
        let start = self.i;
        if self.take(b'/') && self.take(b'/') && self.authority() && self.path_abempty() {
            return true;
        }
        self.i = start;
        self.host = None;
        self.path_absolute() || self.path_rootless() || self.path_empty()
    }

    fn is_authority_end(&self) -> bool {
        matches!(self.peek(), None | Some(b'/' | b'?' | b'#'))
    }

    fn authority(&mut self) -> bool {
        let start = self.i;
        if self.userinfo() && !self.take(b'@') {
            self.i = start;
            return false;
        }
        if !self.host() {
            self.i = start;
            return false;
        }
        if self.take(b':') && !self.port() {
            self.i = start;
            self.host = None;
            return false;
        }
        if !self.is_authority_end() {
            self.i = start;
            self.host = None;
            return false;
        }
        true
    }

    fn userinfo(&mut self) -> bool {
        let start = self.i;
        loop {
            if self.unreserved() || self.pct_encoded() || self.sub_delims() || self.take(b':') {
                continue;
            }
            if self.peek() == Some(b'@') {
                return true;
            }
            self.i = start;
            return false;
        }
    }

    fn host(&mut self) -> bool {
        let start = self.i;
        self.pct_encoded_found = false;
        let ok = if self.peek() == Some(b'[') {
            self.ip_literal()
        } else {
            self.reg_name()
        };
        if !ok {
            return false;
        }
        if self.pct_encoded_found && !valid_pct_utf8(&self.b[start..self.i]) {
            self.i = start;
            return false;
        }
        self.host = Some((start, self.i));
        true
    }

    fn port(&mut self) -> bool {
        let start = self.i;
        while self.digit() {}
        if self.is_authority_end() {
            true
        } else {
            self.i = start;
            false
        }
    }

    fn ip_literal(&mut self) -> bool {
        let start = self.i;
        if self.take(b'[') {
            let j = self.i;
            if self.ipv6_address() && self.take(b']') {
                return true;
            }
            self.i = j;
            if self.ipv6_addrz() && self.take(b']') {
                return true;
            }
            self.i = j;
            if self.ipv_future() && self.take(b']') {
                return true;
            }
        }
        self.i = start;
        false
    }

    fn ipv6_address(&mut self) -> bool {
        let start = self.i;
        while self.hexdig() || self.take(b':') || self.take(b'.') {}
        if let Ok(slice) = std::str::from_utf8(&self.b[start..self.i]) {
            if slice.parse::<Ipv6Addr>().is_ok() {
                return true;
            }
        }
        self.i = start;
        false
    }

    fn ipv6_addrz(&mut self) -> bool {
        let start = self.i;
        if self.ipv6_address()
            && self.take(b'%')
            && self.take(b'2')
            && self.take(b'5')
            && self.zone_id()
        {
            return true;
        }
        self.i = start;
        false
    }

    fn zone_id(&mut self) -> bool {
        let start = self.i;
        while self.unreserved() || self.pct_encoded() {}
        if self.i > start {
            true
        } else {
            self.i = start;
            false
        }
    }

    fn ipv_future(&mut self) -> bool {
        let start = self.i;
        if self.take(b'v') && self.hexdig() {
            while self.hexdig() {}
            if self.take(b'.') {
                let mut count = 0usize;
                while self.unreserved() || self.sub_delims() || self.take(b':') {
                    count += 1;
                }
                if count >= 1 {
                    return true;
                }
            }
        }
        self.i = start;
        false
    }

    fn reg_name(&mut self) -> bool {
        let start = self.i;
        loop {
            if self.unreserved() || self.pct_encoded() || self.sub_delims() {
                continue;
            }
            if self.peek() == Some(b':') || self.is_authority_end() {
                return true;
            }
            self.i = start;
            return false;
        }
    }

    fn is_path_end(&self) -> bool {
        matches!(self.peek(), None | Some(b'?' | b'#'))
    }

    fn path_abempty(&mut self) -> bool {
        let start = self.i;
        while self.take(b'/') {
            self.segment();
        }
        if self.is_path_end() {
            true
        } else {
            self.i = start;
            false
        }
    }

    fn path_absolute(&mut self) -> bool {
        let start = self.i;
        if self.take(b'/') {
            if self.segment_nz() {
                while self.take(b'/') {
                    self.segment();
                }
            }
            if self.is_path_end() {
                return true;
            }
        }
        self.i = start;
        false
    }

    fn path_rootless(&mut self) -> bool {
        let start = self.i;
        if self.segment_nz() {
            while self.take(b'/') {
                self.segment();
            }
            if self.is_path_end() {
                return true;
            }
        }
        self.i = start;
        false
    }

    fn path_empty(&self) -> bool {
        self.is_path_end()
    }

    fn segment(&mut self) {
        while self.pchar() {}
    }

    fn segment_nz(&mut self) -> bool {
        let start = self.i;
        if self.pchar() {
            while self.pchar() {}
            true
        } else {
            self.i = start;
            false
        }
    }

    fn query(&mut self) -> bool {
        let start = self.i;
        loop {
            if self.pchar() || self.take(b'/') || self.take(b'?') {
                continue;
            }
            if matches!(self.peek(), None | Some(b'#')) {
                return true;
            }
            self.i = start;
            return false;
        }
    }

    fn fragment(&mut self) -> bool {
        let start = self.i;
        loop {
            if self.pchar() || self.take(b'/') || self.take(b'?') {
                continue;
            }
            if self.i == self.b.len() {
                return true;
            }
            self.i = start;
            return false;
        }
    }
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn valid_pct_utf8(raw: &[u8]) -> bool {
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%' {
            if i + 2 >= raw.len() {
                return false;
            }
            let (Some(hi), Some(lo)) = (hex_val(raw[i + 1]), hex_val(raw[i + 2])) else {
                return false;
            };
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(raw[i]);
            i += 1;
        }
    }
    std::str::from_utf8(&out).is_ok()
}
