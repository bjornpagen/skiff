//! `voxl open <link>`: validates an `http://` or `https://` web link, normalizes its
//! scheme to lowercase for [`crate::protocol::Link`], and sends `Opening::Open` to the
//! daemon so the seated viewer opens it in its system browser.

/// A validated web link (`http://` or `https://`, non-empty host, no whitespace/controls).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link(String);

/// Why `voxl open` refuses an argument.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    Scheme(String),
    NoLink,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::Scheme(s) => write!(f, "a {s}: link: only http and https links are opened"),
            Refused::NoLink => write!(
                f,
                "not a link: an http or https link has a host, and no blank or control character"
            ),
        }
    }
}

const WEB: [&str; 2] = ["http", "https"];

fn scheme(arg: &[u8]) -> Option<(&str, &[u8])> {
    let colon = arg.iter().position(|&b| b == b':')?;
    let (scheme, rest) = (&arg[..colon], &arg[colon + 1..]);
    let (first, more) = scheme.split_first()?;
    let ok = first.is_ascii_alphabetic()
        && more
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(b));
    match ok {
        true => Some((std::str::from_utf8(scheme).ok()?, rest)),
        false => None,
    }
}

fn authority(rest: &[u8]) -> Option<&[u8]> {
    let rest = rest.strip_prefix(b"//")?;
    let end = rest
        .iter()
        .position(|b| b"/?#".contains(b))
        .unwrap_or(rest.len());
    Some(&rest[..end])
}

impl Link {
    /// Parses `bytes` as an `http://` or `https://` link (case-insensitive scheme, non-empty
    /// authority, valid UTF-8, no whitespace or control characters).
    pub fn parse(bytes: &[u8]) -> Result<Link, Refused> {
        let (s, rest) = scheme(bytes).ok_or(Refused::NoLink)?;
        if !WEB.iter().any(|w| w.eq_ignore_ascii_case(s)) {
            return Err(Refused::Scheme(s.into()));
        }
        let text = std::str::from_utf8(bytes).map_err(|_| Refused::NoLink)?;
        let clean = !text.chars().any(|c| c.is_whitespace() || c.is_control());
        match authority(rest) {
            Some(host) if clean && !host.is_empty() => Ok(Link(text.into())),
            Some(_) | None => Err(Refused::NoLink),
        }
    }

    pub fn text(&self) -> &str {
        &self.0
    }

    /// Normalizes the scheme to lowercase and converts into a strict [`crate::protocol::Link`].
    pub fn to_protocol(&self) -> Result<crate::protocol::Link, crate::protocol::ProtocolError> {
        let (s, rest) = self
            .0
            .split_once(':')
            .expect("parsed Link always contains ':'");
        let normalized = format!("{}:{rest}", s.to_ascii_lowercase());
        crate::protocol::Link::parse(normalized)
    }
}

impl std::fmt::Display for Link {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the link {}", self.0)
    }
}

#[cfg(target_os = "linux")]
/// Runs `voxl open <link>` against `$RUNTIME/control`: exits 0 if delivered to the seated
/// viewer, 1 if nobody is attached or daemon unreachable, 2 if link is refused.
pub fn run(arg: &std::ffi::OsStr, control: &std::path::Path) -> ! {
    use std::os::unix::ffi::OsStrExt;
    let parsed = match Link::parse(arg.as_bytes()) {
        Ok(link) => link,
        Err(why) => {
            eprintln!("voxl open: {}: {why}", arg.to_string_lossy());
            std::process::exit(2)
        }
    };
    let proto_link = match parsed.to_protocol() {
        Ok(link) => link,
        Err(why) => {
            eprintln!("voxl open: {}: {why}", arg.to_string_lossy());
            std::process::exit(2)
        }
    };
    crate::session::query::run(crate::protocol::Opening::Open(proto_link), control)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xorshift::Xorshift;

    #[test]
    fn only_a_web_link_is_a_link_and_scheme_normalizes_for_protocol() {
        let mut rng = Xorshift::new(0x6a09_e667_f3bc_c908);
        let schemes = [
            "http",
            "HTTPS",
            "Https",
            "ftp",
            "mailto",
            "javascript",
            "x-y+z.1",
            "data",
            "file",
        ];
        let hosts = ["example.com", "", "127.0.0.1:8080", "[::1]", "u@h"];
        let paths = ["", "/", "/a b", "/a?q=1#f", "?x", "/\t"];
        for _ in 0..10_000 {
            let s = schemes[rng.below(schemes.len() as u64) as usize];
            let h = hosts[rng.below(hosts.len() as u64) as usize];
            let p = paths[rng.below(paths.len() as u64) as usize];
            let slashes = match rng.below(4) {
                0 => "",
                1.. => "//",
            };
            let link = format!("{s}:{slashes}{h}{p}");
            let web = WEB.iter().any(|w| w.eq_ignore_ascii_case(s));
            let clean = !link.chars().any(|c| c.is_whitespace() || c.is_control());
            let want = match (web, slashes == "//" && !h.is_empty() && clean) {
                (true, true) => Ok(Link(link.clone())),
                (true, false) => Err(Refused::NoLink),
                (false, _) => Err(Refused::Scheme(s.into())),
            };
            let got = Link::parse(link.as_bytes());
            assert_eq!(got, want, "{link}");
            if let Ok(ok) = got {
                let proto = ok.to_protocol().unwrap();
                assert!(
                    proto.as_str().starts_with("http://") || proto.as_str().starts_with("https://")
                );
            }
        }
        assert_eq!(Link::parse(b"https://h/\xff"), Err(Refused::NoLink));
    }
}
