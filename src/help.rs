//! `--help` and `--version`: printed instead of starting the daemon.

const USAGE: &str = "
Usage: skiff [--runtime DIR] [--backend auto|wayland|x11]
       skiff attach [--runtime DIR] [--accept]
       skiff stats [--runtime DIR]           pipeline metrics and seated session, as JSON
       skiff screenshot [--runtime DIR]      the screen as a PNG on stdout
       skiff open [--runtime DIR] URL        open a URL in the seated viewer's browser
       skiff open [--runtime DIR] --surface [--window ID] URL
                                             show a URL in the seated viewer's web surface
       skiff open [--runtime DIR] --dismiss  dismiss the seated viewer's web surface
       skiff relay ...

Runs the single-seat daemon: streams the desktop as 120 fps AV1 video, 48 kHz Opus audio,
and Apple Pencil Pro stylus input over protobuf Unix sockets (Wayland or X11 on Linux;
Quartz/ScreenCaptureKit on macOS). `skiff attach` opens a session control stream over ssh
(or accepts socket-activated connections persistently with `--accept`); a second viewer
cleanly displaces the first.

Flags:
";

const END: &str = "
  -h, --help                    print this and exit
  -V, --version                 print the version and exit
";

fn help(version: &str) -> String {
    format!(
        "skiff {version}: low-latency single-seat desktop streaming.\n{USAGE}{}{END}",
        flags()
    )
}

fn flags() -> String {
    crate::FLAGS
        .map(crate::Which::flag)
        .iter()
        .map(|f| format!("  --{:<28}{} (default {})\n", f.name, f.says, f.default))
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Request {
    Help,
    Version,
}

const ASKS: [(&str, Request); 4] = [
    ("-h", Request::Help),
    ("--help", Request::Help),
    ("-V", Request::Version),
    ("--version", Request::Version),
];

fn request(args: &[String]) -> Option<Request> {
    args.iter()
        .filter_map(|a| ASKS.iter().find(|(word, _)| word == a))
        .map(|(_, asks)| *asks)
        .min()
}

pub fn print_if_asked(args: &[String]) -> bool {
    let version = env!("CARGO_PKG_VERSION");
    match request(args) {
        Some(Request::Help) => {
            print!("{}", help(version));
            true
        }
        Some(Request::Version) => {
            println!("{}", crate::version_line());
            true
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_wins_then_version_then_the_daemon() {
        let mut rng = crate::xorshift::Xorshift::new(0x6a09_e667_f3bc_c908);
        let words = [
            "-h",
            "--help",
            "-V",
            "--version",
            "--runtime",
            "/run/skiff",
            "-help",
            "--helpx",
            "-v",
            "--Version",
            "help",
            "version",
            "-",
            "--",
        ];
        for _ in 0..20_000 {
            let args: Vec<String> = (0..rng.below(6))
                .map(|_| words[rng.below(words.len() as u64) as usize].to_string())
                .collect();
            let has = |w: &[&str]| args.iter().any(|a| w.contains(&a.as_str()));
            let want = match (has(&["-h", "--help"]), has(&["-V", "--version"])) {
                (true, true | false) => Some(Request::Help),
                (false, true) => Some(Request::Version),
                (false, false) => None,
            };
            assert_eq!(request(&args), want, "{args:?}");
        }
    }

    #[test]
    fn the_help_lists_every_flag_with_its_default() {
        let text = help("0");
        for f in crate::FLAGS.map(crate::Which::flag) {
            let lines: Vec<&str> = text
                .lines()
                .filter(|l| l.trim_start().starts_with(&format!("--{} ", f.name)))
                .collect();
            assert_eq!(lines.len(), 1, "--{}", f.name);
            assert!(lines[0].contains(f.says), "{}", lines[0]);
            assert!(
                lines[0].ends_with(&format!("(default {})", f.default)),
                "{}",
                lines[0]
            );
        }
        let listed = text.lines().filter(|l| l.starts_with("  --")).count();
        assert_eq!(listed, crate::FLAGS.len());
    }
}
