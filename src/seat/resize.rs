//! One display request follows the seated viewer up to the first key of the new
//! stream. Its final stages then belong to the lane that accepted that key.
//! Only transitions log. No timers, per-frame timestamps or wire changes.
use crate::protocol::DisplayWish;
use crate::session::link::Gate;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

#[derive(Clone, Copy)]
pub(crate) struct Request {
    pub wish: DisplayWish,
    id: u64,
    start: Instant,
}

impl Request {
    fn event(self, stage: &'static str, details: std::fmt::Arguments<'_>) {
        log::info!(
            "resize={} stage={stage} elapsed_us={} {details}",
            self.id,
            self.start.elapsed().as_micros()
        );
    }
}

/// The backend runs without the seat lock. Only the ticket that went into
/// Applying may publish its result, even if a newer wish has identical size.
#[derive(Default)]
pub(crate) enum Progress {
    #[default]
    Idle,
    Requested(Request),
    Applying(Request),
    Rebuilding(Request),
    AwaitKey(Request),
    Encoding(Request, u32),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Unchanged,
    Rebuild,
    Failed,
}

impl Progress {
    pub fn request(&mut self, wish: DisplayWish) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        self.stop("superseded");
        let req = Request {
            wish,
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            start: Instant::now(),
        };
        req.event(
            "request",
            format_args!(
                "size={}x{} scale_120={}",
                wish.width(),
                wish.height(),
                wish.scale_120()
            ),
        );
        *self = Self::Requested(req);
    }

    pub fn begin(&mut self) -> Option<Request> {
        let Self::Requested(req) = *self else {
            return None;
        };
        *self = Self::Applying(req);
        req.event("applying", format_args!(""));
        Some(req)
    }

    pub fn applied(&mut self, request: Request, mode: Mode) {
        let Self::Applying(req) = *self else { return };
        if req.id != request.id {
            return;
        }
        match mode {
            Mode::Rebuild => {
                req.event("rebuilding", format_args!(""));
                *self = Self::Rebuilding(req);
            }
            Mode::Unchanged => self.stop("unchanged"),
            Mode::Failed => self.stop("failed"),
        }
    }

    pub fn rebuilt(&mut self, gate: Option<Gate>) {
        if let Self::Rebuilding(req) = *self {
            let gate = match gate {
                Some(Gate::Open) => "open",
                Some(Gate::Late) => "late",
                None => "no_viewer",
            };
            req.event("ready", format_args!("gate={gate}"));
            *self = Self::AwaitKey(req);
        }
    }

    pub fn planned(&mut self, version: u32) {
        // Resynchronization can replace a promised key while it encodes.
        // Only the version that reaches this viewer may complete the trace.
        if let Self::AwaitKey(req) | Self::Encoding(req, _) = *self {
            req.event("key", format_args!("version={version}"));
            *self = Self::Encoding(req, version);
        }
    }

    pub fn queued(&mut self, version: u32, ahead: usize) -> Option<Delivery> {
        let Self::Encoding(req, expected) = *self else {
            return None;
        };
        if expected != version {
            return None;
        }
        *self = Self::Idle;
        req.event("queued", format_args!("version={version} ahead={ahead}"));
        Some(Delivery {
            req,
            version,
            state: Write::Queued { ahead },
        })
    }

    pub fn stop(&mut self, reason: &'static str) {
        match std::mem::take(self) {
            Self::Idle => {}
            Self::Requested(r)
            | Self::Applying(r)
            | Self::Rebuilding(r)
            | Self::AwaitKey(r)
            | Self::Encoding(r, _) => {
                r.event(reason, format_args!(""));
            }
        }
    }
}

pub(crate) struct Delivery {
    req: Request,
    pub version: u32,
    state: Write,
}

enum Write {
    Queued { ahead: usize },
    Sent,
}

impl Delivery {
    /// Only full socket writes advance the FIFO. An older partially written
    /// frame still counts as one entry ahead of the key.
    pub fn written(&mut self) {
        if let Write::Queued { ahead } = &mut self.state {
            if *ahead > 0 {
                *ahead -= 1;
            } else {
                self.state = Write::Sent;
                self.req
                    .event("sent", format_args!("version={}", self.version));
            }
        }
    }

    #[cfg(test)]
    pub fn sent(&self) -> bool {
        matches!(self.state, Write::Sent)
    }

    pub fn took(self) {
        self.finish(match self.state {
            Write::Sent => "took",
            Write::Queued { .. } => "early_took",
        });
    }

    pub fn finish(&self, reason: &'static str) {
        self.req
            .event(reason, format_args!("version={}", self.version));
    }
}
