//! Daemon session transport: Unix domain sockets (`$RUNTIME/control` and
//! `$RUNTIME/lane-stream`), `skiff attach`, local queries (`Opening`/`Answer`), and
//! single-seat control/lane handling over `crate::protocol`.

pub mod attach;
pub mod control;
pub(crate) mod lane;
pub mod link;
mod listen;
pub mod query;
pub mod sender;
#[cfg(test)]
mod tests;

use crate::seat::Desk;
use std::path::PathBuf;
use std::sync::Arc;

/// Trusted runtime directory (`--runtime`) holding the daemon's sockets and keymap file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Runtime(PathBuf);

/// Why a runtime folder is refused.
#[derive(Debug, PartialEq, Eq)]
pub enum Untrusted {
    Unread(String),
    NotAFolder,
    NotOurs(u32),
    OthersWrite(u32),
}

impl std::fmt::Display for Untrusted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Untrusted::Unread(e) => write!(f, "{e}"),
            Untrusted::NotAFolder => write!(f, "not a folder"),
            Untrusted::NotOurs(uid) => write!(f, "owned by uid {uid}, not this user"),
            Untrusted::OthersWrite(mode) => write!(f, "mode {mode:o}: others may write in it"),
        }
    }
}

impl Runtime {
    /// Validates `dir` (without following symlinks) as a directory owned by this user and
    /// neither group-writable nor world-writable (`mode & 0o022 == 0`).
    pub fn open(dir: PathBuf) -> Result<Runtime, Untrusted> {
        use std::os::unix::fs::MetadataExt;
        let md = std::fs::symlink_metadata(&dir).map_err(|e| Untrusted::Unread(e.to_string()))?;
        // SAFETY: getuid has no failure mode and reads no memory.
        let me = unsafe { libc::getuid() };
        if !md.is_dir() {
            return Err(Untrusted::NotAFolder);
        }
        if md.uid() != me {
            return Err(Untrusted::NotOurs(md.uid()));
        }
        if md.mode() & 0o022 != 0 {
            return Err(Untrusted::OthersWrite(md.mode() & 0o7777));
        }
        Ok(Runtime(dir))
    }

    pub fn sockets(&self) -> Sockets {
        Sockets {
            control: self.control(),
            lane: self.0.join("lane-stream"),
        }
    }

    pub fn control(&self) -> PathBuf {
        self.0.join("control")
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn keymap(&self) -> PathBuf {
        self.0.join("keymap")
    }
}

/// Writes `bytes` to `path` with strict `0600` permissions without following symlinks.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub fn private_file(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    f.write_all(bytes)
}

/// The daemon's two Unix sockets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sockets {
    pub control: PathBuf,
    pub lane: PathBuf,
}

impl Sockets {
    /// Unlinks both socket paths cleanly on graceful shutdown, ignoring missing files.
    pub fn unlink(&self) {
        for path in [&self.control, &self.lane] {
            if let Err(e) = std::fs::remove_file(path) {
                if e.kind() != std::io::ErrorKind::NotFound {
                    log::warn!("failed to unlink {}: {e}", path.display());
                }
            }
        }
    }
}

/// Binds both Unix sockets and serves sessions and queries until the daemon exits.
pub async fn serve(sockets: &Sockets, desk: Arc<Desk>) -> Result<(), listen::Unbound> {
    let control = listen::control(&sockets.control)?;
    let lane = listen::lane(&sockets.lane)?;
    log::info!(
        "serving sessions at {}, the lane at {}",
        sockets.control.display(),
        sockets.lane.display()
    );
    tokio::spawn(lane::lanes(lane, desk.clone()));
    control::serve(control, desk).await;
    Ok(())
}
