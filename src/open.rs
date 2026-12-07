//! `voxl open <link-or-file>`: something on the desktop opens a link or a file (xdg-open, a
//! terminal's link, an agent), and the desktop's handler hands it to the viewers. What it is
//! asked to open is read once, here, in the process the desktop's account runs, into a
//! [`Target`]: a link (http or https, nothing else), or a file that exists, by its real path
//! (every link on the way followed, so its folder is a real folder) and its media type. The
//! daemon is handed the target on its control socket (`Query::Open`) and sends it to every
//! viewer as the `open` message: text alone, the link or the path, never a file's bytes. A
//! viewer that shows a file fetches it, and what it loads beside it, from the files service
//! (`voxl files serve`).

use crate::wire::Byte;
use std::ffi::OsStr;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;

/// What a viewer is asked to open.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Link(Link),
    File(File),
}

/// A link a viewer opens with its own browser: `http://` or `https://` and a host, as it
/// was given.
#[derive(Clone, Debug, PartialEq)]
pub struct Link(String);

/// A file of the desktop's: its real path, absolute, as text, and its media type
/// ([`crate::media`]).
#[derive(Clone, Debug, PartialEq)]
pub struct File {
    path: String,
    media: String,
}

impl Link {
    pub fn text(&self) -> &str {
        &self.0
    }
}

impl File {
    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn media(&self) -> &str {
        &self.media
    }
}

/// Why `voxl open` opens nothing.
#[derive(Debug, PartialEq)]
pub enum Refused {
    /// A link of a scheme no viewer is handed: the scheme.
    Scheme(String),
    /// An http or https link that is no link: no host, or a blank or a control character in
    /// it.
    NoLink,
    /// A `file:` URL that names another machine's file, or none.
    NotOurs,
    /// A path that names nothing that can be read, and the system's words for why.
    Missing(String),
    /// A folder: a viewer opens files.
    Folder,
    /// A path that is not text, which the wire cannot carry.
    NotText,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::Scheme(s) => write!(
                f,
                "a {s}: link: only http and https links, and files, are opened"
            ),
            Refused::NoLink => write!(
                f,
                "not a link: an http or https link has a host, and no blank or control character"
            ),
            Refused::NotOurs => write!(f, "a file: URL of another machine's, or of no file"),
            Refused::Missing(why) => write!(f, "no such file: {why}"),
            Refused::Folder => write!(f, "a folder: only files are opened"),
            Refused::NotText => write!(f, "a path that is not UTF-8 text"),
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

/// A URL's authority and what follows it, after its scheme's colon: `//`, then the
/// authority up to the path, the query or the fragment.
fn authority(rest: &[u8]) -> Option<(&[u8], &[u8])> {
    let rest = rest.strip_prefix(b"//")?;
    let end = rest
        .iter()
        .position(|b| b"/?#".contains(b))
        .unwrap_or(rest.len());
    Some(rest.split_at(end))
}

/// `%XX` decoded, as a `file:` URL's path is written (RFC 8089); a `%` not followed by two
/// hex digits is itself.
fn unescaped(path: &[u8]) -> Vec<u8> {
    let hex = |b: u8| char::from(b).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(path.len());
    let mut i = 0;
    while i < path.len() {
        match (
            path[i],
            path.get(i + 1).copied().and_then(hex),
            path.get(i + 2).copied().and_then(hex),
        ) {
            (b'%', Some(hi), Some(lo)) => {
                out.push(hi << 4 | lo);
                i += 3;
            }
            (b, _, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    out
}

/// What `arg` asks to open: a link of [`WEB`]'s schemes, a `file:` URL of this machine, or a
/// path (from `cwd` if it is relative). Anything else is refused.
pub fn classify(arg: &OsStr, cwd: &Path) -> Result<Target, Refused> {
    let bytes = arg.as_bytes();
    match scheme(bytes) {
        Some((s, rest)) if WEB.iter().any(|w| w.eq_ignore_ascii_case(s)) => {
            let text = std::str::from_utf8(bytes).map_err(|_| Refused::NoLink)?;
            let clean = !text.chars().any(|c| c.is_whitespace() || c.is_control());
            match authority(rest) {
                Some((host, _)) if clean && !host.is_empty() => Ok(Target::Link(Link(text.into()))),
                Some(_) | None => Err(Refused::NoLink),
            }
        }
        Some((s, rest)) if s.eq_ignore_ascii_case("file") => match authority(rest) {
            Some((b"" | b"localhost", path @ [b'/', ..])) => {
                let path = std::ffi::OsString::from_vec(unescaped(path));
                file(Path::new(&path))
            }
            Some(_) | None => Err(Refused::NotOurs),
        },
        Some((s, _)) => Err(Refused::Scheme(s.into())),
        None => file(&cwd.join(arg)),
    }
}

/// The file at `path`, by its real path: a folder, a path that names nothing, or one that
/// is not text is refused.
fn file(path: &Path) -> Result<Target, Refused> {
    let real = std::fs::canonicalize(path).map_err(|e| Refused::Missing(e.to_string()))?;
    let md = std::fs::metadata(&real).map_err(|e| Refused::Missing(e.to_string()))?;
    if md.is_dir() {
        return Err(Refused::Folder);
    }
    let media = crate::media::of(&real).into();
    let path = real
        .into_os_string()
        .into_string()
        .map_err(|_| Refused::NotText)?;
    Ok(Target::File(File { path, media }))
}

/// A target's first byte, after its query's: which it is.
#[derive(Clone, Copy)]
enum Kind {
    Link,
    File,
}

impl Byte for Kind {
    const ALL: &'static [Kind] = &[Kind::Link, Kind::File];

    fn byte(self) -> u8 {
        match self {
            Kind::Link => 0,
            Kind::File => 1,
        }
    }
}

/// Why bytes are no target.
#[derive(Debug, PartialEq)]
pub enum NoTarget {
    Empty,
    Kind(u8),
    /// Not UTF-8 text.
    NotText,
    /// A file's type and path are not two, around one NUL.
    Fields,
}

impl Target {
    /// As `voxl open` writes it to the daemon, after its query's byte, to the end of its
    /// stream: its kind's byte, then a link's text, or a file's media type, a NUL (which no
    /// path and no type holds) and its path.
    pub fn bytes(&self) -> Vec<u8> {
        match self {
            Target::Link(Link(url)) => [&[Kind::Link.byte()][..], url.as_bytes()].concat(),
            Target::File(File { path, media }) => [
                &[Kind::File.byte()][..],
                media.as_bytes(),
                &[0],
                path.as_bytes(),
            ]
            .concat(),
        }
    }

    /// The target `bytes` are, as [`Target::bytes`] wrote it. The daemon reads what this
    /// user's own `voxl open` wrote, which classified it: the bytes are read, not judged
    /// again.
    pub fn read(bytes: &[u8]) -> Result<Target, NoTarget> {
        let (&kind, rest) = bytes.split_first().ok_or(NoTarget::Empty)?;
        let text = |b: &[u8]| String::from_utf8(b.to_vec()).map_err(|_| NoTarget::NotText);
        match Kind::of(kind).ok_or(NoTarget::Kind(kind))? {
            Kind::Link => Ok(Target::Link(Link(text(rest)?))),
            Kind::File => {
                let mut fields = rest.splitn(2, |&b| b == 0);
                match (fields.next(), fields.next()) {
                    (Some(media), Some(path)) if !path.contains(&0) => Ok(Target::File(File {
                        path: text(path)?,
                        media: text(media)?,
                    })),
                    (Some(_), Some(_) | None) | (None, _) => Err(NoTarget::Fields),
                }
            }
        }
    }
}

impl std::fmt::Display for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Target::Link(Link(url)) => write!(f, "the link {url}"),
            Target::File(File { path, media }) => write!(f, "the file {path} ({media})"),
        }
    }
}

#[cfg(target_os = "linux")]
/// Runs `voxl open <target>` against the daemon's control socket `control`, the target
/// `arg`: it exits 0 once a viewer was handed it, 1 when none is attached or the daemon
/// cannot be reached, and 2 when the target is refused, saying why on stderr.
pub fn run(arg: &OsStr, control: &Path) -> ! {
    let cwd = std::env::current_dir().unwrap_or_else(|e| {
        eprintln!("voxl open: the current folder: {e}");
        std::process::exit(2)
    });
    match classify(arg, &cwd) {
        Ok(target) => {
            crate::session::query::run(crate::session::query::Query::Open(target), control)
        }
        Err(why) => {
            eprintln!("voxl open: {}: {why}", Path::new(arg).display());
            std::process::exit(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xorshift::Xorshift;
    use std::path::PathBuf;

    /// A folder of the test's own, removed at the end.
    struct Folder(PathBuf);

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn folder(tag: &str) -> Folder {
        let p = std::env::temp_dir().join(format!("voxl-open-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&p).unwrap();
        Folder(std::fs::canonicalize(&p).unwrap())
    }

    /// A link is opened exactly when its scheme is http or https in any case, `//` and a
    /// host follow it, and it holds no blank or control character, and is handed on as it
    /// was given; any other scheme is refused by its name. Over generated links: schemes
    /// of the web and others, hosts and none, paths with and without blanks.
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
            let got = classify(OsStr::new(&link), Path::new("/"));
            let web = WEB.iter().any(|w| w.eq_ignore_ascii_case(s));
            let clean = !link.chars().any(|c| c.is_whitespace() || c.is_control());
            let want = match (web, slashes == "//" && !h.is_empty() && clean) {
                (true, true) => Ok(Target::Link(Link(link.clone()))),
                (true, false) => Err(Refused::NoLink),
                (false, _) => Err(Refused::Scheme(s.into())),
            };
            assert_eq!(got, want, "{link}");
        }
    }

    /// A file is opened by its real path and its type, whether it is named by a path from
    /// the current folder, an absolute path, a path through a link, or a `file:` URL of this
    /// machine (escapes decoded); a folder, a path that names nothing, and another machine's
    /// `file:` URL are refused.
    #[test]
    fn a_file_is_its_real_path_and_its_type() {
        let top = folder("file");
        let docs = top.0.join("real docs");
        std::fs::create_dir(&docs).unwrap();
        std::fs::write(docs.join("report é.html"), b"<p>").unwrap();
        std::os::unix::fs::symlink(&docs, top.0.join("Documents")).unwrap();
        let want = Ok(Target::File(File {
            path: docs.join("report é.html").to_str().unwrap().into(),
            media: "text/html".into(),
        }));
        let root = top.0.to_str().unwrap();
        let escaped = root.replace(' ', "%20");
        for (arg, cwd) in [
            ("Documents/report é.html".to_string(), top.0.clone()),
            ("./report é.html".to_string(), docs.clone()),
            (
                format!("{root}/Documents/report é.html"),
                PathBuf::from("/"),
            ),
            (
                format!("{root}/real docs/../Documents/report é.html"),
                PathBuf::from("/"),
            ),
            (
                format!("file://{escaped}/Documents/report%20%C3%A9.html"),
                PathBuf::from("/"),
            ),
            (
                format!("FILE://localhost{root}/Documents/report é.html"),
                PathBuf::from("/"),
            ),
        ] {
            assert_eq!(classify(OsStr::new(&arg), &cwd), want, "{arg}");
        }
        assert_eq!(
            classify(OsStr::new(root), Path::new("/")),
            Err(Refused::Folder)
        );
        let none = format!("{root}/nothing.html");
        assert!(matches!(
            classify(OsStr::new(&none), Path::new("/")),
            Err(Refused::Missing(_))
        ));
        for other in [
            format!("file://elsewhere{root}/Documents/report é.html"),
            "file:relative".into(),
        ] {
            assert_eq!(
                classify(OsStr::new(&other), Path::new("/")),
                Err(Refused::NotOurs),
                "{other}"
            );
        }
    }

    /// A target reads back from its bytes as it was, and bytes of no target are refused for
    /// their cause: over generated links and files (text of every kind, NULs refused in a
    /// path), cut, and with their kind's byte changed.
    #[test]
    fn a_target_reads_back_from_its_bytes() {
        let mut rng = Xorshift::new(0xbb67_ae85_84ca_a73b);
        let pieces = ["a", "/", " ", "é", "😀", "\n", "%", "\u{1}"];
        let text = |rng: &mut Xorshift| -> String {
            (0..rng.below(10))
                .map(|_| pieces[rng.below(pieces.len() as u64) as usize])
                .collect()
        };
        for _ in 0..5_000 {
            let target = match rng.below(2) {
                0 => Target::Link(Link(text(&mut rng))),
                1.. => Target::File(File {
                    path: text(&mut rng),
                    media: text(&mut rng),
                }),
            };
            let bytes = target.bytes();
            assert_eq!(Target::read(&bytes), Ok(target.clone()));
            assert_eq!(Target::read(&[]), Err(NoTarget::Empty));
            let kind = 2 + rng.below(254) as u8;
            assert_eq!(
                Target::read(&[&[kind][..], &bytes[1..]].concat()),
                Err(NoTarget::Kind(kind))
            );
            match target {
                Target::File(_) => {
                    let no_nul: Vec<u8> = bytes.iter().copied().filter(|&b| b != 0).collect();
                    assert_eq!(Target::read(&no_nul), Err(NoTarget::Fields));
                    assert_eq!(
                        Target::read(&[&bytes[..], &[0][..]].concat()),
                        Err(NoTarget::Fields)
                    );
                }
                Target::Link(_) => {
                    let broken = [&bytes[..], &[0xff][..]].concat();
                    assert_eq!(Target::read(&broken), Err(NoTarget::NotText));
                }
            }
        }
    }
}
