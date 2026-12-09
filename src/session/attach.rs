//! `voxl attach`: connects to `$RUNTIME/control`, writes varint-framed `Opening::Join`
//! itself, and only then splices stdin/stdout.
//!
//! Because `voxl attach` owns `Opening::Join`, remote viewers speak pure `Down`/`Up`
//! from byte 0 and can never issue local queries (`stats`, `screenshot`, `open`).

use crate::protocol::{Opening, WireMessage as _};
#[cfg(target_os = "linux")]
use std::path::Path;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};

#[cfg(target_os = "linux")]
/// Runs `voxl attach` against the daemon control socket `control` and exits.
pub fn run(control: &Path) -> ! {
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("voxl attach: no runtime: {e}");
            std::process::exit(1)
        }
    };
    let result = rt.block_on(async {
        let socket = tokio::net::UnixStream::connect(control).await?;
        attach_over(tokio::io::stdin(), tokio::io::stdout(), socket).await
    });
    match result {
        Ok(()) => std::process::exit(0),
        Err(e) => {
            eprintln!("voxl attach: {}: {e}", control.display());
            std::process::exit(1)
        }
    }
}

/// Writes varint-framed `Opening::Join` onto `socket`, then splices `input`/`output`.
pub(crate) async fn attach_over(
    input: impl AsyncRead + Unpin,
    output: impl AsyncWrite + Unpin,
    mut socket: tokio::net::UnixStream,
) -> std::io::Result<()> {
    let join = Opening::Join
        .encode_framed()
        .expect("Opening::Join always fits within MAX_MESSAGE");
    socket.write_all(&join).await?;
    pipe(input, output, socket).await
}

/// Copies `input -> socket` and `socket -> output` until the daemon closes the socket.
async fn pipe(
    mut input: impl AsyncRead + Unpin,
    mut output: impl AsyncWrite + Unpin,
    socket: tokio::net::UnixStream,
) -> std::io::Result<()> {
    let (mut from_daemon, mut to_daemon) = socket.into_split();
    let up = async {
        tokio::io::copy(&mut input, &mut to_daemon).await?;
        to_daemon.shutdown().await
    };
    let down = async {
        tokio::io::copy(&mut from_daemon, &mut output).await?;
        output.flush().await
    };
    tokio::pin!(down);
    tokio::select! {
        r = &mut down => return r,
        r = up => r?,
    }
    down.await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::decode_framed_slice;
    use tokio::io::AsyncReadExt;

    #[tokio::test]
    async fn attach_writes_opening_join_before_splicing_both_ways() {
        let (daemon, theirs) = tokio::net::UnixStream::pair().unwrap();
        let (relay_in, mut relay_writes) = tokio::io::duplex(1 << 16);
        let (mut relay_reads, relay_out) = tokio::io::duplex(1 << 16);
        let piped = tokio::spawn(attach_over(relay_in, relay_out, theirs));

        let up: Vec<u8> = (0..10_000u32).map(|i| (i * 7 + i / 300) as u8).collect();
        let down: Vec<u8> = (0..8_000u32).map(|i| (i * 13 + i / 77) as u8).collect();
        let (mut d_read, mut d_write) = daemon.into_split();
        let to_relay = down.clone();
        let daemon_side = tokio::spawn(async move {
            d_write.write_all(&to_relay).await.unwrap();
            let mut got = Vec::new();
            d_read.read_to_end(&mut got).await.unwrap();
            drop(d_write);
            got
        });

        relay_writes.write_all(&up).await.unwrap();
        drop(relay_writes);

        let mut got_down = Vec::new();
        relay_reads.read_to_end(&mut got_down).await.unwrap();
        assert_eq!(got_down, down);

        let daemon_got = daemon_side.await.unwrap();
        let (opening_bytes, rest) = decode_framed_slice(&daemon_got).unwrap();
        assert_eq!(Opening::decode(opening_bytes).unwrap(), Opening::Join);
        assert_eq!(rest, up.as_slice());

        piped.await.unwrap().unwrap();
    }
}
