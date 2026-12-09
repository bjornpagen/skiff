//! `voxl relay`: viewer-side HTTP and WebSocket transport for a voxl desktop session.
//!
//! Serves the embedded web page on `127.0.0.1` behind Host/Origin checks and cross-origin
//! isolation headers (COOP/COEP). Each WebSocket connection is one independent session:
//! `ssh <dest> voxl attach [--runtime=DIR]` carries varint-framed `Down` / `Up` control
//! (including 48 kHz Opus audio) and `--lane-socket` carries on-demand video `Frame`s
//! behind a 1-frame `Took` gate.

mod access;
mod envelope;
mod headers;
mod http;
mod lane;
mod session;
mod ssh;
#[cfg(test)]
mod tests;
mod ws;

use std::net::Ipv4Addr;
use std::num::NonZeroU16;
use std::sync::Arc;

/// Parsed `voxl relay` command-line flags.
#[derive(Debug, PartialEq, Eq)]
struct Flags {
    lane: lane::Socket,
    ssh: ssh::Destination,
    port: u16,
    daemon: ssh::Daemon,
}

/// The relay's recognized CLI flags.
const FLAGS: [&str; 4] = ["--lane-socket", "--ssh", "--port", "--runtime"];

const USAGE: &str =
    "usage: voxl relay --lane-socket PATH --ssh DESTINATION --port PORT [--runtime DIR]";

impl Flags {
    /// Parses `--name value` or `--name=value`, requiring `--lane-socket`, `--ssh`, and `--port`
    /// once each, `--runtime` at most once, and refusing any unknown or duplicate flag.
    fn parse(args: &[String]) -> Result<Flags, String> {
        let mut given = FLAGS.map(|_| None);
        let mut it = args.iter();
        while let Some(arg) = it.next() {
            let (name, value) = match arg.split_once('=') {
                Some((n, v)) => (n, v.to_string()),
                None => (
                    arg.as_str(),
                    it.next()
                        .ok_or_else(|| format!("{arg} needs a value"))?
                        .clone(),
                ),
            };
            let Some(index) = FLAGS.iter().position(|flag| *flag == name) else {
                return Err(format!("{name}: not a flag of voxl relay"));
            };
            if given[index].replace(value).is_some() {
                return Err(format!("{name} is given twice"));
            }
        }
        let [socket, ssh, port, runtime] = given;
        let need = |v: Option<String>, name: &str| v.ok_or_else(|| format!("{name} is required"));
        let lane = lane::Socket::parse(&need(socket, "--lane-socket")?)?;
        let port = need(port, "--port")?;
        Ok(Flags {
            lane,
            ssh: ssh::Destination::parse(&need(ssh, "--ssh")?)?,
            port: port
                .parse::<NonZeroU16>()
                .map_err(|_| format!("--port {port}: not a port from 1 to 65535"))?
                .get(),
            daemon: match runtime {
                Some(r) => ssh::Daemon::In(ssh::Runtime::parse(&r)?),
                None => ssh::Daemon::Default,
            },
        })
    }
}

/// Runs `voxl relay` with the arguments following `relay` until stopped.
pub fn run(args: &[String]) -> ! {
    let flags = match Flags::parse(args) {
        Ok(flags) => flags,
        Err(e) => {
            eprintln!("voxl relay: {e}\n{USAGE}");
            std::process::exit(2)
        }
    };
    let env = crate::env::Env::read(|name| std::env::var_os(name)).unwrap_or_else(|e| {
        eprintln!("voxl relay: {e}");
        std::process::exit(2)
    });
    crate::logging::init(env.log.logger());
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime for voxl relay");
    match rt.block_on(serve(flags)) {
        Ok(()) => crate::logging::exit(0),
        Err(e) => {
            log::error!("voxl relay: {e}");
            crate::logging::exit(1)
        }
    }
}

async fn serve(flags: Flags) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, flags.port)).await?;
    log::info!(
        "voxl relay: the page is at http://127.0.0.1:{}/, the desktop through ssh {}",
        flags.port,
        flags.ssh
    );
    let sessions = Arc::new(session::Config {
        lane: flags.lane,
        ssh: flags.ssh,
        daemon: flags.daemon,
    });
    let app = http::router(sessions, flags.port);
    use axum::serve::ListenerExt;
    let listener = listener.tap_io(|tcp| {
        if let Err(e) = tcp.set_nodelay(true) {
            log::warn!("failed to enable TCP_NODELAY on client connection: {e}");
        }
    });
    axum::serve(listener, app).await
}
