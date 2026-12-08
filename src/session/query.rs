//! What a control connection is: its first message says, before the daemon says anything.
//! `voxl attach` opens a session; `voxl stats`, `voxl screenshot` and `voxl open` ask a
//! query, which is answered once, on the same connection, and closed. A query never gets a
//! capability and never reaches a lane: it is not a session.
//!
//! An opening is one tag byte; for an open, its link's text, to the end of its asker's
//! stream. An answer is one byte, `0` and what was asked (JSON, a PNG, nothing for an
//! open), or `1` and the reason it was refused, in UTF-8; then the connection closes.

use super::control::Daemon;
use crate::hub::Hub;
use crate::wire::Byte;
#[cfg(target_os = "linux")]
use std::path::Path;
use std::sync::Arc;
#[cfg(target_os = "linux")]
use tokio::io::AsyncWrite;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::sync::oneshot;

/// The screen as captured (BGRX, 4 bytes a pixel, rows packed), for a screenshot.
pub struct Snapshot {
    pub width: usize,
    pub height: usize,
    pub bgrx: Vec<u8>,
}

impl Snapshot {
    /// RGB (8 bits per channel), exactly as on screen.
    fn to_rgb(&self) -> Vec<u8> {
        let mut out = vec![0u8; self.width * self.height * 3];
        let (rgb, bgrx) = (out.as_chunks_mut::<3>().0, self.bgrx.as_chunks::<4>().0);
        for (o, [b, g, r, _]) in rgb.iter_mut().zip(bgrx) {
            *o = [*r, *g, *b];
        }
        out
    }

    /// As a PNG.
    pub fn png(&self) -> Result<Vec<u8>, String> {
        let (w, h) = (self.width as u32, self.height as u32);
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::Fast);
        enc.write_header()
            .and_then(|mut w| w.write_image_data(&self.to_rgb()))
            .map_err(|e| e.to_string())?;
        Ok(out)
    }
}

/// The screen now, as a PNG: the capture thread copies it at its next look, and the PNG
/// is made off that thread.
pub async fn screenshot(hub: &Hub) -> Result<Vec<u8>, String> {
    let (tx, rx) = oneshot::channel();
    hub.snapshots.lock().push(tx);
    hub.wake();
    let shot = rx.await.map_err(|_| "the capture has ended".to_string())?;
    tokio::task::spawn_blocking(move || shot.png())
        .await
        .map_err(|e| e.to_string())?
}

/// What a control connection is.
#[derive(Clone, Debug, PartialEq)]
pub enum Opening {
    /// A session: `voxl attach`.
    Session,
    Query(Query),
}

/// A query: asked once, answered once.
#[derive(Clone, Debug, PartialEq)]
pub enum Query {
    /// The pipeline's counts and each client's state, as JSON: `voxl stats`.
    Stats,
    /// The screen as a PNG: `voxl screenshot`.
    Screenshot,
    /// The link handed to every viewer attached: `voxl open`. It is refused when none is.
    Open(crate::open::Link),
}

/// An opening's first byte: what the connection is.
#[derive(Clone, Copy)]
enum Kind {
    Session,
    Stats,
    Screenshot,
    Open,
}

impl Byte for Kind {
    const ALL: &'static [Kind] = &[Kind::Session, Kind::Stats, Kind::Screenshot, Kind::Open];

    fn byte(self) -> u8 {
        match self {
            Kind::Session => 1,
            Kind::Stats => 2,
            Kind::Screenshot => 3,
            Kind::Open => 5,
        }
    }
}

/// Why bytes are no opening.
#[derive(Debug, PartialEq)]
pub enum NoOpening {
    /// The connection ended first.
    Ended,
    /// No opening has this tag.
    Tag(u8),
    /// An open whose link is none.
    Link(crate::open::Refused),
}

impl Opening {
    /// Its bytes, as its asker writes them.
    pub fn bytes(&self) -> Vec<u8> {
        match self {
            Opening::Session => vec![Kind::Session.byte()],
            Opening::Query(Query::Stats) => vec![Kind::Stats.byte()],
            Opening::Query(Query::Screenshot) => vec![Kind::Screenshot.byte()],
            Opening::Query(Query::Open(link)) => {
                [&[Kind::Open.byte()][..], link.text().as_bytes()].concat()
            }
        }
    }

    /// Reads one from the front of `r`, taking exactly its bytes and nothing after them.
    pub async fn read(r: &mut (impl AsyncRead + Unpin)) -> Result<Opening, NoOpening> {
        let mut b = [0u8; 1];
        r.read_exact(&mut b).await.map_err(|_| NoOpening::Ended)?;
        let kind = b[0];
        match Kind::of(kind).ok_or(NoOpening::Tag(kind))? {
            Kind::Session => Ok(Opening::Session),
            Kind::Stats => Ok(Opening::Query(Query::Stats)),
            Kind::Screenshot => Ok(Opening::Query(Query::Screenshot)),
            Kind::Open => {
                let mut link = Vec::new();
                r.read_to_end(&mut link)
                    .await
                    .map_err(|_| NoOpening::Ended)?;
                crate::open::Link::parse(&link)
                    .map(|l| Opening::Query(Query::Open(l)))
                    .map_err(NoOpening::Link)
            }
        }
    }
}

/// An answer's first byte: whether the query was answered, or why not follows.
#[derive(Clone, Copy)]
enum Answer {
    Answered,
    Refused,
}

impl Byte for Answer {
    const ALL: &'static [Answer] = &[Answer::Answered, Answer::Refused];

    fn byte(self) -> u8 {
        match self {
            Answer::Answered => 0,
            Answer::Refused => 1,
        }
    }
}

/// Answers `query` on its connection, then closes it.
pub async fn answer(
    query: Query,
    _read: tokio::net::unix::OwnedReadHalf,
    mut write: tokio::net::unix::OwnedWriteHalf,
    d: Arc<Daemon>,
) {
    let answer = match query {
        Query::Stats => Ok(d.hub.stats().to_string().into_bytes()),
        Query::Screenshot => screenshot(&d.hub).await,
        Query::Open(link) => match d.hub.open(&link) {
            0 => Err(format!("no viewer is attached to open {link}")),
            told => {
                log::info!("{link} handed to {told} viewer(s)");
                Ok(Vec::new())
            }
        },
    };
    let (tag, body) = match answer {
        Ok(body) => (Answer::Answered.byte(), body),
        Err(why) => (Answer::Refused.byte(), why.into_bytes()),
    };
    let written = async {
        write.write_all(&[tag]).await?;
        write.write_all(&body).await?;
        write.shutdown().await
    };
    if let Err(e) = written.await {
        log::info!("a query's asker left before its answer: {e}");
    }
}

#[cfg(target_os = "linux")]
/// Runs a query subcommand (`voxl stats|screenshot`) against the daemon's control
/// socket `control`: its answer on stdout, or the refusal on stderr and exit status 1.
pub fn run(query: Query, control: &Path) -> ! {
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("voxl: no runtime: {e}");
            std::process::exit(1)
        }
    };
    let status = rt.block_on(async {
        let socket = match tokio::net::UnixStream::connect(control).await {
            Ok(s) => s,
            Err(e) => {
                eprintln!("voxl: {}: {e}", control.display());
                return 1;
            }
        };
        match ask(query, socket, tokio::io::stdin(), tokio::io::stdout()).await {
            Ok(Asked::Answered) => 0,
            Ok(Asked::Refused(why)) => {
                eprintln!("voxl: {why}");
                1
            }
            Err(e) => {
                eprintln!("voxl: {e}");
                1
            }
        }
    });
    std::process::exit(status)
}

#[cfg(target_os = "linux")]
/// What came of a query.
#[derive(Debug, PartialEq)]
pub enum Asked {
    /// Its answer was written out.
    Answered,
    Refused(String),
}

#[cfg(target_os = "linux")]
/// Asks `query` on `socket`. The answer is copied to `output`.
pub async fn ask(
    query: Query,
    socket: tokio::net::UnixStream,
    _input: impl AsyncRead + Unpin + Send + 'static,
    mut output: impl AsyncWrite + Unpin,
) -> std::io::Result<Asked> {
    let (mut from, mut to) = socket.into_split();
    to.write_all(&Opening::Query(query.clone()).bytes()).await?;
    match query {
        // Its link ends with the stream.
        Query::Open(_) => to.shutdown().await?,
        Query::Stats | Query::Screenshot => {}
    }
    let mut tag = [0u8; 1];
    from.read_exact(&mut tag).await?;
    let [tag] = tag;
    let answer = Answer::of(tag).ok_or_else(|| {
        let what = format!("an answer that begins with {tag}: no answer does");
        std::io::Error::new(std::io::ErrorKind::InvalidData, what)
    })?;
    let asked = match answer {
        Answer::Answered => {
            tokio::io::copy(&mut from, &mut output).await?;
            output.flush().await?;
            Asked::Answered
        }
        Answer::Refused => {
            let mut why = Vec::new();
            from.read_to_end(&mut why).await?;
            Asked::Refused(String::from_utf8_lossy(&why).into_owned())
        }
    };
    Ok(asked)
}
