//! Local control-socket queries (`skiff stats`, `skiff screenshot`, `skiff open`) using
//! protobuf `Opening` / `Answer` messages over varint framing.

use crate::backend::sanitize_origin_title;
use crate::protocol::{
    Answer, Failure, Framer, OpenTarget, Opening, Png, StatsJson, SurfaceAction, SurfaceShow, Told,
    WireMessage as _,
};
use crate::seat::{Desk, OpenDelivery};
use std::path::Path;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::oneshot;

/// Packed BGRX screen capture (`width * 4` bytes/row) used to encode PNG screenshots.
pub struct Snapshot {
    pub width: usize,
    pub height: usize,
    pub bgrx: Vec<u8>,
}

impl Snapshot {
    fn to_rgb(&self) -> Vec<u8> {
        let mut out = vec![0u8; self.width * self.height * 3];
        let (rgb, bgrx) = (out.as_chunks_mut::<3>().0, self.bgrx.as_chunks::<4>().0);
        for (o, [b, g, r, _]) in rgb.iter_mut().zip(bgrx) {
            *o = [*r, *g, *b];
        }
        out
    }

    pub fn png(&self) -> Result<Vec<u8>, png::EncodingError> {
        let (w, h) = (self.width as u32, self.height as u32);
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::Fast);
        enc.write_header()
            .and_then(|mut w| w.write_image_data(&self.to_rgb()))?;
        Ok(out)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ScreenshotError {
    #[error("the capture has ended")]
    CaptureEnded(#[from] oneshot::error::RecvError),
    #[error("{0}")]
    Task(#[from] tokio::task::JoinError),
    #[error("{0}")]
    Encode(#[from] png::EncodingError),
    #[error("{0}")]
    Protocol(#[from] crate::protocol::ProtocolError),
}

/// Captures one screenshot off the capture thread and encodes it as PNG on a blocking task.
pub async fn screenshot(desk: &Desk) -> Result<Png, ScreenshotError> {
    let (tx, rx) = oneshot::channel();
    desk.snapshots.lock().push(tx);
    desk.wake();
    let shot = rx.await?;
    let bytes = tokio::task::spawn_blocking(move || shot.png()).await??;
    Ok(Png::new(bytes)?)
}

fn failure(error: impl std::fmt::Display) -> Failure {
    let trimmed: String = error.to_string().chars().take(Failure::MAX_LEN).collect();
    Failure::new(if trimmed.is_empty() {
        "query failed".to_string()
    } else {
        trimmed
    })
    .expect("non-empty bounded failure")
}

/// Answers one non-`Join` [`Opening`] on `write` with a single varint-framed [`Answer`].
pub async fn answer(
    opening: Opening,
    mut write: tokio::net::unix::OwnedWriteHalf,
    desk: Arc<Desk>,
) {
    let reply = match opening {
        Opening::Stats => match StatsJson::new(desk.stats().to_string()) {
            Ok(json) => Answer::StatsJson(json),
            Err(e) => Answer::Failed(failure(e)),
        },
        Opening::Screenshot => match screenshot(&desk).await {
            Ok(png) => Answer::Png(png),
            Err(e) => Answer::Failed(failure(e)),
        },
        Opening::Open(target) => {
            let viewer_target = match target {
                OpenTarget::External(url) => OpenTarget::External(url),
                OpenTarget::Surface(SurfaceAction::Dismiss) => {
                    OpenTarget::Surface(SurfaceAction::Dismiss)
                }
                OpenTarget::Surface(SurfaceAction::Show(show)) => {
                    let resolved = show
                        .target()
                        .and_then(|raw_win| desk.resolve_surface_origin(raw_win));
                    let viewer_show = match resolved {
                        Some(resolved) => {
                            let token = desk.register_surface_target(resolved.native_id);
                            let origin = resolved.title.as_deref().and_then(sanitize_origin_title);
                            SurfaceShow::new(show.into_url(), Some(token), origin)
                                .expect("sanitized origin title always satisfies SurfaceShow")
                        }
                        None => SurfaceShow::url_only(show.into_url()),
                    };
                    OpenTarget::Surface(SurfaceAction::Show(viewer_show))
                }
            };
            let delivery = desk.open_target(viewer_target.clone());
            match delivery {
                OpenDelivery::Seated => match &viewer_target {
                    OpenTarget::External(url) => {
                        log::info!("opened external {} on seated viewer", url.as_str());
                    }
                    OpenTarget::Surface(SurfaceAction::Show(show)) => {
                        match (show.target(), show.origin()) {
                            (Some(token), Some(origin)) => log::info!(
                                "opened surface {} on seated viewer (target={token}, origin={origin})",
                                show.url().as_str()
                            ),
                            (Some(token), None) => log::info!(
                                "opened surface {} on seated viewer (target={token})",
                                show.url().as_str()
                            ),
                            (None, _) => log::info!(
                                "opened surface {} on seated viewer",
                                show.url().as_str()
                            ),
                        }
                    }
                    OpenTarget::Surface(SurfaceAction::Dismiss) => {
                        log::info!("dismissed surface on seated viewer");
                    }
                },
                OpenDelivery::Queued { pending } => {
                    if let OpenTarget::Surface(SurfaceAction::Show(show)) = &viewer_target {
                        match (show.target(), show.origin()) {
                            (Some(token), Some(origin)) => log::info!(
                                "queued surface {} for next viewer (pending={pending}, target={token}, origin={origin})",
                                show.url().as_str()
                            ),
                            (Some(token), None) => log::info!(
                                "queued surface {} for next viewer (pending={pending}, target={token})",
                                show.url().as_str()
                            ),
                            (None, _) => log::info!(
                                "queued surface {} for next viewer (pending={pending})",
                                show.url().as_str()
                            ),
                        }
                    }
                }
                OpenDelivery::ClearedPending { cleared } => {
                    log::info!("cleared {cleared} queued surface(s) while seat empty");
                }
                OpenDelivery::Nobody => {}
            }
            Answer::Told(delivery.into_told())
        }
        Opening::Join => unreachable!("Opening::Join is handled as a session"),
    };

    let bytes = match reply.encode_framed() {
        Ok(b) => b,
        Err(e) => Answer::Failed(failure(e))
            .encode_framed()
            .expect("small Answer::Failed always fits"),
    };
    let written = async {
        write.write_all(&bytes).await?;
        write.flush().await?;
        write.shutdown().await
    };
    if let Err(e) = written.await {
        log::info!("a query's asker left before its answer: {e}");
    }
}

/// Runs `skiff stats`, `skiff screenshot`, or `skiff open` against `$RUNTIME/control`.
pub fn run(opening: Opening, control: &Path) -> ! {
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("skiff: no runtime: {e}");
            std::process::exit(1)
        }
    };
    let code = rt.block_on(async {
        let socket = match tokio::net::UnixStream::connect(control).await {
            Ok(s) => s,
            Err(e) => {
                eprintln!("skiff: {}: {e}", control.display());
                return 1;
            }
        };
        match ask(opening, socket, tokio::io::stdout()).await {
            Ok(Asked::Answered) => 0,
            Ok(Asked::Refused(why)) => {
                eprintln!("skiff: {why}");
                1
            }
            Err(e) => {
                eprintln!("skiff: {e}");
                1
            }
        }
    });
    std::process::exit(code)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Asked {
    Answered,
    Refused(QueryRefusal),
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum QueryRefusal {
    #[error("no viewer is attached to open the target")]
    Nobody,
    #[error("{}", .0.detail())]
    Daemon(Failure),
}

pub async fn ask(
    opening: Opening,
    socket: tokio::net::UnixStream,
    mut output: impl AsyncWrite + Unpin,
) -> std::io::Result<Asked> {
    let (mut from, mut to) = socket.into_split();
    let req = opening
        .encode_framed()
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    to.write_all(&req).await?;
    to.shutdown().await?;

    let mut framer = Framer::new();
    let mut buf = [0u8; 64 << 10];
    let answer = loop {
        match framer.next_frame() {
            Ok(Some(payload)) => {
                break Answer::decode_typed(payload)
                    .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
            }
            Ok(None) => {}
            Err(e) => {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, e));
            }
        }
        let n = from.read(&mut buf).await?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "control socket closed before Answer",
            ));
        }
        framer.push(&buf[..n]);
    };

    match (opening, answer) {
        (Opening::Stats, Answer::StatsJson(json)) => {
            output.write_all(json.as_str().as_bytes()).await?;
            output.flush().await?;
            Ok(Asked::Answered)
        }
        (Opening::Screenshot, Answer::Png(png)) => {
            output.write_all(png.as_bytes()).await?;
            output.flush().await?;
            Ok(Asked::Answered)
        }
        (Opening::Open(_), Answer::Told(Told::Viewer)) => Ok(Asked::Answered),
        (Opening::Open(_), Answer::Told(Told::Nobody)) => Ok(Asked::Refused(QueryRefusal::Nobody)),
        (_, Answer::Failed(f)) => Ok(Asked::Refused(QueryRefusal::Daemon(f))),
        (
            Opening::Stats | Opening::Screenshot | Opening::Open(_) | Opening::Join,
            Answer::StatsJson(_) | Answer::Png(_) | Answer::Told(_),
        ) => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "daemon returned mismatched Answer variant for Opening",
        )),
    }
}
