//! The environment voxl runs in: the variables that configure it, read once when voxl
//! starts and handed to what each one changes.

use std::ffi::OsString;

/// The environment every part of voxl reads: how it logs.
pub struct Env {
    /// What env_logger logs, and how.
    pub log: Log,
}

/// The environment the daemon reads besides: the desktop it streams.
#[cfg(any(target_os = "linux", test))]
pub struct Desktop {
    /// `DISPLAY`: the X display.
    pub display: String,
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
    /// `std::env::var_os` for voxl's own environment. A variable that is set to what it
    /// cannot take (not text, or a style that is none of [`STYLES`]) is the error, the line
    /// that says so.
    pub fn read(var: impl Fn(&str) -> Option<OsString>) -> Result<Env, String> {
        let text = |name: &str| match var(name) {
            None => Ok(None),
            Some(v) => match v.into_string() {
                Ok(v) => Ok(Some(v)),
                Err(v) => Err(format!("${name}={v:?}: not text")),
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
                None => return Err(format!("$RUST_LOG_STYLE={word:?}: auto, always or never")),
            },
        };
        Ok(Env {
            log: Log { filter, style },
        })
    }
}

#[cfg(any(target_os = "linux", test))]
impl Desktop {
    /// Reads the daemon's variables through `var`, as [`Env::read`] does: a variable it
    /// needs that is unset, or one that holds what it cannot take, is the error, the line
    /// that says so.
    pub fn read(var: impl Fn(&str) -> Option<OsString>) -> Result<Desktop, String> {
        let needed = |name: &str| {
            var(name)
                .filter(|v| !v.is_empty())
                .ok_or_else(|| format!("${name} is not set; the daemon needs it"))
        };
        let text = |name: &str| {
            needed(name)?
                .into_string()
                .map_err(|v| format!("${name}={v:?}: not text"))
        };
        Ok(Desktop {
            display: text("DISPLAY")?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The daemon's environment is read as it was set, and a display that is unset, empty
    /// or not text is the error naming it.
    #[test]
    fn the_desktop_needs_its_display() {
        use std::os::unix::ffi::OsStringExt;
        let set = |v: Option<OsString>| {
            move |name: &str| (name == "DISPLAY").then(|| v.clone()).flatten()
        };
        let d = Desktop::read(set(Some(":1".into()))).expect("a display is all it needs");
        assert_eq!(d.display, ":1");
        for missing in [
            None,
            Some(OsString::new()),
            Some(OsString::from_vec(b":1\xff".to_vec())),
        ] {
            assert!(Desktop::read(set(missing)).is_err_and(|e| e.contains("DISPLAY")));
        }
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
            "debug,voxl=trace",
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
                    assert!(e.starts_with(&format!("${name}=")), "{e}");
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
