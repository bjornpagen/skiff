//! `skiff open`: validates an `http://` or `https://` URL using [`crate::protocol::Url::parse`]
//! (normalizing its scheme to lowercase) and sends `Opening::Open(OpenTarget)` to the daemon so
//! the seated viewer opens it in its system browser (`External`) or native in-app web surface
//! (`Surface::Show` / `Surface::Dismiss`).

use crate::protocol::{OpenTarget, Opening, SurfaceAction};
use std::ffi::OsStr;
use std::path::Path;

/// A validated web URL wrapping [`crate::protocol::Url`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Url(crate::protocol::Url);

/// Why `skiff open` refuses a URL argument.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    Scheme(String),
    Invalid,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::Scheme(s) => write!(f, "a {s}: URL: only http and https URLs are opened"),
            Refused::Invalid => write!(
                f,
                "not a valid URL: an http or https URL must be printable ASCII with a valid host"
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

impl Url {
    /// Parses `bytes` as an `http://` or `https://` URL (case-insensitive scheme,
    /// normalized to lowercase and validated strictly by [`crate::protocol::Url::parse`]).
    pub fn parse(bytes: &[u8]) -> Result<Url, Refused> {
        let text = std::str::from_utf8(bytes).map_err(|_| Refused::Invalid)?;
        let (scheme, rest) = split_scheme(text).ok_or(Refused::Invalid)?;
        if !WEB.iter().any(|w| w.eq_ignore_ascii_case(scheme)) {
            return Err(Refused::Scheme(scheme.into()));
        }
        let normalized = format!("{}:{rest}", scheme.to_ascii_lowercase());
        let proto = crate::protocol::Url::parse(normalized).map_err(|_| Refused::Invalid)?;
        Ok(Url(proto))
    }

    /// Consumes this validated CLI URL into [`crate::protocol::Url`].
    pub fn into_protocol(self) -> crate::protocol::Url {
        self.0
    }
}

impl std::fmt::Display for Url {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the URL {}", self.0.as_str())
    }
}

/// CLI open invocation mode parsed by `skiff open`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target<'a> {
    External(&'a OsStr),
    SurfaceShow(&'a OsStr),
    SurfaceDismiss,
}

/// Validates a CLI [`Target`] into a protocol [`OpenTarget`].
pub fn build_target(target: Target<'_>) -> Result<OpenTarget, (String, Refused)> {
    use std::os::unix::ffi::OsStrExt;
    match target {
        Target::External(arg) => Url::parse(arg.as_bytes())
            .map(|u| OpenTarget::External(u.into_protocol()))
            .map_err(|why| (arg.to_string_lossy().into_owned(), why)),
        Target::SurfaceShow(arg) => Url::parse(arg.as_bytes())
            .map(|u| OpenTarget::Surface(SurfaceAction::Show(u.into_protocol())))
            .map_err(|why| (arg.to_string_lossy().into_owned(), why)),
        Target::SurfaceDismiss => Ok(OpenTarget::Surface(SurfaceAction::Dismiss)),
    }
}

/// Runs `skiff open` against `$RUNTIME/control`: exits 0 if delivered to the seated
/// viewer, 1 if nobody is attached or daemon unreachable, 2 if the URL is refused.
pub fn run(target: Target<'_>, control: &Path) -> ! {
    let open_target = match build_target(target) {
        Ok(t) => t,
        Err((arg, why)) => {
            eprintln!("skiff open: {arg}: {why}");
            std::process::exit(2)
        }
    };
    crate::session::query::run(Opening::Open(open_target), control)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xorshift::Xorshift;

    #[test]
    fn only_a_web_url_is_accepted_and_scheme_normalizes_for_protocol() {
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
            let url = format!("{s}:{slashes}{h}{p}");
            let web = WEB.iter().any(|w| w.eq_ignore_ascii_case(s));
            let clean = !url.chars().any(|c| c.is_whitespace() || c.is_control());
            let want_ok = web && slashes == "//" && !h.is_empty() && clean;
            let got = Url::parse(url.as_bytes());
            match (web, want_ok) {
                (true, true) => {
                    let proto = got.expect(&url).into_protocol();
                    assert!(
                        proto.as_str().starts_with("http://")
                            || proto.as_str().starts_with("https://")
                    );
                }
                (true, false) => assert_eq!(got, Err(Refused::Invalid), "{url}"),
                (false, _) => assert_eq!(got, Err(Refused::Scheme(s.into())), "{url}"),
            }
        }
        assert_eq!(Url::parse(b"https://h/\xff"), Err(Refused::Invalid));
        assert_eq!(
            Url::parse(b"https://example.com/%ZZ"),
            Err(Refused::Invalid)
        );
        assert_eq!(Url::parse(b"http://:8080/path"), Err(Refused::Invalid));
        assert_eq!(
            Url::parse(b"http://example.com:65536/path"),
            Err(Refused::Invalid)
        );
    }

    #[test]
    fn build_target_maps_external_surface_show_and_dismiss() {
        assert_eq!(
            build_target(Target::External(OsStr::new("HTTPS://example.com/a"))),
            Ok(OpenTarget::External(
                crate::protocol::Url::parse("https://example.com/a").unwrap()
            ))
        );
        assert_eq!(
            build_target(Target::SurfaceShow(OsStr::new("http://localhost:3000"))),
            Ok(OpenTarget::Surface(SurfaceAction::Show(
                crate::protocol::Url::parse("http://localhost:3000").unwrap()
            )))
        );
        assert_eq!(
            build_target(Target::SurfaceDismiss),
            Ok(OpenTarget::Surface(SurfaceAction::Dismiss))
        );
        assert!(build_target(Target::SurfaceShow(OsStr::new("ftp://example.com"))).is_err());
    }
}
