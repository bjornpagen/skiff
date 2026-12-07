//! `voxl open <link>`: something on the desktop opens a web link (xdg-open, a terminal's
//! link, an agent), and the desktop's handler hands it to the viewers. What it is asked to
//! open is parsed once, here, into a [`Link`]: `http` or `https`, a host, and no blank or
//! control character. The daemon is handed the link on its control socket (`Query::Open`),
//! parses it again there, the socket being its own boundary, and sends it to every viewer as
//! the `open` message, which carries the link and nothing else. A viewer opens it with its
//! own browser.

/// A link a viewer opens with its own browser: `http://` or `https://`, a host, and no
/// blank or control character, as it was given. Only [`Link::parse`] makes one.
#[derive(Clone, Debug, PartialEq)]
pub struct Link(String);

/// Why `voxl open` opens nothing.
#[derive(Debug, PartialEq)]
pub enum Refused {
    /// A link of a scheme no viewer is handed: the scheme.
    Scheme(String),
    /// Not an http or https link: no scheme, no host, not text, or a blank or a control
    /// character in it.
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

/// The schemes a viewer is handed a link of.
const WEB: [&str; 2] = ["http", "https"];

/// The scheme `arg` begins with and what follows its colon, if it begins with one (RFC
/// 3986 §3.1: a letter, then letters, digits, `+`, `-` and `.`).
fn scheme(arg: &[u8]) -> Option<(&str, &[u8])> {
    let colon = arg.iter().position(|&b| b == b':')?;
    let (scheme, rest) = (&arg[..colon], &arg[colon + 1..]);
    let (first, more) = scheme.split_first()?;
    let ok = first.is_ascii_alphabetic()
        && more
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(b));
    match ok {
        // ASCII, so text.
        true => Some((std::str::from_utf8(scheme).ok()?, rest)),
        false => None,
    }
}

/// A URL's authority, after its scheme's colon: `//`, then everything up to the path, the
/// query or the fragment.
fn authority(rest: &[u8]) -> Option<&[u8]> {
    let rest = rest.strip_prefix(b"//")?;
    let end = rest
        .iter()
        .position(|b| b"/?#".contains(b))
        .unwrap_or(rest.len());
    Some(&rest[..end])
}

impl Link {
    /// The link `bytes` are: an http or https scheme in any case, `//` and a host, and no
    /// blank or control character. Anything else is refused.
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
}

impl std::fmt::Display for Link {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the link {}", self.0)
    }
}

#[cfg(target_os = "linux")]
/// Runs `voxl open <link>` against the daemon's control socket `control`: it exits 0 once a
/// viewer was handed it, 1 when none is attached or the daemon cannot be reached, and 2 when
/// the link is refused, saying why on stderr.
pub fn run(arg: &std::ffi::OsStr, control: &std::path::Path) -> ! {
    use std::os::unix::ffi::OsStrExt;
    match Link::parse(arg.as_bytes()) {
        Ok(link) => crate::session::query::run(crate::session::query::Query::Open(link), control),
        Err(why) => {
            eprintln!("voxl open: {}: {why}", arg.to_string_lossy());
            std::process::exit(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xorshift::Xorshift;

    /// A link is opened exactly when its scheme is http or https in any case, `//` and a
    /// host follow it, and it holds no blank or control character, and is kept as it was
    /// given; any other scheme is refused by its name, and what has no scheme (a path) is no
    /// link. Over generated links: schemes of the web and others, hosts and none, paths with
    /// and without blanks, and paths alone.
    #[test]
    fn only_a_web_link_is_a_link() {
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
        let paths = ["", "/", "/a b", "/a?q=1#f", "?x", "/\t", "/é"];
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
            assert_eq!(Link::parse(link.as_bytes()), want, "{link}");
            let path = format!("{h}{p}");
            if !path.contains(':') {
                assert_eq!(Link::parse(path.as_bytes()), Err(Refused::NoLink), "{path}");
            }
        }
        assert_eq!(Link::parse(b"https://h/\xff"), Err(Refused::NoLink));
    }
}
