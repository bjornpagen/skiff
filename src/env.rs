//! The environment skiff runs in: the variables that configure it, read once when skiff
//! starts and handed to what each one changes.

use std::ffi::OsString;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum EnvError {
    #[error("${name}={value:?}: not text")]
    NonText { name: &'static str, value: OsString },
    #[error("$RUST_LOG_STYLE={0:?}: auto, always or never")]
    LogStyle(String),
    #[cfg(any(target_os = "linux", test))]
    #[error("$WAYLAND_DISPLAY is not set; --backend wayland needs it")]
    MissingWaylandDisplay,
    #[cfg(any(target_os = "linux", test))]
    #[error("$DISPLAY is not set; --backend x11 needs it")]
    MissingX11Display,
    #[cfg(any(target_os = "linux", test))]
    #[error("neither $WAYLAND_DISPLAY nor $DISPLAY is set; the daemon needs a desktop")]
    NoDesktop,
}

/// The environment every part of skiff reads: how it logs.
pub struct Env {
    /// What env_logger logs, and how.
    pub log: Log,
}

/// Optional explicit display backend selector on Linux (`--backend auto|wayland|x11`).
#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendChoice {
    Auto,
    Wayland,
    X11,
}

/// Representation-first desktop backend selected for the daemon.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Desktop {
    #[cfg(target_os = "linux")]
    Wayland { display: String },
    #[cfg(target_os = "linux")]
    X11 { display: String },
    #[cfg(target_os = "macos")]
    Quartz,
}

/// Pure Linux desktop selection model testable on both Linux and macOS.
#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LinuxDesktop {
    Wayland { display: String },
    X11 { display: String },
}

/// env_logger's two variables, as `env_logger::Builder::from_env` would read them.
pub struct Log {
    /// `RUST_LOG`, else `info`: which records are logged.
    pub filter: String,
    /// `RUST_LOG_STYLE`: whether they are coloured; unset, `auto` (env_logger decides from
    /// the terminal), as env_logger's own default is.
    pub style: env_logger::WriteStyle,
}

/// The words `RUST_LOG_STYLE` takes, each with what it is: env_logger's, which reads any
/// other word as `auto`; here any other word is refused.
const STYLES: [(&str, env_logger::WriteStyle); 3] = [
    ("auto", env_logger::WriteStyle::Auto),
    ("always", env_logger::WriteStyle::Always),
    ("never", env_logger::WriteStyle::Never),
];

impl Log {
    /// The logger it asks for.
    pub fn logger(&self) -> env_logger::Logger {
        env_logger::Builder::new()
            .parse_filters(&self.filter)
            .write_style(self.style)
            .build()
    }
}

impl Env {
    /// Reads every variable through `var`, which gives a variable's value if it is set:
    /// `std::env::var_os` for skiff's own environment. A variable that is set to what it
    /// cannot take (not text, or a style that is none of [`STYLES`]) is reported with its name and value.
    pub fn read(var: impl Fn(&str) -> Option<OsString>) -> Result<Env, EnvError> {
        let text = |name: &'static str| match var(name) {
            None => Ok(None),
            Some(v) => match v.into_string() {
                Ok(v) => Ok(Some(v)),
                Err(v) => Err(EnvError::NonText { name, value: v }),
            },
        };
        let filter = match text("RUST_LOG")? {
            Some(filter) => filter,
            None => "info".into(),
        };
        let style = match text("RUST_LOG_STYLE")? {
            None => env_logger::WriteStyle::Auto,
            Some(word) => match STYLES.iter().find(|(known, _)| *known == word) {
                Some((_, style)) => *style,
                None => return Err(EnvError::LogStyle(word)),
            },
        };
        Ok(Env {
            log: Log { filter, style },
        })
    }
}

#[cfg(any(target_os = "linux", test))]
impl LinuxDesktop {
    pub(crate) fn read(
        choice: BackendChoice,
        var: impl Fn(&str) -> Option<OsString>,
    ) -> Result<LinuxDesktop, EnvError> {
        let opt_text = |name: &'static str| match var(name) {
            None => Ok(None),
            Some(v) if v.is_empty() => Ok(None),
            Some(v) => v
                .into_string()
                .map(Some)
                .map_err(|bad| EnvError::NonText { name, value: bad }),
        };
        match choice {
            BackendChoice::Wayland => {
                let display =
                    opt_text("WAYLAND_DISPLAY")?.ok_or(EnvError::MissingWaylandDisplay)?;
                Ok(LinuxDesktop::Wayland { display })
            }
            BackendChoice::X11 => {
                let display = opt_text("DISPLAY")?.ok_or(EnvError::MissingX11Display)?;
                Ok(LinuxDesktop::X11 { display })
            }
            BackendChoice::Auto => {
                if let Some(display) = opt_text("WAYLAND_DISPLAY")? {
                    return Ok(LinuxDesktop::Wayland { display });
                }
                if let Some(display) = opt_text("DISPLAY")? {
                    return Ok(LinuxDesktop::X11 { display });
                }
                Err(EnvError::NoDesktop)
            }
        }
    }
}

impl Desktop {
    #[cfg(target_os = "linux")]
    pub fn read(
        choice: BackendChoice,
        var: impl Fn(&str) -> Option<OsString>,
    ) -> Result<Desktop, EnvError> {
        match LinuxDesktop::read(choice, var)? {
            LinuxDesktop::Wayland { display } => Ok(Desktop::Wayland { display }),
            LinuxDesktop::X11 { display } => Ok(Desktop::X11 { display }),
        }
    }

    #[cfg(target_os = "macos")]
    pub fn read(_var: impl Fn(&str) -> Option<OsString>) -> Result<Desktop, EnvError> {
        Ok(Desktop::Quartz)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Linux backend selection prefers WAYLAND_DISPLAY over DISPLAY in `Auto` mode, honors
    /// explicit `--backend wayland|x11`, and refuses unset, empty, or non-UTF-8 display vars.
    #[test]
    fn linux_desktop_selects_wayland_or_x11_and_refuses_bad_env() {
        use std::os::unix::ffi::OsStringExt;
        let both = |wl: Option<OsString>, x: Option<OsString>| {
            move |name: &str| match name {
                "WAYLAND_DISPLAY" => wl.clone(),
                "DISPLAY" => x.clone(),
                _ => None,
            }
        };
        assert_eq!(
            LinuxDesktop::read(
                BackendChoice::Auto,
                both(Some("wayland-1".into()), Some(":1".into()))
            ),
            Ok(LinuxDesktop::Wayland {
                display: "wayland-1".into()
            })
        );
        assert_eq!(
            LinuxDesktop::read(BackendChoice::Auto, both(None, Some(":1".into()))),
            Ok(LinuxDesktop::X11 {
                display: ":1".into()
            })
        );
        assert_eq!(
            LinuxDesktop::read(
                BackendChoice::X11,
                both(Some("wayland-1".into()), Some(":2".into()))
            ),
            Ok(LinuxDesktop::X11 {
                display: ":2".into()
            })
        );
        assert_eq!(
            LinuxDesktop::read(BackendChoice::Wayland, both(Some("wayland-0".into()), None)),
            Ok(LinuxDesktop::Wayland {
                display: "wayland-0".into()
            })
        );
        assert_eq!(
            LinuxDesktop::read(BackendChoice::Auto, both(None, None)),
            Err(EnvError::NoDesktop)
        );
        assert_eq!(
            LinuxDesktop::read(BackendChoice::Wayland, both(None, Some(":1".into()))),
            Err(EnvError::MissingWaylandDisplay)
        );
        for display in [None, Some(OsString::new())] {
            assert_eq!(
                LinuxDesktop::read(BackendChoice::X11, both(Some("wayland-0".into()), display)),
                Err(EnvError::MissingX11Display)
            );
        }
        let bad = OsString::from_vec(b":1\xff".to_vec());
        assert_eq!(
            LinuxDesktop::read(BackendChoice::X11, both(None, Some(bad.clone()))),
            Err(EnvError::NonText {
                name: "DISPLAY",
                value: bad.clone()
            })
        );
        assert_eq!(
            LinuxDesktop::read(
                BackendChoice::Auto,
                both(Some(bad.clone()), Some(":1".into()))
            ),
            Err(EnvError::NonText {
                name: "WAYLAND_DISPLAY",
                value: bad
            })
        );

        #[cfg(target_os = "macos")]
        assert_eq!(Desktop::read(|_| None), Ok(Desktop::Quartz));
    }

    /// The log's variables are read as they were set, and one set to what it cannot take is
    /// the error naming it, never taken as unset: over generated values of `RUST_LOG` and
    /// `RUST_LOG_STYLE`, each unset, text, or not text, the style a word of its roster or
    /// near one.
    #[test]
    fn the_log_is_as_its_variables_say_or_refused() {
        use std::os::unix::ffi::OsStringExt;
        let mut rng = crate::xorshift::Xorshift::new(0x3c6e_f372_fe94_f82b);
        let words = [
            "auto",
            "always",
            "never",
            "Always",
            "",
            "on",
            "info",
            "debug,skiff=trace",
        ];
        // What env_logger's documentation says each style word is.
        const MODEL: [(&str, env_logger::WriteStyle); 3] = [
            ("auto", env_logger::WriteStyle::Auto),
            ("always", env_logger::WriteStyle::Always),
            ("never", env_logger::WriteStyle::Never),
        ];
        let draw = |rng: &mut crate::xorshift::Xorshift| -> Option<OsString> {
            match rng.below(3) {
                0 => None,
                1 => Some(words[rng.below(words.len() as u64) as usize].into()),
                2.. => Some(OsString::from_vec(b"x\xff".to_vec())),
            }
        };
        let (mut read, mut refused) = (0, 0);
        for _ in 0..5_000 {
            let (filter, style) = (draw(&mut rng), draw(&mut rng));
            let set = [("RUST_LOG", &filter), ("RUST_LOG_STYLE", &style)];
            let got = Env::read(|name| {
                let (_, value) = set.iter().find(|(set, _)| *set == name)?;
                (*value).clone()
            });
            let text = |v: &Option<OsString>| v.clone().map(OsString::into_string);
            let want_filter = match text(&filter) {
                None => Ok("info".to_string()),
                Some(Ok(f)) => Ok(f),
                Some(Err(_)) => Err("RUST_LOG"),
            };
            let want_style = match text(&style) {
                None => Ok(env_logger::WriteStyle::Auto),
                Some(Ok(w)) => match MODEL.iter().find(|(word, _)| *word == w) {
                    Some((_, style)) => Ok(*style),
                    None => Err("RUST_LOG_STYLE"),
                },
                Some(Err(_)) => Err("RUST_LOG_STYLE"),
            };
            match (got, want_filter, want_style) {
                (Ok(env), Ok(filter), Ok(style)) => {
                    assert_eq!((env.log.filter, env.log.style), (filter, style));
                    read += 1;
                }
                (Err(e), Err(name), Ok(_) | Err(_)) | (Err(e), Ok(_), Err(name)) => {
                    assert!(e.to_string().starts_with(&format!("${name}=")), "{e}");
                    refused += 1;
                }
                (got @ Ok(_), filter @ Err(_), style @ (Ok(_) | Err(_)))
                | (got @ Ok(_), filter @ Ok(_), style @ Err(_))
                | (got @ Err(_), filter @ Ok(_), style @ Ok(_)) => {
                    panic!("{filter:?} {style:?}: {:?}", got.map(|e| e.log.filter))
                }
            }
        }
        assert!(read > 1_000 && refused > 1_000, "{read} {refused}");
    }
}
