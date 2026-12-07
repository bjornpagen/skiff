//! `voxl files serve --allow DIR [--allow DIR …]`: the files service, one request a run,
//! for every client alike: the relay runs it over ssh for the page's Files panel, and
//! whatever mounts the desktop for an app runs it on each connection of its files socket.
//! The folders it serves are its caller's to name (`--allow`); a request names its own root
//! among them, and nothing it asks reaches outside that root.
//!
//! **A request** is one line of JSON on stdin, an operation and its fields:
//!
//! - `{"op":"list","root":R,"path":P}`: the folder `P` under `R`, its entries.
//! - `{"op":"get","root":R,"path":P}`: the file `P` under `R`, its bytes; a folder zipped.
//! - `{"op":"put","root":R,"folder":F,"name":N,"bytes":L}`, then the `L` bytes of the file:
//!   saved as `N` in the folder `F` under `R`, made as needed, once all `L` have come.
//!
//! `R` is a folder whose real path is inside a folder `--allow` names; `P` and `F` are
//! paths relative to it, and every link on their way is followed only while it stays inside
//! `R`.
//!
//! **What a run writes** on stdout: one line of JSON first, then for `get` the file's bytes.
//! The line is either the answer (`list`: the folder, `get`: what follows, its name, media
//! type and size, `put`: what was saved) or a refusal, `{"error": …, "status": …}`, with the
//! HTTP status a page is to see, and then the run exits 1. A `get` that fails once its bytes
//! have begun exits 1 with nothing more. A command line that is not the service's exits 2.

use super::wire::{Asked, Download, Entry, Listing, Refusal, Saved};
use super::{ENTRIES_LISTED, JSON_ESCAPED, NAME_MAX, PATH_MAX, U64_DIGITS};
use std::io::{BufRead, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

/// The folders a run may serve, each by its real path, as its command line named them.
#[derive(Debug, PartialEq)]
struct Allowed(Vec<PathBuf>);

/// A request's root: a folder's real path, inside one of [`Allowed`]. Only
/// [`Allowed::root`] makes one.
#[derive(Debug, PartialEq)]
struct Root(PathBuf);

/// What a run is asked ([`Asked`]), its root judged.
#[derive(Debug, PartialEq)]
enum Request {
    /// A folder's entries.
    List { root: Root, path: String },
    /// A file's bytes, or a folder zipped.
    Get { root: Root, path: String },
    /// The `len` bytes after the request saved as `name` in `folder`.
    Put {
        root: Root,
        folder: String,
        name: String,
        len: u64,
    },
}

impl Refusal {
    fn new(status: u16, error: impl Into<String>) -> Refusal {
        Refusal {
            status,
            error: error.into(),
        }
    }
}

/// The longest request line: a `put`, the longest, its fields around a root and a folder of
/// at most `PATH_MAX` bytes each and a name of at most `NAME_MAX`, each escaped, and a `u64`,
/// and the newline. Derived.
const REQUEST_MOST: u64 = (r#"{"op":"put","root":"","folder":"","name":"","bytes":}"#.len()
    + (2 * PATH_MAX + NAME_MAX) * JSON_ESCAPED
    + U64_DIGITS
    + 1) as u64;

#[cfg(target_os = "linux")]
/// Runs `voxl files <args>` and exits with its status.
pub fn run(args: &[String]) -> ! {
    let allowed = parse(args).unwrap_or_else(|usage| {
        eprintln!("voxl files: {usage}\n{USAGE}");
        std::process::exit(2)
    });
    let mut out = std::io::stdout().lock();
    let status = serve(&allowed, &mut std::io::stdin().lock(), &mut out);
    let _ = out.flush();
    std::process::exit(status)
}

#[cfg(target_os = "linux")]
const USAGE: &str = "usage: voxl files serve --allow DIR [--allow DIR ...]
       (one request, a line of JSON, on stdin; the answer on stdout)";

/// The flag that names a folder served.
const ALLOW: &str = "--allow";

/// The folders `args` (after `files`) allow: `serve`, then `--allow DIR` or `--allow=DIR`
/// once or more, and nothing else. Each is taken by its real path: one that is none is the
/// error.
fn parse(args: &[String]) -> Result<Allowed, String> {
    let rest = match args {
        [verb, rest @ ..] if verb == "serve" => rest,
        [_, ..] | [] => return Err("not `serve`".into()),
    };
    let mut allowed = Vec::new();
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        let dir = match a.split_once('=') {
            Some((ALLOW, dir)) => dir,
            Some(_) | None if a == ALLOW => it.next().ok_or("--allow needs a folder")?.as_str(),
            Some(_) | None => return Err(format!("{a}: not a flag of voxl files serve")),
        };
        let real = std::fs::canonicalize(dir).map_err(|e| format!("--allow {dir}: {e}"))?;
        if !real.is_dir() {
            return Err(format!("--allow {dir}: not a folder"));
        }
        allowed.push(real);
    }
    match allowed[..] {
        [] => Err("no folder is allowed: --allow names one".into()),
        [_, ..] => Ok(Allowed(allowed)),
    }
}

impl Allowed {
    /// The root a request names, by its real path, if it is a folder inside one allowed.
    fn root(&self, said: &str) -> Result<Root, Refusal> {
        let real = std::fs::canonicalize(said).map_err(|_| Refusal::new(404, "no such folder"))?;
        if !real.is_dir() {
            return Err(Refusal::new(400, "the root is not a folder"));
        }
        match self.0.iter().any(|a| real.starts_with(a)) {
            true => Ok(Root(real)),
            false => Err(Refusal::new(403, "outside the folders served")),
        }
    }

    /// The request `line` says, its root judged.
    fn request(&self, line: &[u8]) -> Result<Request, Refusal> {
        let asked: Asked = serde_json::from_slice(line)
            .map_err(|e| Refusal::new(400, format!("not a request: {e}")))?;
        Ok(match asked {
            Asked::List { root, path } => Request::List {
                root: self.root(&root)?,
                path,
            },
            Asked::Get { root, path } => Request::Get {
                root: self.root(&root)?,
                path,
            },
            Asked::Put {
                root,
                folder,
                name,
                bytes,
            } => Request::Put {
                root: self.root(&root)?,
                folder,
                name,
                len: bytes,
            },
        })
    }
}

/// Reads one request from `input` and answers it on `out`, reading an upload's bytes from
/// what follows the request: the exit status.
fn serve(allowed: &Allowed, input: &mut impl BufRead, out: &mut impl Write) -> i32 {
    let mut line = Vec::new();
    let read = (&mut *input)
        .take(REQUEST_MOST)
        .read_until(b'\n', &mut line);
    let request = match read {
        Ok(_) if line.ends_with(b"\n") => allowed.request(&line),
        Ok(_) | Err(_) => Err(Refusal::new(400, "a request is one line of JSON")),
    };
    match request {
        Ok(request) => answer(request, input, out),
        Err(r) => refuse(out, r),
    }
}

/// Answers `request` on `out`, reading an upload from `input`: the exit status.
fn answer(request: Request, input: &mut impl Read, out: &mut impl Write) -> i32 {
    let result = match request {
        Request::List { root, path } => list(&root.0, &path).and_then(|l| line(out, &l)),
        Request::Get { root, path } => get(&root.0, &path).and_then(|(download, body)| {
            line(out, &download)?;
            body.send(out)
        }),
        Request::Put {
            root,
            folder,
            name,
            len,
        } => put(&root.0, len, &folder, &name, input).and_then(|s| line(out, &s)),
    };
    match result {
        Ok(()) => 0,
        Err(Fail::Refused(r)) => refuse(out, r),
        Err(Fail::Broken(e)) => {
            eprintln!("voxl files: {e}");
            1
        }
    }
}

/// Writes the refusal `r` as the run's line: the exit status.
fn refuse(out: &mut impl Write, r: Refusal) -> i32 {
    let _ = line(out, &r);
    1
}

/// How a run fails: refused before its answer began, or broken while it was written.
#[derive(Debug)]
enum Fail {
    Refused(Refusal),
    Broken(std::io::Error),
}

impl From<Refusal> for Fail {
    fn from(r: Refusal) -> Fail {
        Fail::Refused(r)
    }
}

/// An answer's line of JSON.
fn line(out: &mut impl Write, answer: &impl serde::Serialize) -> Result<(), Fail> {
    serde_json::to_writer(&mut *out, answer)
        .map_err(std::io::Error::from)
        .and_then(|()| out.write_all(b"\n"))
        .map_err(Fail::Broken)
}

/// A path under the root, as its components below it: the root itself is the empty path.
/// Only [`resolve`] and [`put`] make one, of a path they found under the root, so a path
/// outside it is none.
struct Inside(PathBuf);

impl Inside {
    /// The canonical path `full`, below `root`; one that is not below it is refused.
    fn of(root: &Path, full: &Path) -> Result<Inside, Refusal> {
        match full.strip_prefix(root) {
            Ok(below) => Ok(Inside(below.to_path_buf())),
            Err(_) => Err(Refusal::new(403, "outside the root")),
        }
    }

    /// It, from the file system's root.
    fn full(&self, root: &Path) -> PathBuf {
        root.join(&self.0)
    }

    /// It as the page names it: from the root, with no leading separator.
    fn page(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }
}

/// A page's path ("Downloads/report.pdf") as the names under the root it walks: `.` parts
/// are nothing, and an absolute path, `..` or a NUL is refused.
fn relative(rel: &str) -> Result<PathBuf, Refusal> {
    let bad = || Refusal::new(400, "invalid path");
    if rel.contains('\0') {
        return Err(bad());
    }
    let mut below = PathBuf::new();
    for c in Path::new(rel).components() {
        match c {
            Component::Normal(s) => below.push(s),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return Err(bad()),
        }
    }
    Ok(below)
}

/// Resolves a page's path under `root` ([`relative`]); symlinks are followed only if they
/// stay inside the root. `Missing::Allowed`: a path that does not exist yet is taken as it
/// is.
fn resolve(root: &Path, rel: &str, missing: Missing) -> Result<Inside, Refusal> {
    let below = relative(rel)?;
    match (root.join(&below).canonicalize(), missing) {
        (Ok(c), Missing::Allowed | Missing::Refused) => Inside::of(root, &c),
        (Err(_), Missing::Allowed) => Ok(Inside(below)),
        (Err(_), Missing::Refused) => Err(Refusal::new(404, "not found")),
    }
}

/// Whether a path may be missing: the upload folder is made by the first upload.
#[derive(Clone, Copy)]
enum Missing {
    Allowed,
    Refused,
}

/// A folder's entries, hidden ones left out; a folder that does not exist is listed
/// empty, as the upload folder is until something is uploaded.
fn list(root: &Path, path: &str) -> Result<Listing, Fail> {
    let dir = resolve(root, path, Missing::Allowed)?;
    let mut entries = Vec::new();
    match std::fs::read_dir(dir.full(root)) {
        Ok(rd) => {
            for e in rd.filter_map(Result::ok) {
                let name = e.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') {
                    continue;
                }
                // Followed for type and size, as a file manager would, but links that lead
                // outside the root are hidden.
                let Ok(md) = std::fs::metadata(e.path()) else {
                    continue;
                };
                let link = e.file_type().is_ok_and(|t| t.is_symlink());
                if link && !std::fs::canonicalize(e.path()).is_ok_and(|c| c.starts_with(root)) {
                    continue;
                }
                if !md.is_dir() && !md.is_file() {
                    continue;
                }
                // Linux keeps every file's modification time: one it cannot say is an entry
                // it cannot read.
                let Ok(modified) = md.modified() else {
                    continue;
                };
                entries.push(Entry {
                    dir: md.is_dir(),
                    mtime: millis(modified),
                    name,
                    size: md.len(),
                });
                if entries.len() == ENTRIES_LISTED {
                    break;
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(Refusal::new(404, "not a folder").into()),
    }
    Ok(Listing {
        entries,
        path: dir.page(),
    })
}

/// A time as the page's `Date` takes it: milliseconds since 1970 began, before it
/// negative. Beyond the 292 million years either way an `i64` holds, it is held to the
/// end.
fn millis(t: std::time::SystemTime) -> i64 {
    let held = |ms: u128| i64::try_from(ms).unwrap_or(i64::MAX);
    match t.duration_since(UNIX_EPOCH) {
        Ok(after) => held(after.as_millis()),
        Err(before) => -held(before.duration().as_millis()),
    }
}

/// A download's bytes, sent after its line: a file's, or a folder zipped as it is read.
enum Body {
    File(std::fs::File),
    Zip { dir: PathBuf, top: String },
}

impl Body {
    fn send(self, out: &mut impl Write) -> Result<(), Fail> {
        match self {
            Body::File(mut file) => std::io::copy(&mut file, out)
                .map(drop)
                .map_err(Fail::Broken),
            Body::Zip { dir, top } => {
                write_zip(&dir, &top, out).map_err(|e| Fail::Broken(std::io::Error::other(e)))
            }
        }
    }
}

/// What the file or the folder at `path` is as a download, and its bytes to send.
fn get(root: &Path, path: &str) -> Result<(Download, Body), Fail> {
    let inside = resolve(root, path, Missing::Refused)?;
    // The root itself is named as the panel names it: Home.
    let name = match inside.0.file_name() {
        Some(n) => n.to_string_lossy().into_owned(),
        None => "Home".into(),
    };
    let path = inside.full(root);
    if path.is_dir() {
        let download = Download {
            name: format!("{name}.zip"),
            size: None,
            media: "application/zip".into(),
        };
        return Ok((
            download,
            Body::Zip {
                dir: path,
                top: name,
            },
        ));
    }
    let file = std::fs::File::open(&path).map_err(|_| Refusal::new(404, "not found"))?;
    let md = file
        .metadata()
        .map_err(|_| Refusal::new(404, "not found"))?;
    if !md.is_file() {
        return Err(Refusal::new(400, "not a file").into());
    }
    let download = Download {
        name,
        size: Some(md.len()),
        media: crate::media::of(&path).into(),
    };
    Ok((download, Body::File(file)))
}

/// Formats that are already compressed: stored as they are rather than deflated again.
const COMPRESSED: &[&str] = &[
    "zip", "gz", "tgz", "bz2", "xz", "zst", "7z", "rar", "br", "jar", "whl", "apk", "dmg", "iso",
    "jpg", "jpeg", "png", "gif", "webp", "avif", "heic", "mp3", "m4a", "aac", "ogg", "opus",
    "flac", "mp4", "m4v", "mov", "mkv", "webm", "avi", "woff", "woff2", "pdf", "docx", "xlsx",
    "pptx",
];

/// Zip time (local fields, no zone) for a modification time, read as UTC.
fn zip_time(t: std::time::SystemTime) -> Option<zip::DateTime> {
    let secs = t.duration_since(UNIX_EPOCH).ok()?.as_secs() as i64;
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
    let year = (yoe + era * 400 + i64::from(month <= 2)) as u16;
    zip::DateTime::from_date_and_time(
        year,
        month,
        day,
        (rem / 3600) as u8,
        (rem % 3600 / 60) as u8,
        (rem % 60) as u8,
    )
    .ok()
}

/// A folder as a zip, written as it is read: nothing is staged on disk. Symlinks are left
/// out (they could lead outside the root, or loop); unreadable folders are left
/// empty rather than failing the whole download.
fn write_zip(dir: &Path, top: &str, out: &mut impl Write) -> zip::result::ZipResult<()> {
    use zip::write::SimpleFileOptions;
    let mut z = zip::ZipWriter::new_stream(out);
    let base = SimpleFileOptions::default();
    let mut todo = vec![(dir.to_path_buf(), top.to_string())];
    while let Some((path, rel)) = todo.pop() {
        z.add_directory(format!("{rel}/"), base)?;
        let mut entries: Vec<_> = match std::fs::read_dir(&path) {
            Ok(rd) => rd.filter_map(Result::ok).collect(),
            Err(_) => continue,
        };
        entries.sort_by_key(|e| e.file_name());
        // Pushed in reverse so folders come out in name order.
        let mut dirs = Vec::new();
        for e in entries {
            let Ok(md) = e.path().symlink_metadata() else {
                continue;
            };
            let name = e.file_name().to_string_lossy().into_owned();
            let rel = format!("{rel}/{name}");
            if md.is_dir() {
                dirs.push((e.path(), rel));
                continue;
            }
            if !md.is_file() {
                continue;
            }
            let Ok(mut file) = std::fs::File::open(e.path()) else {
                continue;
            };
            let stored = Path::new(&name)
                .extension()
                .and_then(|x| x.to_str())
                .is_some_and(|x| COMPRESSED.contains(&x.to_ascii_lowercase().as_str()));
            let mut opts = base.large_file(md.len() >= u64::from(u32::MAX));
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                opts = opts.unix_permissions(md.permissions().mode() & 0o777);
            }
            opts = if stored {
                opts.compression_method(zip::CompressionMethod::Stored)
            } else {
                // The fastest level: the machine's CPU is busy streaming the desktop.
                opts.compression_method(zip::CompressionMethod::Deflated)
                    .compression_level(Some(1))
            };
            // An entry whose time zip cannot hold, or that has none, goes without one.
            if let Ok(Some(t)) = md.modified().map(zip_time) {
                opts = opts.last_modified_time(t);
            }
            z.start_file(rel, opts)?;
            std::io::copy(&mut file, &mut z)?;
        }
        todo.extend(dirs.into_iter().rev());
    }
    z.finish()?;
    Ok(())
}

/// A plain file name: text, with no separators, no `.`/`..`, no control characters, at
/// most 255 bytes (the longest name Linux's and macOS's file systems take).
fn clean_name(name: &std::ffi::OsStr) -> Option<&str> {
    let name = name.to_str()?.trim();
    let ok = !name.is_empty()
        && name != "."
        && name != ".."
        && name.len() <= 255
        && !name
            .chars()
            .any(|c| c == '/' || c == '\\' || c.is_control());
    ok.then_some(name)
}

/// `name`, or `name (1).ext`, `name (2).ext`, ... if taken in `dir`: the name chosen.
fn unique(dir: &Path, name: &str) -> String {
    if !dir.join(name).exists() {
        return name.into();
    }
    // A name's extension is after its last dot, unless that dot begins it (`.bashrc`).
    let (stem, ext) = match name.rfind('.') {
        Some(i @ 1..) => (&name[..i], &name[i..]),
        Some(0) | None => (name, ""),
    };
    let mut n = 0u64;
    loop {
        n += 1;
        let chosen = format!("{stem} ({n}){ext}");
        if !dir.join(&chosen).exists() {
            return chosen;
        }
    }
}

/// Saves the `len` bytes of `input` as `name` in `folder`: written to a hidden file first
/// and renamed only once all `len` bytes came, so nothing on the desktop sees (or opens) a
/// half-uploaded file, and an upload cut short leaves nothing.
fn put(
    root: &Path,
    len: u64,
    folder: &str,
    name: &str,
    input: &mut impl Read,
) -> Result<Saved, Fail> {
    let name = clean_name(name.as_ref()).ok_or_else(|| Refusal::new(400, "invalid file name"))?;
    // The folder ("Downloads/Photos/2024": the upload folder is made by the first upload)
    // is made as needed, one level at a time from the root, each step checked: a symlink on
    // the way could lead outside the root, and nothing may be made out there. It is a
    // relative path, as `resolve` takes one.
    let mut inside = Inside(PathBuf::new());
    for part in relative(folder)?.components() {
        let p =
            clean_name(part.as_os_str()).ok_or_else(|| Refusal::new(400, "invalid folder name"))?;
        let next = inside.full(root).join(p);
        if let Err(e) = std::fs::create_dir(&next) {
            if e.kind() != std::io::ErrorKind::AlreadyExists {
                return Err(Refusal::new(500, format!("cannot create the folder: {e}")).into());
            }
        }
        inside = match std::fs::canonicalize(&next) {
            Ok(c) => Inside::of(root, &c)?,
            Err(_) => return Err(Refusal::new(403, "outside the root").into()),
        };
        if !inside.full(root).is_dir() {
            return Err(Refusal::new(409, "a file is in the way of the folder").into());
        }
    }
    let dir = inside.full(root);
    let part = dir.join(format!(".{name}.{}.part", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&part)
        .map_err(|e| Refusal::new(500, format!("cannot write: {e}")))?;
    let written = match copy_exactly(input, &mut file, len) {
        Ok(()) => len,
        Err(r) => {
            drop(file);
            let _ = std::fs::remove_file(&part);
            return Err(r.into());
        }
    };
    drop(file);
    let chosen = unique(&dir, name);
    if let Err(e) = std::fs::rename(&part, dir.join(&chosen)) {
        let _ = std::fs::remove_file(&part);
        return Err(Refusal::new(500, format!("cannot save: {e}")).into());
    }
    let saved = Inside(inside.0.join(&chosen));
    Ok(Saved {
        path: saved.page(),
        size: written,
    })
}

/// Copies the `len` bytes of `input` to `file`: an input that ends before them is
/// refused. What follows them is no part of the request, and is not read.
fn copy_exactly(input: &mut impl Read, file: &mut impl Write, len: u64) -> Result<(), Refusal> {
    let interrupted = || Refusal::new(400, "upload interrupted");
    let mut buf = [0u8; 64 << 10];
    let mut left = len;
    while left > 0 {
        // More left than a `usize` holds is more than the buffer.
        let want = match usize::try_from(left) {
            Ok(left) => left.min(buf.len()),
            Err(_) => buf.len(),
        };
        let n = match input.read(&mut buf[..want]) {
            Ok(0) => return Err(interrupted()),
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(interrupted()),
        };
        left -= n as u64;
        file.write_all(&buf[..n])
            .map_err(|e| Refusal::new(507, format!("cannot write: {e}")))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A scratch folder of its own under the system's temporary folder, removed at the end.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Scratch {
            let p = std::env::temp_dir().join(format!("voxl-files-{tag}-{}", std::process::id()));
            std::fs::create_dir_all(&p).unwrap();
            Scratch(std::fs::canonicalize(p).unwrap())
        }

        fn text(&self) -> &str {
            self.0.to_str().unwrap()
        }

        /// A service that serves this folder alone.
        fn served(&self) -> Allowed {
            Allowed(vec![self.0.clone()])
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// One run: `request` as its line on stdin, then `body`; its status and its stdout.
    fn ask(allowed: &Allowed, request: &serde_json::Value, body: &[u8]) -> (i32, Vec<u8>) {
        let input = [format!("{request}\n").as_bytes(), body].concat();
        let mut out = Vec::new();
        let status = serve(allowed, &mut &input[..], &mut out);
        (status, out)
    }

    fn first_line(out: &[u8]) -> serde_json::Value {
        let end = out.iter().position(|&b| b == b'\n').unwrap();
        serde_json::from_slice(&out[..end]).unwrap()
    }

    /// What is put is got back byte for byte, with its media type, listed by its name and
    /// size, and a second put of the same name lands beside it: over uploads of every size
    /// from nothing to past a copy buffer, into folders made as they are needed. A stdin
    /// that ends before the bytes the request said is refused, and leaves no file and no part
    /// of one; what follows them is not read.
    #[test]
    fn what_is_put_is_got_and_listed() {
        let root = Scratch::new("put");
        let served = root.served();
        let r = root.text();
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let mut draw = |n: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x % n
        };
        for i in 0..40 {
            let len = draw(200_000) as usize;
            let body: Vec<u8> = (0..len).map(|_| draw(256) as u8).collect();
            let name = format!("f{i}.{}", ["bin", "html", "PNG"][i % 3]);
            let folder = ["up", "up/a/b", "up/./c"][i % 3];
            let put = |said: usize| json!({ "op": "put", "root": r, "folder": folder, "name": name, "bytes": said });
            let at = root.0.join(folder);
            let count = || std::fs::read_dir(&at).map_or(0, |d| d.count());
            // Cut short: refused, and nothing of it is left.
            let before = count();
            if len > 0 {
                let cut = len - 1 - draw(len.min(1000) as u64) as usize;
                let (status, out) = ask(&served, &put(len), &body[..cut]);
                assert_eq!(
                    (status, first_line(&out)["status"].as_u64()),
                    (1, Some(400))
                );
                assert_eq!(count(), before, "a refused upload left a file");
            }
            // With bytes after it, which are no part of it.
            let (status, out) = ask(&served, &put(len), &[&body[..], b"more"].concat());
            assert_eq!(status, 0, "{}", String::from_utf8_lossy(&out));
            assert_eq!(first_line(&out)["size"].as_u64(), Some(len as u64));
            let path = format!("{}/{name}", relative(folder).unwrap().display());
            let got = json!({ "op": "get", "root": r, "path": path });
            let (status, out) = ask(&served, &got, &[]);
            assert_eq!(status, 0);
            let end = out.iter().position(|&b| b == b'\n').unwrap();
            let header = first_line(&out);
            assert_eq!(header["size"].as_u64(), Some(len as u64));
            assert_eq!(header["type"], crate::media::of(Path::new(&name)));
            assert_eq!(&out[end + 1..], &body[..]);
            let (_, out) = ask(
                &served,
                &json!({ "op": "list", "root": r, "path": folder }),
                &[],
            );
            let listed = first_line(&out);
            let entry = listed["entries"]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["name"] == name.as_str())
                .cloned()
                .unwrap();
            assert_eq!(entry["size"].as_u64(), Some(len as u64));
        }
        let again = json!({ "op": "put", "root": r, "folder": "up", "name": "f0.bin", "bytes": 1 });
        let (status, out) = ask(&served, &again, b"x");
        assert_eq!(status, 0);
        assert_eq!(first_line(&out)["path"], "up/f0 (1).bin");
    }

    /// No request reaches outside its root: `..`, absolute paths and a link out are
    /// refused, for every operation, and as an upload's folder; a root is served only when
    /// its real path is inside a folder allowed (a link into one is that folder), and one
    /// outside them, or none, is refused before anything is read or written.
    #[test]
    fn nothing_reaches_outside_the_root() {
        let top = Scratch::new("out");
        let outside = Scratch::new("outside");
        std::fs::write(outside.0.join("secret"), b"s").unwrap();
        let allowed = top.0.join("allowed");
        std::fs::create_dir_all(allowed.join("in")).unwrap();
        std::fs::write(allowed.join("in/page.html"), b"<p>").unwrap();
        std::os::unix::fs::symlink(&outside.0, allowed.join("link")).unwrap();
        std::os::unix::fs::symlink(&allowed, top.0.join("Documents")).unwrap();
        let served = Allowed(vec![allowed.clone()]);
        let root = allowed.to_str().unwrap();
        let tries = [
            "../../voxl-files-outside",
            "/etc",
            "link",
            "link/secret",
            "a/../../x",
        ];
        for path in tries {
            for op in ["list", "get"] {
                let (status, out) = ask(
                    &served,
                    &json!({ "op": op, "root": root, "path": path }),
                    &[],
                );
                assert_eq!(status, 1, "{op} {path}: {}", String::from_utf8_lossy(&out));
                let code = first_line(&out)["status"].as_u64().unwrap();
                assert!([400, 403, 404].contains(&code), "{op} {path}: {code}");
            }
            let put = json!({ "op": "put", "root": root, "folder": path, "name": "n", "bytes": 1 });
            assert_eq!(ask(&served, &put, b"x").0, 1, "put into {path}");
        }
        assert_eq!(std::fs::read_dir(&outside.0).unwrap().count(), 1);
        // A root through a link into the folder allowed is that folder.
        let linked = format!("{}/Documents/in", top.text());
        let (status, out) = ask(
            &served,
            &json!({ "op": "get", "root": linked, "path": "page.html" }),
            &[],
        );
        assert_eq!(status, 0, "{}", String::from_utf8_lossy(&out));
        assert_eq!(first_line(&out)["type"], "text/html");
        // Roots outside every folder allowed, or none.
        for (root, want) in [
            (outside.text().to_string(), 403),
            (top.text().to_string(), 403),
            (format!("{root}/link"), 403),
            (format!("{root}/in/page.html"), 400),
            (format!("{root}/nothing"), 404),
            ("relative".to_string(), 404),
        ] {
            for request in [
                json!({ "op": "list", "root": root, "path": "" }),
                json!({ "op": "get", "root": root, "path": "secret" }),
                json!({ "op": "put", "root": root, "folder": "", "name": "n", "bytes": 1 }),
            ] {
                let (status, out) = ask(&served, &request, b"x");
                assert_eq!(status, 1, "{request}");
                assert_eq!(first_line(&out)["status"], want, "{request}");
            }
        }
        assert_eq!(std::fs::read_dir(&outside.0).unwrap().count(), 1);
    }

    /// A request is one line of JSON that is exactly an operation and its fields: `list`
    /// and `get` a root and a path, `put` a root, a folder, a name and a whole number of
    /// bytes, each of its type, and nothing else. Over generated requests (an operation of
    /// four, each field present or not and of its type or another, a field more), against
    /// that grammar written apart; a request read has the fields as given. A line with no
    /// end, or that is not JSON, is refused too.
    #[test]
    fn a_request_is_exactly_its_fields() {
        let root = Scratch::new("ask");
        let served = root.served();
        let mut rng = crate::xorshift::Xorshift::new(0xbb67_ae85_84ca_a73b);
        let ops = ["list", "get", "put", "rm"];
        let names = ["root", "path", "folder", "name", "bytes", "sub"];
        for _ in 0..20_000 {
            let op = ops[rng.below(4) as usize];
            let mut fields = serde_json::Map::new();
            fields.insert("op".into(), op.into());
            for name in names {
                match rng.below(5) {
                    0 | 1 => {}
                    2 => {
                        fields.insert(name.into(), json!(7));
                    }
                    3.. => {
                        let value = match name {
                            "root" => json!(root.text()),
                            "bytes" => json!(3),
                            _ => json!(format!("{name}-value")),
                        };
                        fields.insert(name.into(), value);
                    }
                }
            }
            let has =
                |name: &str, number: bool| fields.get(name).is_some_and(|v| v.is_u64() == number);
            let exactly = |wanted: &[&str]| {
                names
                    .iter()
                    .all(|n| fields.contains_key(*n) == wanted.contains(n))
            };
            let ok = match op {
                "list" | "get" => {
                    exactly(&["root", "path"]) && has("root", false) && has("path", false)
                }
                "put" => {
                    exactly(&["root", "folder", "name", "bytes"])
                        && has("root", false)
                        && has("folder", false)
                        && has("name", false)
                        && has("bytes", true)
                }
                _ => false,
            };
            let line = serde_json::Value::Object(fields.clone()).to_string();
            let got = served.request(line.as_bytes());
            let text = |name: &str| fields[name].as_str().unwrap().to_string();
            let want = |r: Root| match op {
                "list" => Request::List {
                    root: r,
                    path: text("path"),
                },
                "get" => Request::Get {
                    root: r,
                    path: text("path"),
                },
                _ => Request::Put {
                    root: r,
                    folder: text("folder"),
                    name: text("name"),
                    len: fields["bytes"].as_u64().unwrap(),
                },
            };
            match (got, ok) {
                (Ok(request), true) => assert_eq!(request, want(Root(root.0.clone())), "{line}"),
                (Err(r), false) => assert_eq!(r.status, 400, "{line}"),
                (got @ Ok(_), false) | (got @ Err(_), true) => panic!("{line}: {got:?}"),
            }
        }
        let list = json!({ "op": "list", "root": root.text(), "path": "" }).to_string();
        for line in [list.clone(), "not json\n".into(), "{}\n".into()] {
            let mut out = Vec::new();
            assert_eq!(serve(&served, &mut line.as_bytes(), &mut out), 1, "{line}");
            assert_eq!(first_line(&out)["status"], 400, "{line}");
        }
        let mut out = Vec::new();
        assert_eq!(
            serve(&served, &mut format!("{list}\n").as_bytes(), &mut out),
            0
        );
    }

    /// The command line is `serve` and one `--allow` or more, in either spelling, each a
    /// folder, and nothing else; each folder is taken by its real path. Over generated
    /// command lines (the verb or another, flags of each spelling, folders real, through a
    /// link, missing or a file, unknown flags, a flag at the end without its value), against
    /// that grammar written apart.
    #[test]
    fn the_command_line_names_the_folders_served() {
        let top = Scratch::new("allow");
        std::fs::create_dir(top.0.join("a=b")).unwrap();
        std::fs::create_dir(top.0.join("--c")).unwrap();
        std::fs::write(top.0.join("file"), b"x").unwrap();
        std::os::unix::fs::symlink(top.0.join("a=b"), top.0.join("link")).unwrap();
        let dirs: [(String, Option<PathBuf>); 5] = [
            (format!("{}/a=b", top.text()), Some(top.0.join("a=b"))),
            (format!("{}/--c", top.text()), Some(top.0.join("--c"))),
            (format!("{}/link", top.text()), Some(top.0.join("a=b"))),
            (format!("{}/none", top.text()), None),
            (format!("{}/file", top.text()), None),
        ];
        let mut rng = crate::xorshift::Xorshift::new(0x510e_527f_ade6_82d1);
        for _ in 0..5_000 {
            let verb = ["serve", "list", "--allow"][rng.below(3) as usize];
            let mut args = vec![verb.to_string()];
            let mut ok = verb == "serve";
            let mut want = Vec::new();
            for _ in 0..rng.below(4) {
                let (dir, real) = &dirs[rng.below(dirs.len() as u64) as usize];
                match rng.below(5) {
                    0 => {
                        args.extend(["--root".to_string(), dir.clone()]);
                        ok = false;
                    }
                    1 | 2 => args.push(format!("--allow={dir}")),
                    3.. => args.extend(["--allow".to_string(), dir.clone()]),
                }
                match real {
                    Some(real) => want.push(real.clone()),
                    None => ok = false,
                }
            }
            if rng.below(8) == 0 {
                args.push("--allow".into());
                ok = false;
            }
            let want = (ok && !want.is_empty()).then_some(want);
            match (parse(&args), want) {
                (Ok(Allowed(got)), Some(w)) => assert_eq!(got, w, "{args:?}"),
                (Err(_), None) => {}
                (got, w) => panic!("{args:?}: {got:?}, wanted {w:?}"),
            }
        }
    }

    /// A time is the milliseconds since 1970 began, before it negative, and an entry is
    /// listed with its own: over generated times either side of 1970, read back as they
    /// were made, and a file set to one of them listed with it.
    #[test]
    fn a_time_is_its_milliseconds_since_1970_either_side() {
        let root = Scratch::new("time");
        let mut rng = crate::xorshift::Xorshift::new(0x510e_527f_ade6_82d1);
        for i in 0..2_000u32 {
            // Whole milliseconds, up to some 35 years either way.
            let ms = rng.below(1 << 40);
            let d = std::time::Duration::from_millis(ms);
            let signed = i64::try_from(ms).unwrap();
            assert_eq!(millis(UNIX_EPOCH + d), signed);
            assert_eq!(millis(UNIX_EPOCH - d), -signed);
            if i % 100 == 0 {
                let name = format!("t{i}");
                let file = std::fs::File::create(root.0.join(&name)).unwrap();
                let (at, want) = match i % 200 {
                    0 => (UNIX_EPOCH - d, -signed),
                    1.. => (UNIX_EPOCH + d, signed),
                };
                file.set_modified(at).unwrap();
                let listed = list(&root.0, "").unwrap();
                let entry = listed.entries.iter().find(|e| e.name == name).unwrap();
                assert_eq!(entry.mtime, want, "{name}");
            }
        }
    }

    /// A folder zipped reads back, with the zip crate's own reader, as exactly the same
    /// tree: every folder (empty ones too) and every file under the top name, with its
    /// bytes. Over generated trees (names of ASCII and of other scripts, nesting, empty
    /// files, files of one repeated byte, of noise, and of either under a name that is
    /// stored whole), against the tree as it was generated.
    #[test]
    fn a_folder_zipped_reads_back_as_the_same_tree() {
        use std::collections::BTreeMap;
        use std::io::Read;
        const PARTS: [&str; 8] = ["a", "Z9", "é", "日本", "ж", "ü-ß", "😀", " x y"];
        const EXTS: [&str; 4] = ["", ".txt", ".zip", ".GZ"];
        let mut rng = crate::xorshift::Xorshift::new(0x3c6e_f372_fe94_f82b);
        for case in 0..25 {
            let root = Scratch::new(&format!("zip{case}"));
            let top = format!("{}-top", PARTS[rng.below(8) as usize]);
            let base = root.0.join("src");
            std::fs::create_dir_all(&base).unwrap();
            // The expected tree: a folder is `None`, a file its bytes.
            let mut want: BTreeMap<String, Option<Vec<u8>>> = BTreeMap::new();
            want.insert(format!("{top}/"), None);
            let mut dirs = vec![(base.clone(), format!("{top}/"))];
            let mut n = 0;
            for _ in 0..rng.range(1, 40) {
                let (at, rel) = dirs[rng.below(dirs.len() as u64) as usize].clone();
                // The index keeps names apart, whatever the file system folds together.
                n += 1;
                let name = format!(
                    "{}{}-{n}{}",
                    PARTS[rng.below(8) as usize],
                    PARTS[rng.below(8) as usize],
                    EXTS[rng.below(4) as usize]
                );
                if rng.below(4) == 0 {
                    std::fs::create_dir(at.join(&name)).unwrap();
                    want.insert(format!("{rel}{name}/"), None);
                    dirs.push((at.join(&name), format!("{rel}{name}/")));
                    continue;
                }
                let len = match rng.below(4) {
                    0 => 0,
                    1 => rng.below(100),
                    2.. => rng.below(150_000),
                } as usize;
                let body: Vec<u8> = if rng.below(2) == 0 {
                    let byte = rng.below(256) as u8;
                    vec![byte; len]
                } else {
                    (0..len).map(|_| rng.below(256) as u8).collect()
                };
                std::fs::write(at.join(&name), &body).unwrap();
                want.insert(format!("{rel}{name}"), Some(body));
            }
            let mut zipped = Vec::new();
            write_zip(&base, &top, &mut zipped).unwrap();
            let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zipped)).unwrap();
            let mut got: BTreeMap<String, Option<Vec<u8>>> = BTreeMap::new();
            for i in 0..archive.len() {
                let mut entry = archive.by_index(i).unwrap();
                let name = entry.name().unwrap().into_owned();
                let body = if entry.is_dir() {
                    None
                } else {
                    let mut b = Vec::new();
                    entry.read_to_end(&mut b).unwrap();
                    Some(b)
                };
                assert!(got.insert(name, body).is_none(), "an entry twice");
            }
            assert!(got == want, "case {case}: the tree read back differs");
        }
    }
}
