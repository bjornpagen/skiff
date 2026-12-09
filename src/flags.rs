//! CLI flag parsing for the `voxl` daemon (`--runtime` only).

use std::collections::HashMap;
use std::path::PathBuf;

pub(crate) struct Flag {
    pub name: &'static str,
    pub default: &'static str,
    pub says: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Which {
    Runtime,
}

impl Which {
    pub(crate) const fn flag(self) -> Flag {
        match self {
            Which::Runtime => Flag {
                name: "runtime",
                default: "/run/voxl",
                says: "the folder of the daemon's Unix sockets",
            },
        }
    }
}

pub(crate) const FLAGS: [Which; 1] = [Which::Runtime];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Given {
    Alone,
    Value(String),
}

impl std::fmt::Display for Given {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Given::Alone => write!(f, "alone"),
            Given::Value(v) => write!(f, "{v:?}"),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum FlagError {
    NotAFlag(String),
    Unknown(String),
    Malformed {
        flag: &'static str,
        value: Given,
        takes: &'static str,
    },
}

impl std::fmt::Display for FlagError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FlagError::NotAFlag(w) => write!(f, "{w:?}: not a flag"),
            FlagError::Unknown(k) => write!(f, "--{k}: no such flag (voxl --help lists them)"),
            FlagError::Malformed { flag, value, takes } => {
                write!(f, "--{flag} {value}: takes {takes}")
            }
        }
    }
}

pub(crate) fn parse_args(
    args: impl IntoIterator<Item = String>,
    known: &[&'static str],
) -> Result<HashMap<&'static str, Given>, FlagError> {
    let mut m = HashMap::new();
    let args: Vec<String> = args.into_iter().collect();
    let mut i = 0;
    while i < args.len() {
        let Some(k) = args[i].strip_prefix("--") else {
            return Err(FlagError::NotAFlag(args[i].clone()));
        };
        let (k, v) = match (k.split_once('='), args.get(i + 1)) {
            (Some((k, v)), _) => (k, Given::Value(v.to_string())),
            (None, Some(next)) if !next.starts_with("--") => {
                i += 1;
                (k, Given::Value(next.clone()))
            }
            (None, Some(_) | None) => (k, Given::Alone),
        };
        let Some(&known) = known.iter().find(|&&n| n == k) else {
            return Err(FlagError::Unknown(k.to_string()));
        };
        m.insert(known, v);
        i += 1;
    }
    Ok(m)
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Flags {
    pub runtime: PathBuf,
}

impl Flags {
    pub(crate) fn parse(args: impl IntoIterator<Item = String>) -> Result<Flags, FlagError> {
        let names = FLAGS.map(|f| f.flag().name);
        let mut a = parse_args(args, &names)?;
        Ok(Flags {
            runtime: folder(given(&mut a, Which::Runtime))?,
        })
    }
}

pub(crate) fn given(a: &mut HashMap<&'static str, Given>, flag: Which) -> (Which, Given) {
    let Flag { name, default, .. } = flag.flag();
    match a.remove(name) {
        Some(given) => (flag, given),
        None => (flag, Given::Value(default.into())),
    }
}

pub(crate) fn folder((flag, given): (Which, Given)) -> Result<PathBuf, FlagError> {
    let refused = |value| FlagError::Malformed {
        flag: flag.flag().name,
        value,
        takes: "a folder's path",
    };
    match given {
        Given::Alone => Err(refused(Given::Alone)),
        Given::Value(v) => match v.as_bytes() {
            [] => Err(refused(Given::Value(v))),
            [_, ..] => Ok(v.into()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xorshift::Xorshift;

    #[test]
    fn a_flag_is_one_the_daemon_reads() {
        let names = FLAGS.map(|f| f.flag().name);
        for f in names {
            for (args, want) in [
                (vec![format!("--{f}=v")], Given::Value("v".into())),
                (vec![format!("--{f}"), "v".into()], Given::Value("v".into())),
                (vec![format!("--{f}")], Given::Alone),
                (
                    vec![format!("--{f}"), format!("--{}", names[0])],
                    Given::Alone,
                ),
            ] {
                let got = parse_args(args.clone(), &names).map(|mut m| m.remove(f));
                assert_eq!(got, Ok(Some(want)), "{args:?}");
            }
        }
        let mut rng = Xorshift::new(0x428a_2f98_d728_ae22);
        let letters = b"abcdefghijklmnopqrstuvwxyz-=";
        for _ in 0..10_000 {
            let mut name: Vec<u8> = match rng.below(2) {
                0 => names[rng.below(names.len() as u64) as usize]
                    .as_bytes()
                    .to_vec(),
                1.. => Vec::new(),
            };
            let at = rng.below(name.len() as u64 + 1) as usize;
            name.insert(at, letters[rng.below(letters.len() as u64) as usize]);
            let name = String::from_utf8(name).unwrap();
            let key = match name.split_once('=') {
                Some((key, _)) => key,
                None => &name,
            };
            let flag = format!("--{name}");
            match names.contains(&key) {
                true => assert!(parse_args([flag.clone()], &names).is_ok(), "{flag}"),
                false => assert!(parse_args([flag.clone()], &names).is_err(), "{flag}"),
            }
            assert!(parse_args([name.clone()], &names).is_err(), "{name}");
        }
    }

    #[test]
    fn absent_flags_take_their_defaults() {
        let none = Flags::parse([]).expect("defaults parse");
        assert_eq!(
            none,
            Flags {
                runtime: "/run/voxl".into(),
            }
        );
        let given = FLAGS.map(|f| format!("--{}={}", f.flag().name, f.flag().default));
        assert_eq!(Flags::parse(given), Ok(none));
    }

    #[test]
    fn a_malformed_flag_is_refused_naming_it() {
        assert_eq!(
            Flags::parse(["--runtime".into()]),
            Err(FlagError::Malformed {
                flag: "runtime",
                value: Given::Alone,
                takes: "a folder's path",
            })
        );
        assert_eq!(
            Flags::parse(["--runtime=".into()]),
            Err(FlagError::Malformed {
                flag: "runtime",
                value: Given::Value(String::new()),
                takes: "a folder's path",
            })
        );
        assert!(matches!(
            Flags::parse(["--resize-scale=2".into()]),
            Err(FlagError::Unknown(_))
        ));
        assert!(matches!(
            Flags::parse(["--audio-enabled=false".into()]),
            Err(FlagError::Unknown(_))
        ));
    }
}
