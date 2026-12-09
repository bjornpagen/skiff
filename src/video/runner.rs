//! Spawns the Linux capture thread and handles seamless resolution rebuilds.

use super::capture::{build, capture_loop};
use super::VideoConfig;
use crate::seat::Desk;
use std::sync::Arc;

/// Starts the video capture + encode pipeline against `screen`.
pub fn spawn(
    cfg: VideoConfig,
    desk: Arc<Desk>,
    mut screen: crate::x11::Screen,
) -> Result<(), String> {
    let (mut cap, mut coded) = build(&cfg, &desk)?;
    std::thread::Builder::new()
        .name("capture".into())
        .spawn(move || loop {
            if let Err(e) = capture_loop(&mut cap, coded, desk.clone(), &mut screen) {
                log::error!("capture loop ended: {e}");
                crate::logging::exit(1);
            }
            drop(cap);
            (cap, coded) = match build(&cfg, &desk) {
                Ok(built) => built,
                Err(e) => {
                    log::error!("video restart failed: {e}");
                    crate::logging::exit(1);
                }
            };
        })
        .map_err(|e| format!("no capture thread: {e}"))?;
    Ok(())
}
