//! skiff: low-latency single-seat desktop streaming (120 fps AV1 video, 48 kHz Opus audio,
//! and 240 Hz Apple Pencil Pro stylus input) over Edition 2023 protobuf Unix sockets.

pub mod audio;
mod av1;
pub mod backend;
mod convert;
mod env;
mod event;
mod flags;
mod help;
mod histogram;
pub mod keys;
mod logging;
mod open;
#[rustfmt::skip]
#[allow(
    clippy::all,
    clippy::wildcard_enum_match_arm,
    clippy::match_wildcard_for_single_variants
)]
pub(crate) mod proto;
pub mod protocol;
#[cfg(target_os = "macos")]
mod quartz;
mod relay;
mod seat;
mod session;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod uinput;
mod video;
#[cfg(target_os = "linux")]
mod wayland;
#[cfg(target_os = "linux")]
mod x11;
#[cfg(test)]
mod xorshift;

pub(crate) use flags::{folder, given, parse_args, Which, FLAGS};
use flags::{Flags, Given};
use std::ffi::OsString;
use std::num::NonZeroU64;
use std::time::Duration;

fn runtime(dir: std::path::PathBuf) -> session::Runtime {
    session::Runtime::open(dir.clone()).unwrap_or_else(|e| {
        eprintln!("skiff: --runtime {}: {e}", dir.display());
        std::process::exit(2)
    })
}

fn version_line() -> String {
    format!("skiff {}", env!("CARGO_PKG_VERSION"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    Attach,
    Stats,
    Screenshot,
    Open,
    Relay,
}

const COMMANDS: [(&str, Command); 5] = [
    ("attach", Command::Attach),
    ("stats", Command::Stats),
    ("screenshot", Command::Screenshot),
    ("open", Command::Open),
    ("relay", Command::Relay),
];

fn command(args: &[OsString]) -> Option<(Command, &[OsString])> {
    let (word, rest) = args.split_first()?;
    let word = word.to_str()?;
    let (_, command) = COMMANDS.iter().find(|(w, _)| *w == word)?;
    Some((*command, rest))
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
enum ArgumentError {
    #[error("argument is not valid UTF-8: {0:?}")]
    NonUtf8(OsString),
    #[error("{0}")]
    Flag(#[from] flags::FlagError),
    #[error("{}", OPEN_USAGE)]
    OpenUsage,
    #[error("--window {value}: takes a positive integer or 0x-prefixed hex window ID")]
    Window {
        value: Given,
        #[source]
        source: open::WindowError,
    },
    #[error("--window requires --surface")]
    WindowWithoutSurface,
    #[error("--surface and --dismiss cannot be used together")]
    ConflictingActions,
    #[error("--dismiss does not take a URL")]
    DismissWithUrl,
    #[error("--surface requires a URL")]
    MissingSurfaceUrl,
}

fn utf8_args(args: &[OsString]) -> Vec<String> {
    args.iter()
        .map(|arg| {
            arg.clone().into_string().unwrap_or_else(|bad| {
                eprintln!("skiff: {}", ArgumentError::NonUtf8(bad));
                std::process::exit(2)
            })
        })
        .collect()
}

const OPEN_USAGE: &str =
    "usage: skiff open [--runtime DIR] [--surface [--window ID]] URL | --dismiss";

#[derive(Debug, PartialEq, Eq)]
enum OpenRequest {
    External(OsString),
    SurfaceShow {
        url: OsString,
        window: Option<NonZeroU64>,
    },
    SurfaceDismiss,
}

/// Splits `skiff open` arguments into flags (`--runtime`, `--surface`, `--window`, `--dismiss`)
/// and at most one positional `URL` target, supporting flags either before or after `URL` as well
/// as `--`.
fn split_open_args(args: &[OsString]) -> Result<(Vec<String>, Option<OsString>), ArgumentError> {
    let mut flag_args = Vec::new();
    let mut target: Option<OsString> = None;
    let mut after_dashdash = false;
    let mut i = 0;

    while i < args.len() {
        let arg = &args[i];
        if !after_dashdash && arg == "--" {
            after_dashdash = true;
            i += 1;
            continue;
        }
        if !after_dashdash && arg.as_encoded_bytes().starts_with(b"--") {
            let s = arg.clone().into_string().map_err(ArgumentError::NonUtf8)?;
            let takes_next = s == "--runtime" || s == "--window";
            flag_args.push(s);
            if takes_next {
                if let Some(next) = args.get(i + 1) {
                    if !next.as_encoded_bytes().starts_with(b"--") {
                        let val = next.clone().into_string().map_err(ArgumentError::NonUtf8)?;
                        flag_args.push(val);
                        i += 1;
                    }
                }
            }
        } else {
            if target.is_some() {
                return Err(ArgumentError::OpenUsage);
            }
            target = Some(arg.clone());
        }
        i += 1;
    }

    Ok((flag_args, target))
}

fn resolve_open_request(
    flags: &mut std::collections::HashMap<&'static str, Given>,
    target: Option<OsString>,
) -> Result<OpenRequest, ArgumentError> {
    let switch = |flag: &'static str, value| match value {
        None => Ok(false),
        Some(Given::Alone) => Ok(true),
        Some(value) => Err(flags::FlagError::Malformed {
            flag,
            value,
            takes: "no value",
        }),
    };
    let surface = switch("surface", flags.remove("surface"))?;
    let dismiss = switch("dismiss", flags.remove("dismiss"))?;
    let window = match flags.remove("window") {
        None => None,
        Some(Given::Value(raw)) => {
            Some(
                open::parse_window_id(&raw).map_err(|source| ArgumentError::Window {
                    value: Given::Value(raw),
                    source,
                })?,
            )
        }
        Some(Given::Alone) => {
            return Err(flags::FlagError::Malformed {
                flag: "window",
                value: Given::Alone,
                takes: "a positive integer or 0x-prefixed hex window ID",
            }
            .into())
        }
    };
    if window.is_some() && !surface {
        return Err(ArgumentError::WindowWithoutSurface);
    }
    match (surface, dismiss, target) {
        (true, true, _) => Err(ArgumentError::ConflictingActions),
        (false, true, Some(_)) => Err(ArgumentError::DismissWithUrl),
        (false, true, None) => Ok(OpenRequest::SurfaceDismiss),
        (true, false, Some(url)) => Ok(OpenRequest::SurfaceShow { url, window }),
        (true, false, None) => Err(ArgumentError::MissingSurfaceUrl),
        (false, false, Some(url)) => Ok(OpenRequest::External(url)),
        (false, false, None) => Err(ArgumentError::OpenUsage),
    }
}

/// Entrypoint for the `skiff` binary.
pub fn run(args: impl IntoIterator<Item = OsString>) {
    let args: Vec<OsString> = args.into_iter().collect();
    no_core_dumps();
    match command(&args) {
        Some((Command::Attach, rest)) => {
            let rest = utf8_args(rest);
            let (control_path, mut flags) = control(&rest, &["accept"]);
            let mode = match flags.remove("accept") {
                None => session::attach::Mode::Stdio,
                Some(Given::Alone) => session::attach::Mode::Accept,
                Some(other) => {
                    eprintln!("skiff attach: --accept {other}: takes no value");
                    std::process::exit(2)
                }
            };
            session::attach::run(&control_path, mode)
        }
        Some((Command::Stats, rest)) => {
            let rest = utf8_args(rest);
            let (control, _) = control(&rest, &[]);
            session::query::run(protocol::Opening::Stats, &control)
        }
        Some((Command::Screenshot, rest)) => {
            let rest = utf8_args(rest);
            let (control, _) = control(&rest, &[]);
            session::query::run(protocol::Opening::Screenshot, &control)
        }
        Some((Command::Open, rest)) => {
            let (flag_args, target) = split_open_args(rest).unwrap_or_else(|e| {
                eprintln!("skiff open: {e}");
                std::process::exit(2)
            });
            let (control_path, mut flags) = control(&flag_args, &["surface", "dismiss", "window"]);
            let req = resolve_open_request(&mut flags, target).unwrap_or_else(|e| {
                eprintln!("skiff open: {e}");
                std::process::exit(2)
            });
            match req {
                OpenRequest::External(url) => {
                    open::run(open::Target::External(&url), &control_path)
                }
                OpenRequest::SurfaceShow { url, window } => {
                    let env_wid = std::env::var("WINDOWID").ok();
                    let window = open::resolve_surface_window(window, env_wid.as_deref());
                    open::run(
                        open::Target::SurfaceShow { url: &url, window },
                        &control_path,
                    )
                }
                OpenRequest::SurfaceDismiss => {
                    open::run(open::Target::SurfaceDismiss, &control_path)
                }
            }
        }
        Some((Command::Relay, rest)) => {
            let rest = utf8_args(rest);
            relay::run(&rest)
        }
        None => daemon(utf8_args(&args)),
    }
}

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
        eprintln!("skiff: {e}");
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
            "skiff: core dumps cannot be turned off ({}): a dump could hold a capability",
            std::io::Error::last_os_error()
        );
        std::process::exit(1)
    }
    #[cfg(target_os = "linux")]
    {
        // SAFETY: PR_SET_DUMPABLE=0 prevents ptrace/core-dump inspection of process memory
        // holding live session capabilities.
        if unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) } != 0 {
            eprintln!(
                "skiff: PR_SET_DUMPABLE=0 failed ({}): process memory could leak a capability",
                std::io::Error::last_os_error()
            );
            std::process::exit(1)
        }
    }
}

fn daemon(args: Vec<String>) {
    if help::print_if_asked(&args) {
        return;
    }
    let flags = Flags::parse(args).unwrap_or_else(|e| {
        eprintln!("skiff: {e}");
        std::process::exit(2)
    });
    let runtime = runtime(flags.runtime.clone());
    let read = |name: &str| std::env::var_os(name);
    #[cfg(target_os = "linux")]
    let desktop_res = env::Desktop::read(flags.backend, read);
    #[cfg(target_os = "macos")]
    let desktop_res = env::Desktop::read(read);
    let (env, desktop) = match (env::Env::read(read), desktop_res) {
        (Ok(env), Ok(desktop)) => (env, desktop),
        (Err(e), Ok(_) | Err(_)) | (Ok(_), Err(e)) => {
            eprintln!("skiff: {e}");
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

#[allow(clippy::too_many_arguments)]
fn start_backend<F: backend::CaptureFactory, R: backend::Resize>(
    desk: &std::sync::Arc<seat::Desk>,
    vcfg: video::VideoConfig,
    max_shape: (u32, u32),
    factory: F,
    screen: R,
    clipboard: std::sync::Arc<dyn backend::ClipboardSink>,
    windows: std::sync::Arc<dyn backend::WindowResolver>,
    input: event::Input,
) -> tokio::sync::oneshot::Receiver<()> {
    let largest = av1::Shape {
        width: max_shape.0,
        height: max_shape.1,
    };
    let stream = av1::Stream::clamped(largest, std::num::NonZeroUsize::MIN);
    log::info!(
        "dynamic resolution on, up to {}x{} (AV1 codec {})",
        max_shape.0,
        max_shape.1,
        stream.codec()
    );
    desk.set_codec(stream.protocol_codec());
    desk.set_clipboard(Some(clipboard));
    desk.set_window_resolver(windows);
    desk.set_input(Some(input.events));
    if let Err(e) = video::spawn(vcfg, desk.clone(), factory, screen) {
        log::error!("video init failed: {e}");
        logging::exit(1);
    }
    input.finished
}

async fn serve(runtime: session::Runtime, desktop: env::Desktop) {
    let placeholder_codec = av1::Stream::clamped(
        av1::Shape {
            width: 1920,
            height: 1080,
        },
        std::num::NonZeroUsize::MIN,
    )
    .protocol_codec();
    let desk = seat::Desk::new(placeholder_codec).unwrap_or_else(|e| {
        log::error!("the desk's waker: {e}");
        logging::exit(1)
    });
    let cores = std::thread::available_parallelism().unwrap_or_else(|e| {
        log::error!("the cores this daemon may use: {e}");
        logging::exit(1)
    });
    let vcfg = video::VideoConfig::new(cores);

    let input_finished = match desktop {
        #[cfg(target_os = "linux")]
        env::Desktop::Wayland { display } => {
            log::info!("starting Wayland backend on {display}");
            let b = wayland::open(display, desk.clone()).unwrap_or_else(|e| {
                log::error!("Wayland backend init failed: {e}");
                logging::exit(1)
            });
            start_backend(
                &desk,
                vcfg,
                b.max_shape,
                b.factory,
                b.screen,
                b.clipboard,
                b.windows,
                b.input,
            )
        }
        #[cfg(target_os = "linux")]
        env::Desktop::X11 { display } => {
            log::info!("starting X11 backend on {display}");
            let b = x11::open(
                display,
                runtime.keymap(),
                desk.clone(),
                desk.surface_targets(),
            )
            .unwrap_or_else(|e| {
                log::error!("X11 backend init failed: {e}");
                logging::exit(1)
            });
            start_backend(
                &desk,
                vcfg,
                b.max_shape,
                b.factory,
                b.screen,
                b.clipboard,
                b.windows,
                b.input,
            )
        }
        #[cfg(target_os = "macos")]
        env::Desktop::Quartz => {
            log::info!("starting macOS Quartz/ScreenCaptureKit backend");
            let b = quartz::open(desk.clone()).unwrap_or_else(|e| {
                log::error!("Quartz backend init failed: {e}");
                logging::exit(1)
            });
            start_backend(
                &desk,
                vcfg,
                b.max_shape,
                b.factory,
                b.screen,
                b.clipboard,
                b.windows,
                b.input,
            )
        }
    };

    let audio_finished = match audio::spawn_typed(desk.clone()) {
        Ok(audio::AudioHandle { commands, finished }) => {
            desk.set_audio_cmd(Some(commands));
            finished
        }
        Err(e) => {
            log::error!("audio coordinator: {e}");
            logging::exit(1)
        }
    };

    let sockets = runtime.sockets();
    tokio::spawn(stop_on_signal(
        desk.clone(),
        sockets.clone(),
        input_finished,
        audio_finished,
    ));
    if let Err(e) = session::serve(&sockets, desk).await {
        log::error!("{e}");
        logging::exit(1);
    }
}

async fn stop_on_signal(
    desk: std::sync::Arc<seat::Desk>,
    sockets: session::Sockets,
    input_finished: tokio::sync::oneshot::Receiver<()>,
    audio_finished: tokio::sync::oneshot::Receiver<()>,
) {
    use tokio::signal::unix::{signal, SignalKind};
    let (term, int) = (
        signal(SignalKind::terminate()),
        signal(SignalKind::interrupt()),
    );
    let (mut term, mut int) = match (term, int) {
        (Ok(term), Ok(int)) => (term, int),
        (Err(e), Ok(_) | Err(_)) | (Ok(_), Err(e)) => {
            log::error!("the daemon's stop signals: {e}");
            logging::exit(1)
        }
    };
    tokio::select! { _ = term.recv() => {}, _ = int.recv() => {} }
    log::info!("shutting down");
    sockets.unlink();
    desk.set_clipboard(None);
    desk.set_window_resolver(std::sync::Arc::new(backend::NoopWindowResolver));
    desk.set_audio_cmd(None);
    desk.set_input(None);
    let shutdown = async {
        let (in_res, aud_res) = tokio::join!(input_finished, audio_finished);
        if in_res.is_err() {
            log::info!("the input thread had ended, holding no key");
        }
        if aud_res.is_err() {
            log::info!("the audio thread had ended");
        }
    };
    if tokio::time::timeout(Duration::from_secs(2), shutdown)
        .await
        .is_err()
    {
        log::warn!("shutdown timed out waiting for input/audio threads");
    }
    logging::exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn split_open_args_accepts_flags_before_or_after_link_and_double_dash() {
        assert_eq!(
            split_open_args(&os(&["https://example.com"])),
            Ok((vec![], Some(OsString::from("https://example.com"))))
        );
        assert_eq!(
            split_open_args(&os(&["--runtime", "/tmp/r", "https://example.com"])),
            Ok((
                vec!["--runtime".into(), "/tmp/r".into()],
                Some(OsString::from("https://example.com"))
            ))
        );
        assert_eq!(
            split_open_args(&os(&["https://example.com", "--runtime", "/tmp/r"])),
            Ok((
                vec!["--runtime".into(), "/tmp/r".into()],
                Some(OsString::from("https://example.com"))
            ))
        );
        assert_eq!(
            split_open_args(&os(&["https://example.com", "--runtime=/tmp/r"])),
            Ok((
                vec!["--runtime=/tmp/r".into()],
                Some(OsString::from("https://example.com"))
            ))
        );
        assert_eq!(
            split_open_args(&os(&["--runtime=/tmp/r", "--", "--not-a-flag"])),
            Ok((
                vec!["--runtime=/tmp/r".into()],
                Some(OsString::from("--not-a-flag"))
            ))
        );
        assert_eq!(
            split_open_args(&os(&["--runtime", "/tmp/r"])),
            Ok((vec!["--runtime".into(), "/tmp/r".into()], None))
        );
        assert!(split_open_args(&os(&["https://a.example", "https://b.example"])).is_err());

        // Non-UTF-8 URL target passes through to `open::run` without panicking.
        use std::os::unix::ffi::OsStringExt;
        let bad_link = OsString::from_vec(b"https://example.com/\xff".to_vec());
        let (flags, target) =
            split_open_args(std::slice::from_ref(&bad_link)).expect("target preserved");
        assert!(flags.is_empty());
        assert_eq!(target, Some(bad_link));
    }

    fn parse_open(items: &[&str]) -> Result<(std::path::PathBuf, OpenRequest), ArgumentError> {
        let (flag_args, target) = split_open_args(&os(items))?;
        let mut parsed = parse_args(flag_args, &["runtime", "surface", "dismiss", "window"])?;
        let dir = folder(given(&mut parsed, Which::Runtime))?;
        let req = resolve_open_request(&mut parsed, target)?;
        Ok((dir, req))
    }

    #[test]
    fn open_argument_errors_preserve_values_and_diagnostics() {
        let err = parse_open(&["--surface", "--window", "0x0", "https://example.com"]).unwrap_err();
        assert_eq!(
            err.to_string(),
            "--window \"0x0\": takes a positive integer or 0x-prefixed hex window ID"
        );
        use std::error::Error;
        assert!(err
            .source()
            .unwrap()
            .source()
            .unwrap()
            .is::<std::num::ParseIntError>());
        assert!(matches!(err, ArgumentError::Window {value: Given::Value(raw), ..} if raw=="0x0"));
        assert_eq!(
            parse_open(&["--window=7"]),
            Err(ArgumentError::WindowWithoutSurface)
        );
        assert_eq!(
            parse_open(&["--surface", "--dismiss"]),
            Err(ArgumentError::ConflictingActions)
        );
    }

    #[test]
    fn open_supports_external_surface_and_dismiss_and_rejects_invalid_combinations() {
        assert_eq!(
            parse_open(&["https://example.com"]),
            Ok((
                std::path::PathBuf::from("/run/skiff"),
                OpenRequest::External(OsString::from("https://example.com"))
            ))
        );
        assert_eq!(
            parse_open(&["--runtime", "/tmp/r", "--surface", "https://example.com"]),
            Ok((
                std::path::PathBuf::from("/tmp/r"),
                OpenRequest::SurfaceShow {
                    url: OsString::from("https://example.com"),
                    window: None,
                }
            ))
        );
        assert_eq!(
            parse_open(&["--surface", "--runtime", "/tmp/r", "https://example.com"]),
            Ok((
                std::path::PathBuf::from("/tmp/r"),
                OpenRequest::SurfaceShow {
                    url: OsString::from("https://example.com"),
                    window: None,
                }
            ))
        );
        assert_eq!(
            parse_open(&["https://example.com", "--surface"]),
            Ok((
                std::path::PathBuf::from("/run/skiff"),
                OpenRequest::SurfaceShow {
                    url: OsString::from("https://example.com"),
                    window: None,
                }
            ))
        );
        assert_eq!(
            parse_open(&["--surface", "--window", "0x2400007", "https://example.com"]),
            Ok((
                std::path::PathBuf::from("/run/skiff"),
                OpenRequest::SurfaceShow {
                    url: OsString::from("https://example.com"),
                    window: NonZeroU64::new(0x0240_0007),
                }
            ))
        );
        assert_eq!(
            parse_open(&[
                "--surface",
                "--window=37748743",
                "--",
                "https://example.com"
            ]),
            Ok((
                std::path::PathBuf::from("/run/skiff"),
                OpenRequest::SurfaceShow {
                    url: OsString::from("https://example.com"),
                    window: NonZeroU64::new(37_748_743),
                }
            ))
        );
        assert_eq!(
            parse_open(&[
                "https://example.com",
                "--surface",
                "--window",
                "42",
                "--runtime",
                "/tmp/r"
            ]),
            Ok((
                std::path::PathBuf::from("/tmp/r"),
                OpenRequest::SurfaceShow {
                    url: OsString::from("https://example.com"),
                    window: NonZeroU64::new(42),
                }
            ))
        );
        assert_eq!(
            parse_open(&["--runtime", "/tmp/r", "--dismiss"]),
            Ok((
                std::path::PathBuf::from("/tmp/r"),
                OpenRequest::SurfaceDismiss
            ))
        );
        assert_eq!(
            parse_open(&["--dismiss", "--runtime=/tmp/r"]),
            Ok((
                std::path::PathBuf::from("/tmp/r"),
                OpenRequest::SurfaceDismiss
            ))
        );

        // Invalid flag combinations must all be rejected cleanly.
        assert!(parse_open(&[]).is_err());
        assert!(parse_open(&["--surface"]).is_err());
        assert!(parse_open(&["--surface", "--dismiss"]).is_err());
        assert!(parse_open(&["--surface", "--dismiss", "https://example.com"]).is_err());
        assert!(parse_open(&["--dismiss", "https://example.com"]).is_err());
        assert!(parse_open(&["--dismiss", "--", "https://example.com"]).is_err());
        assert!(parse_open(&["--surface=https://example.com"]).is_err());
        assert!(parse_open(&["--dismiss=1"]).is_err());
        // --window must be rejected without --surface, with --dismiss, or with zero/invalid IDs.
        assert!(parse_open(&["--window", "42", "https://example.com"]).is_err());
        assert!(parse_open(&["--dismiss", "--window", "42"]).is_err());
        assert!(parse_open(&["--surface", "--dismiss", "--window", "42"]).is_err());
        assert!(parse_open(&["--surface", "--window", "0", "https://example.com"]).is_err());
        assert!(parse_open(&["--surface", "--window", "0x0", "https://example.com"]).is_err());
        assert!(parse_open(&["--surface", "--window", "nope", "https://example.com"]).is_err());
        assert!(parse_open(&["--surface", "--window=", "https://example.com"]).is_err());
        assert!(parse_open(&["--surface", "--window", "--", "https://example.com"]).is_err());
    }
}
