//! Spawning `ssh -T -e none -o BatchMode=yes -- <destination> skiff attach [--runtime=DIR]`
//! for a relay session's control stream.
//!
//! `skiff attach` itself writes `Opening::Join` on the daemon's local control socket before
//! splicing stdin/stdout, so this stream speaks pure varint-framed `Up` / `Down` from byte 0.

use super::session::{Control, ControlStage};
use super::ws::failure;
use crate::protocol::RelayEnded;
use std::fmt;
use std::process::{ExitStatus, Stdio};
use tokio::io::AsyncReadExt;
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

/// The `--ssh` destination word: printable ASCII, non-empty, never starting with `-`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Destination(String);

impl Destination {
    pub fn parse(v: &str) -> Result<Destination, String> {
        let valid = !v.is_empty() && !v.starts_with('-') && v.chars().all(|c| c.is_ascii_graphic());
        match valid {
            true => Ok(Destination(v.to_string())),
            false => Err(format!(
                "--ssh {v:?}: not an ssh destination (one word of printable ASCII, not starting with -)"
            )),
        }
    }
}

impl fmt::Display for Destination {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A remote daemon runtime directory (`--runtime`): non-empty path without control characters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Runtime(String);

impl Runtime {
    pub fn parse(v: &str) -> Result<Runtime, String> {
        if v.is_empty() {
            return Err("--runtime \"\": not a folder's path".to_string());
        }
        if v.chars().any(char::is_control) {
            return Err(format!("--runtime {v:?}: contains control characters"));
        }
        Ok(Runtime(v.to_string()))
    }

    /// `--runtime=<dir>` works even when `<dir>` begins with `--`.
    fn flag(&self) -> String {
        format!("--runtime={}", self.0)
    }
}

/// Which daemon on the remote host `skiff attach` connects to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Daemon {
    Default,
    In(Runtime),
}

/// Exit status ssh(1) uses when the transport or authentication itself failed.
const SSH_FAILED: i32 = 255;

/// Classification of an `ssh` exit before the remote control stream sent any `Down` message.
#[derive(Debug, PartialEq, Eq)]
pub enum Unopened {
    /// Exit status 255: no active ssh master connection ("door") to ride.
    NoDoor,
    /// Any other exit status or signal termination.
    Exited(ExitStatus),
}

impl Unopened {
    pub fn of(status: ExitStatus) -> Unopened {
        match status.code() {
            Some(SSH_FAILED) => Unopened::NoDoor,
            Some(i32::MIN..SSH_FAILED | SSH_FAILED..) | None => Unopened::Exited(status),
        }
    }
}

/// Quotes one argument for a POSIX login shell using single quotes.
fn quote(arg: &str) -> String {
    format!("'{}'", arg.replace('\'', r"'\''"))
}

/// Formats `skiff <args...>` as one shell command string passed to `ssh`.
pub(super) fn line(args: &[&str]) -> String {
    let mut out = String::from("skiff");
    for arg in args {
        out.push(' ');
        out.push_str(&quote(arg));
    }
    out
}

/// Arguments passed to `skiff` on the remote host.
pub(super) fn attach_args(daemon: &Daemon) -> Vec<String> {
    match daemon {
        Daemon::Default => vec!["attach".to_string()],
        Daemon::In(runtime) => vec!["attach".to_string(), runtime.flag()],
    }
}

/// Spawns `ssh -T -e none -o BatchMode=yes -- <to> skiff attach [--runtime=DIR]` with piped
/// stdin/stdout and inherited stderr.
pub fn attach(to: &Destination, daemon: &Daemon) -> std::io::Result<(SshControl, ChildStdin)> {
    let args = attach_args(daemon);
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut cmd = Command::new("ssh");
    cmd.args(["-T", "-e", "none", "-o", "BatchMode=yes", "--"])
        .arg(&to.0)
        .arg(line(&refs))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true);
    let mut child = cmd.spawn()?;
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Err(std::io::Error::other("ssh gave no stdin or stdout"));
    };
    Ok((SshControl { stdout, child }, stdin))
}

/// Control stream backed by a spawned `ssh ... skiff attach` child process.
pub struct SshControl {
    stdout: ChildStdout,
    child: Child,
}

impl SshControl {
    async fn wait_status(&mut self) -> Result<ExitStatus, std::io::Error> {
        self.child.wait().await
    }
}

impl Control for SshControl {
    async fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.stdout.read(buf).await
    }

    async fn on_eof(&mut self, stage: ControlStage) -> RelayEnded {
        match (stage, self.wait_status().await) {
            (ControlStage::Unopened, Ok(status)) => match Unopened::of(status) {
                Unopened::NoDoor => RelayEnded::NoDoor,
                Unopened::Exited(s) => RelayEnded::Ssh(failure(format!("ssh exited ({s})"))),
            },
            (ControlStage::Unopened, Err(e)) => {
                RelayEnded::Ssh(failure(format!("waiting for ssh: {e}")))
            }
            (ControlStage::Opened, Ok(status)) => {
                RelayEnded::ControlEnded(failure(format!("ssh exited ({status})")))
            }
            (ControlStage::Opened, Err(e)) => {
                RelayEnded::ControlEnded(failure(format!("waiting for ssh: {e}")))
            }
        }
    }

    async fn on_read_error(&mut self, stage: ControlStage, err: std::io::Error) -> RelayEnded {
        match stage {
            ControlStage::Unopened => RelayEnded::Ssh(failure(format!("reading ssh: {err}"))),
            ControlStage::Opened => {
                RelayEnded::ControlEnded(failure(format!("reading control stream: {err}")))
            }
        }
    }

    async fn on_write_error(&mut self, stage: ControlStage, err: std::io::Error) -> RelayEnded {
        match stage {
            ControlStage::Unopened => match self.child.try_wait() {
                Ok(Some(status)) => match Unopened::of(status) {
                    Unopened::NoDoor => RelayEnded::NoDoor,
                    Unopened::Exited(s) => RelayEnded::Ssh(failure(format!("ssh exited ({s})"))),
                },
                Ok(None) | Err(_) => RelayEnded::Ssh(failure(format!("writing to ssh: {err}"))),
            },
            ControlStage::Opened => {
                RelayEnded::ControlEnded(failure(format!("writing to control stream: {err}")))
            }
        }
    }
}

#[cfg(test)]
impl Runtime {
    pub(super) fn as_str(&self) -> &str {
        &self.0
    }
}
