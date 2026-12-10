//! `skiff open <link>`: validates an `http://` or `https://` web link using
//! [`crate::protocol::Link::parse`] (normalizing its scheme to lowercase) and sends
//! `Opening::Open` to the daemon so the seated viewer opens it in its system browser.

/// A validated web link wrapping [`crate::protocol::Link`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link(crate::protocol::Link);

/// Why `skiff open` refuses an argument.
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
                "not a link: an http or https link has a valid RFC 3986 URI with a host"
            ),
        }
    }
}

const WEB: [&str; 2] = ["http", "https"];

fn split_scheme(text: &str) -> Option<(&str, &str)> {
    let (scheme, rest) = text.split_once(':')?;
    let mut bytes = scheme.bytes();
    let first = bytes.next()?;
    let ok = first.is_ascii_alphabetic()
        && bytes.all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b));
    ok.then_some((scheme, rest))
}

impl Link {
    /// Parses `bytes` as an `http://` or `https://` RFC 3986 link (case-insensitive scheme,
    /// normalized to lowercase and validated strictly by [`crate::protocol::Link::parse`]).
    pub fn parse(bytes: &[u8]) -> Result<Link, Refused> {
        let text = std::str::from_utf8(bytes).map_err(|_| Refused::NoLink)?;
        let (scheme, rest) = split_scheme(text).ok_or(Refused::NoLink)?;
        if !WEB.iter().any(|w| w.eq_ignore_ascii_case(scheme)) {
            return Err(Refused::Scheme(scheme.into()));
        }
        let normalized = format!("{}:{rest}", scheme.to_ascii_lowercase());
        let proto = crate::protocol::Link::parse(normalized).map_err(|_| Refused::NoLink)?;
        Ok(Link(proto))
    }

    /// Consumes this validated CLI link into [`crate::protocol::Link`].
    pub fn into_protocol(self) -> crate::protocol::Link {
        self.0
    }
}

impl std::fmt::Display for Link {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the link {}", self.0.as_str())
    }
}

/// Runs `skiff open <link>` against `$RUNTIME/control`: exits 0 if delivered to the seated
/// viewer, 1 if nobody is attached or daemon unreachable, 2 if link is refused.
pub fn run(arg: &std::ffi::OsStr, control: &std::path::Path) -> ! {
    use std::os::unix::ffi::OsStrExt;
    let parsed = match Link::parse(arg.as_bytes()) {
        Ok(link) => link,
        Err(why) => {
            eprintln!("skiff open: {}: {why}", arg.to_string_lossy());
            std::process::exit(2)
        }
    };
    crate::session::query::run(
        crate::protocol::Opening::Open(parsed.into_protocol()),
        control,
    )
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
            let want_ok = web && slashes == "//" && !h.is_empty() && clean;
            let got = Link::parse(link.as_bytes());
            match (web, want_ok) {
                (true, true) => {
                    let proto = got.expect(&link).into_protocol();
                    assert!(
                        proto.as_str().starts_with("http://")
                            || proto.as_str().starts_with("https://")
                    );
                }
                (true, false) => assert_eq!(got, Err(Refused::NoLink), "{link}"),
                (false, _) => assert_eq!(got, Err(Refused::Scheme(s.into())), "{link}"),
            }
        }
        assert_eq!(Link::parse(b"https://h/\xff"), Err(Refused::NoLink));
        // RFC 3986 validation reused from protocol::Link catches bad percent-encoding & port-only hosts.
        assert_eq!(
            Link::parse(b"https://example.com/%ZZ"),
            Err(Refused::NoLink)
        );
        assert_eq!(Link::parse(b"http://:8080/path"), Err(Refused::NoLink));
    }
}
