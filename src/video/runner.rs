//! Spawns the capture thread and handles seamless resolution rebuilds across any backend.

use super::capture::{build, capture_loop};
use super::{VideoConfig, VideoError};
use crate::backend::{CaptureFactory, Resize};
use crate::seat::Desk;
use std::sync::Arc;

/// Starts the video capture + encode pipeline using `factory` and `screen`.
pub fn spawn<F: CaptureFactory, R: Resize>(
    cfg: VideoConfig,
    desk: Arc<Desk>,
    mut factory: F,
    mut screen: R,
) -> Result<(), VideoError> {
    let (mut cap, mut coded) = build(&cfg, &desk, &mut factory)?;
    std::thread::Builder::new()
        .name("capture".into())
        .spawn(move || loop {
            if let Err(e) = capture_loop(&mut cap, coded, desk.clone(), &mut screen) {
                log::error!("capture loop ended: {e}");
                crate::logging::exit(1);
            }
            drop(cap);
            (cap, coded) = match build(&cfg, &desk, &mut factory) {
                Ok(built) => built,
                Err(e) => {
                    log::error!("video restart failed: {e}");
                    crate::logging::exit(1);
                }
            };
        })
        .map_err(|source| VideoError::Spawn {
            name: "capture",
            source,
        })?;
    Ok(())
}
