//! `EffectCraft --link-serve`: the application's own binary as a Craft Link helper.
//!
//! FilmCraft starts this program with that one flag to show an EffectCraft composition in a
//! timeline with no render in between (a dynamic link). The helper has no window: requests come
//! on standard input, answers go to standard output and nothing else is written there (log lines
//! go to standard error).
//!
//! `main` asks [`wanted`] before anything else and, when it is, calls [`run`] and ends. That is
//! before the launch profile, the session log file, the crash reporter, the launch marker, the
//! settings, the update check and the control port: a helper starts none of them, because the
//! user has the same project open in the real application at the same time.

use std::ffi::{OsStr, OsString};
use std::process::ExitCode;

/// The flag that makes this program a helper. The same text as `craft_link::proto::SERVE_FLAG`,
/// which is what FilmCraft passes; kept here so the application depends on the serving crate only.
const SERVE_FLAG: &str = "--link-serve";

/// Whether this start is a Craft Link helper: one of the arguments (after the program name) is
/// exactly `--link-serve`. Arguments after `--` are files, so a file of that name is not the flag.
pub fn wanted(args: impl Iterator<Item = OsString>) -> bool {
    for arg in args {
        if arg.as_os_str() == OsStr::new("--") {
            return false;
        }
        if arg.as_os_str() == OsStr::new(SERVE_FLAG) {
            return true;
        }
    }
    false
}

/// Serve link requests on standard input and output until FilmCraft says `quit` or closes the
/// input. A failure is one line on standard error and a failing exit code.
pub fn run() -> ExitCode {
    effectcraft_link_host::host::run()
}

#[cfg(test)]
mod tests {
    use super::wanted;
    use std::ffi::OsString;

    fn args(list: &[&str]) -> std::vec::IntoIter<OsString> {
        list.iter().map(|a| OsString::from(*a)).collect::<Vec<OsString>>().into_iter()
    }

    #[test]
    fn the_flag_makes_a_helper_wherever_it_stands_among_the_options() {
        assert!(wanted(args(&["--link-serve"])));
        assert!(wanted(args(&["--empty", "--link-serve"])));
        assert!(wanted(args(&["--link-serve", "a.ecproj"])));
    }

    #[test]
    fn an_ordinary_start_is_not_a_helper() {
        assert!(!wanted(args(&[])));
        assert!(!wanted(args(&["a.ecproj"])));
        assert!(!wanted(args(&["--control", "9877", "--demo"])));
    }

    #[test]
    fn only_the_exact_flag_counts() {
        assert!(!wanted(args(&["link-serve"])));
        assert!(!wanted(args(&["--link-serve=1"])));
        assert!(!wanted(args(&["--link-server"])));
        assert!(!wanted(args(&["-link-serve"])));
    }

    #[test]
    fn a_file_named_like_the_flag_stays_a_file() {
        assert!(!wanted(args(&["--", "--link-serve"])));
        assert!(!wanted(args(&["--demo", "--", "--link-serve"])));
    }
}
