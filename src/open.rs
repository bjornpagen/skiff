//! `skiff open`: validates an `http://` or `https://` URL using [`crate::protocol::Url::parse`]
//! (normalizing its scheme to lowercase) and sends `Opening::Open(OpenTarget)` to the daemon so
//! the seated viewer opens it in its system browser (`External`) or native in-app web surface
//! (`Surface::Show` / `Surface::Dismiss`).

use crate::protocol::{OpenTarget, Opening, SurfaceAction, SurfaceShow};
use std::ffi::OsStr;
use std::num::NonZeroU64;
use std::path::Path;

/// A validated web URL wrapping [`crate::protocol::Url`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Url(crate::protocol::Url);

/// Why `skiff open` refuses a URL argument.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    #[error("a {0}: URL: only http and https URLs are opened")]
    Scheme(String),
    #[error("{INVALID_URL}")]
    Invalid,
    #[error("{INVALID_URL}")]
    Encoding(#[from] std::str::Utf8Error),
    #[error("{INVALID_URL}")]
    Protocol(#[from] crate::protocol::ProtocolError),
}

const INVALID_URL: &str =
    "not a valid URL: an http or https URL must be printable ASCII with a valid host";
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
        let text = std::str::from_utf8(bytes)?;
        let (scheme, rest) = split_scheme(text).ok_or(Refused::Invalid)?;
        if !WEB.iter().any(|w| w.eq_ignore_ascii_case(scheme)) {
            return Err(Refused::Scheme(scheme.into()));
        }
        let normalized = format!("{}:{rest}", scheme.to_ascii_lowercase());
        let proto = crate::protocol::Url::parse(normalized)?;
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

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum WindowError {
    #[error("signed window ID")]
    Signed,
    #[error("{0}")]
    Number(#[from] std::num::ParseIntError),
}

/// The CLI rejects an explicit sign even when the integer parser accepts it.
pub fn parse_window_id(raw: &str) -> Result<NonZeroU64, WindowError> {
    let trimmed = raw.trim();
    let (digits, radix) = match trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        Some(hex) => (hex, 16),
        None => (trimmed, 10),
    };
    if digits.starts_with(['+', '-']) {
        return Err(WindowError::Signed);
    }
    Ok(NonZeroU64::from_str_radix(digits, radix)?)
}

/// Resolves the caller's native window ID from an explicit `--window` value or, when absent,
/// silently falls back to parsing `env_window_id` (e.g. `WINDOWID`).
pub fn resolve_surface_window(
    explicit: Option<NonZeroU64>,
    env_window_id: Option<&str>,
) -> Option<NonZeroU64> {
    explicit.or_else(|| env_window_id.and_then(|id| parse_window_id(id).ok()))
}

/// CLI open invocation mode parsed by `skiff open`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target<'a> {
    External(&'a OsStr),
    SurfaceShow {
        url: &'a OsStr,
        window: Option<NonZeroU64>,
    },
    SurfaceDismiss,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("{argument}: {reason}")]
pub struct TargetError {
    argument: String,
    #[source]
    reason: Refused,
}

/// Validates a CLI [`Target`] into a protocol [`OpenTarget`].
pub fn build_target(target: Target<'_>) -> Result<OpenTarget, TargetError> {
    use std::os::unix::ffi::OsStrExt;
    match target {
        Target::External(arg) => Url::parse(arg.as_bytes())
            .map(|u| OpenTarget::External(u.into_protocol()))
            .map_err(|reason| TargetError {
                argument: arg.to_string_lossy().into_owned(),
                reason,
            }),
        Target::SurfaceShow { url, window } => Url::parse(url.as_bytes())
            .map(|u| {
                let show = SurfaceShow::new(u.into_protocol(), window, None)
                    .expect("SurfaceShow with no origin is always valid");
                OpenTarget::Surface(SurfaceAction::Show(show))
            })
            .map_err(|reason| TargetError {
                argument: url.to_string_lossy().into_owned(),
                reason,
            }),
        Target::SurfaceDismiss => Ok(OpenTarget::Surface(SurfaceAction::Dismiss)),
    }
}

/// Runs `skiff open` against `$RUNTIME/control`: exits 0 if delivered to the seated
/// viewer, 1 if nobody is attached or daemon unreachable, 2 if the URL is refused.
pub fn run(target: Target<'_>, control: &Path) -> ! {
    let open_target = match build_target(target) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("skiff open: {e}");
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
                (true, false) => assert!(matches!(got, Err(Refused::Protocol(_))), "{url}"),
                (false, _) => assert_eq!(got, Err(Refused::Scheme(s.into())), "{url}"),
            }
        }
        for raw in [
            "https://example.com/%ZZ",
            "http://:8080/path",
            "http://example.com:65536/path",
        ] {
            assert!(matches!(
                Url::parse(raw.as_bytes()),
                Err(Refused::Protocol(_))
            ));
        }
    }

    #[test]
    fn url_causes_survive_target_validation() {
        use std::error::Error;
        use std::os::unix::ffi::OsStrExt;
        for bytes in [b"https://h/\xff".as_slice(), b"https://h/%ZZ"] {
            let arg = OsStr::from_bytes(bytes);
            let error = build_target(Target::External(arg)).unwrap_err();
            assert_eq!(
                error.to_string(),
                format!("{}: {INVALID_URL}", arg.to_string_lossy())
            );
            let cause = error.source().unwrap().source().unwrap();
            if bytes.is_ascii() {
                assert!(cause.is::<crate::protocol::ProtocolError>());
            } else {
                assert!(cause.is::<std::str::Utf8Error>());
            }
        }
    }

    #[test]
    fn parse_window_id_accepts_decimal_and_hex_and_rejects_zero_or_malformed() {
        assert_eq!(parse_window_id("1").ok(), NonZeroU64::new(1));
        assert_eq!(
            parse_window_id("37748743").ok(),
            NonZeroU64::new(37_748_743)
        );
        assert_eq!(
            parse_window_id("0x2400007").ok(),
            NonZeroU64::new(0x0240_0007)
        );
        assert_eq!(
            parse_window_id("0X2400007").ok(),
            NonZeroU64::new(0x0240_0007)
        );
        assert_eq!(parse_window_id(" 0xFF ").ok(), NonZeroU64::new(0xFF));
        assert_eq!(
            parse_window_id("18446744073709551615").ok(),
            NonZeroU64::new(u64::MAX)
        );
        assert_eq!(
            parse_window_id("0xffffffffffffffff").ok(),
            NonZeroU64::new(u64::MAX)
        );

        for bad in [
            "",
            "   ",
            "0",
            "0x0",
            "0X0000",
            "0x",
            "0X",
            "+1",
            "-1",
            "0x+1",
            "0x-1",
            "abc",
            "123abc",
            "0x2400007z",
            "12 34",
            "18446744073709551616",
            "0x10000000000000000",
        ] {
            assert_eq!(parse_window_id(bad).ok(), None, "expected None for {bad:?}");
        }

        // Explicit --window takes precedence over WINDOWID; malformed WINDOWID yields None.
        assert_eq!(
            resolve_surface_window(NonZeroU64::new(9), Some("0x2400007")),
            NonZeroU64::new(9)
        );
        assert_eq!(
            resolve_surface_window(None, Some("0x2400007")),
            NonZeroU64::new(0x0240_0007)
        );
        assert_eq!(resolve_surface_window(None, Some("0")), None);
        assert_eq!(resolve_surface_window(None, Some("not-a-window")), None);
        assert_eq!(resolve_surface_window(None, None), None);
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
            build_target(Target::SurfaceShow {
                url: OsStr::new("http://localhost:3000"),
                window: None,
            }),
            Ok(OpenTarget::Surface(SurfaceAction::Show(
                SurfaceShow::url_only(
                    crate::protocol::Url::parse("http://localhost:3000").unwrap()
                )
            )))
        );
        assert_eq!(
            build_target(Target::SurfaceShow {
                url: OsStr::new("http://localhost:3000"),
                window: NonZeroU64::new(0x0240_0007),
            }),
            Ok(OpenTarget::Surface(SurfaceAction::Show(
                SurfaceShow::new(
                    crate::protocol::Url::parse("http://localhost:3000").unwrap(),
                    NonZeroU64::new(0x0240_0007),
                    None,
                )
                .unwrap()
            )))
        );
        assert_eq!(
            build_target(Target::SurfaceDismiss),
            Ok(OpenTarget::Surface(SurfaceAction::Dismiss))
        );
        assert!(build_target(Target::SurfaceShow {
            url: OsStr::new("ftp://example.com"),
            window: None,
        })
        .is_err());
    }
}
