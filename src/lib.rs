//! voxl: low-latency single-seat desktop streaming (AV1 video + 48 kHz Opus audio) over
//! Edition 2023 protobuf Unix sockets.

pub mod audio;
#[cfg(any(target_os = "linux", test))]
mod av1;
#[cfg(any(target_os = "linux", test))]
mod convert;
mod env;
#[cfg(any(target_os = "linux", test))]
mod event;
#[cfg(any(target_os = "linux", test))]
mod flags;
#[cfg(any(target_os = "linux", test))]
mod help;
#[cfg(any(target_os = "linux", test))]
mod histogram;
#[cfg(test)]
#[allow(dead_code)]
#[path = "relay_compat.rs"]
mod hub;
pub mod keys;
mod logging;
#[cfg(any(target_os = "linux", test))]
mod open;
#[allow(
    clippy::all,
    clippy::wildcard_enum_match_arm,
    clippy::match_wildcard_for_single_variants
)]
pub(crate) mod proto;
pub mod protocol;
mod relay;
#[cfg(any(target_os = "linux", test))]
mod seat;
#[cfg(any(target_os = "linux", test))]
mod session;
#[cfg(any(target_os = "linux", test))]
mod video;
pub mod wire;
#[cfg(any(target_os = "linux", test))]
mod x11;
#[cfg(test)]
mod xorshift;

#[cfg(any(target_os = "linux", test))]
pub(crate) use flags::{folder, given, parse_args, Which, FLAGS};
#[cfg(target_os = "linux")]
use flags::{Flags, Given};

#[cfg(target_os = "linux")]
fn runtime(dir: std::path::PathBuf) -> session::Runtime {
    session::Runtime::open(dir.clone()).unwrap_or_else(|e| {
        eprintln!("voxl: --runtime {}: {e}", dir.display());
        std::process::exit(2)
    })
}

fn version_line() -> String {
    format!("voxl {}", env!("CARGO_PKG_VERSION"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    #[cfg(target_os = "linux")]
    Attach,
    #[cfg(target_os = "linux")]
    Stats,
    #[cfg(target_os = "linux")]
    Screenshot,
    #[cfg(target_os = "linux")]
    Open,
    Relay,
    #[cfg(not(target_os = "linux"))]
    Version,
}

#[cfg(target_os = "linux")]
const COMMANDS: [(&str, Command); 5] = [
    ("attach", Command::Attach),
    ("stats", Command::Stats),
    ("screenshot", Command::Screenshot),
    ("open", Command::Open),
    ("relay", Command::Relay),
];

#[cfg(not(target_os = "linux"))]
const COMMANDS: [(&str, Command); 3] = [
    ("relay", Command::Relay),
    ("--version", Command::Version),
    ("-V", Command::Version),
];

fn command(args: &[String]) -> Option<(Command, &[String])> {
    let (word, rest) = args.split_first()?;
    let (_, command) = COMMANDS.iter().find(|(w, _)| w == word)?;
    Some((*command, rest))
}

/// Entrypoint for the `voxl` binary.
pub fn run(args: impl IntoIterator<Item = String>) {
    let args: Vec<String> = args.into_iter().collect();
    no_core_dumps();
    #[cfg(target_os = "linux")]
    match command(&args) {
        Some((Command::Attach, rest)) => session::attach::run(&control(rest, &[]).0),
        Some((Command::Stats, rest)) => {
            let (control, _) = control(rest, &[]);
            session::query::run(protocol::Opening::Stats, &control)
        }
        Some((Command::Screenshot, rest)) => {
            let (control, _) = control(rest, &[]);
            session::query::run(protocol::Opening::Screenshot, &control)
        }
        Some((Command::Open, rest)) => match rest.split_last() {
            Some((target, flags)) => {
                open::run(std::ffi::OsStr::new(target), &control(flags, &[]).0)
            }
            None => {
                eprintln!("voxl open: usage: voxl open [--runtime DIR] LINK");
                std::process::exit(2)
            }
        },
        Some((Command::Relay, rest)) => relay::run(rest),
        None => daemon(args),
    }
    #[cfg(not(target_os = "linux"))]
    match command(&args) {
        Some((Command::Relay, rest)) => relay::run(rest),
        Some((Command::Version, _)) => println!("{}", version_line()),
        None => {
            eprintln!("voxl: here only `voxl relay ...`: the daemon runs on Linux");
            std::process::exit(2)
        }
    }
}

#[cfg(target_os = "linux")]
fn control(
    args: &[String],
    also: &[&'static str],
) -> (
    std::path::PathBuf,
    std::collections::HashMap<&'static str, Given>,
) {
    let known = [&[Which::Runtime.flag().name], also].concat();
    let parsed = parse_args(args.iter().cloned(), &known)
        .and_then(|mut a| Ok((folder(given(&mut a, Which::Runtime))?, a)));
    let (dir, a) = parsed.unwrap_or_else(|e| {
        eprintln!("voxl: {e}");
        std::process::exit(2)
    });
    (runtime(dir).control(), a)
}

fn no_core_dumps() {
    let none = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: setrlimit reads `none` and disables core dumps so capabilities cannot leak.
    if unsafe { libc::setrlimit(libc::RLIMIT_CORE, &none) } != 0 {
        eprintln!(
            "voxl: core dumps cannot be turned off ({}): a dump could hold a capability",
            std::io::Error::last_os_error()
        );
        std::process::exit(1)
    }
}

#[cfg(target_os = "linux")]
fn daemon(args: Vec<String>) {
    if help::print_if_asked(&args) {
        return;
    }
    let flags = Flags::parse(args).unwrap_or_else(|e| {
        eprintln!("voxl: {e}");
        std::process::exit(2)
    });
    let runtime = runtime(flags.runtime.clone());
    let read = |name: &str| std::env::var_os(name);
    let (env, desktop) = match (env::Env::read(read), env::Desktop::read(read)) {
        (Ok(env), Ok(desktop)) => (env, desktop),
        (Err(e), Ok(_) | Err(_)) | (Ok(_), Err(e)) => {
            eprintln!("voxl: {e}");
            std::process::exit(2)
        }
    };
    logging::init(env.log.logger());
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap_or_else(|e| {
            log::error!("the daemon's runtime: {e}");
            logging::exit(1)
        });
    rt.block_on(serve(runtime, desktop));
}

#[cfg(target_os = "linux")]
async fn serve(runtime: session::Runtime, env: env::Desktop) {
    let display = env.display.clone();
    let (screen, codec) = match x11::Screen::open(&display) {
        Ok(s) => {
            log::info!("dynamic resolution on, up to {}x{}", s.max().0, s.max().1);
            let (width, height) = s.max();
            let largest = av1::Shape { width, height };
            match av1::Stream::new(largest, std::num::NonZeroUsize::MIN) {
                Ok(stream) => (s, stream.protocol_codec()),
                Err(e) => {
                    log::error!("no AV1 level holds the largest desktop, {:?}", e.0);
                    logging::exit(1)
                }
            }
        }
        Err(e) => {
            log::error!("dynamic resolution: {e}");
            logging::exit(1)
        }
    };

    let desk = seat::Desk::new(codec).unwrap_or_else(|e| {
        log::error!("the desk's waker: {e}");
        logging::exit(1)
    });
    let cores = std::thread::available_parallelism().unwrap_or_else(|e| {
        log::error!("the cores this daemon may use: {e}");
        logging::exit(1)
    });
    let vcfg = video::VideoConfig::new(display.clone(), cores);
    if let Err(e) = video::spawn(vcfg, desk.clone(), screen) {
        log::error!("video init failed: {e}");
        logging::exit(1);
    }
    let clipboard = x11::spawn_desktop(display.clone(), desk.clone()).unwrap_or_else(|e| {
        log::error!("cursor and clipboard: {e}");
        logging::exit(1)
    });
    let finished = match x11::spawn_input(&display, clipboard, runtime.keymap()) {
        Ok(event::Input { events, finished }) => {
            desk.set_input(Some(events));
            finished
        }
        Err(e) => {
            log::error!("input: {e}");
            logging::exit(1)
        }
    };
    match audio::spawn(desk.clone()) {
        Ok(audio_tx) => desk.set_audio_cmd(Some(audio_tx)),
        Err(e) => {
            log::error!("audio coordinator: {e}");
            logging::exit(1)
        }
    }

    tokio::spawn(stop_on_signal(desk.clone(), finished));
    if let Err(e) = session::serve(&runtime.sockets(), desk).await {
        log::error!("{e}");
        logging::exit(1);
    }
}

#[cfg(target_os = "linux")]
async fn stop_on_signal(
    desk: std::sync::Arc<seat::Desk>,
    finished: tokio::sync::oneshot::Receiver<()>,
) {
    use tokio::signal::unix::{signal, SignalKind};
    let (term, int) = (
        signal(SignalKind::terminate()),
        signal(SignalKind::interrupt()),
    );
    let (mut term, mut int) = match (term, int) {
        (Ok(term), Ok(int)) => (term, int),
        (Err(e), _) | (_, Err(e)) => {
            log::error!("the daemon's stop signals: {e}");
            logging::exit(1)
        }
    };
    tokio::select! { _ = term.recv() => {}, _ = int.recv() => {} }
    log::info!("shutting down");
    desk.set_audio_cmd(None);
    desk.set_input(None);
    if finished.await.is_err() {
        log::info!("the input thread had ended, holding no key");
    }
    logging::exit(0);
}
