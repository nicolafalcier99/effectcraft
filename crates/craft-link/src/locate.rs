//! Where the other application's binary is.
//!
//! The places, in the order they are tried, for EffectCraft (FilmCraft follows the same pattern):
//!
//! 1. the environment variable `CRAFT_LINK_EFFECTCRAFT` (`CRAFT_LINK_FILMCRAFT`): a path to a binary;
//! 2. the path given to [`set_override`] (a setting);
//! 3. on macOS the application bundles `EffectCraft Patched.app` and then `EffectCraft.app`, each in
//!    `~/Applications` and then in `/Applications`;
//! 4. next to the running executable: `EffectCraft`, `effectcraft`, `effectcraft-cli`;
//! 5. `effectcraft-cli` in a folder of `PATH`.
//!
//! A `PATH` folder or a home folder that is not a full path is left out: it would be read from the
//! working folder, and a program lying in whatever folder a project was opened from must not be
//! started as the helper.
//!
//! A binary whose file name starts with `effectcraft-cli` (`filmcraft-cli`) is started with the
//! argument `link-serve`, any other with `--link-serve`.
//!
//! [`candidates_in`] builds that list from values handed to it and touches neither the environment
//! nor the disk; [`candidates`], [`find`] and [`app_bundle`] read the real environment and keep the
//! files that exist.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use crate::error::LinkError;
use crate::proto::{App, SERVE_FLAG, SERVE_SUBCOMMAND};

/// A program to start as a helper, with the arguments that make it serve.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Helper {
    pub program: PathBuf,
    pub args: Vec<String>,
}

impl Helper {
    /// The helper for a binary of `app` at `program`. The arguments follow the file name: the
    /// command line tool takes the subcommand, anything else the flag.
    pub fn for_program(app: App, program: PathBuf) -> Self {
        let cli = names(app).cli;
        let is_cli = program.file_name().and_then(OsStr::to_str).is_some_and(|name| name.to_ascii_lowercase().starts_with(cli));
        let arg = if is_cli { SERVE_SUBCOMMAND } else { SERVE_FLAG };
        Self { program, args: vec![arg.to_owned()] }
    }
}

/// The names one application goes by on disk and in the environment.
struct Names {
    /// The environment variable that names the binary.
    variable: &'static str,
    /// The executable inside the macOS bundle, and the bundle's own name.
    gui: &'static str,
    /// The executable as cargo builds it.
    lower: &'static str,
    /// The command line tool.
    cli: &'static str,
}

fn names(app: App) -> Names {
    match app {
        App::Effectcraft => Names { variable: "CRAFT_LINK_EFFECTCRAFT", gui: "EffectCraft", lower: "effectcraft", cli: "effectcraft-cli" },
        App::Filmcraft => Names { variable: "CRAFT_LINK_FILMCRAFT", gui: "FilmCraft", lower: "filmcraft", cli: "filmcraft-cli" },
    }
}

/// The environment variable that names `app`'s binary: `CRAFT_LINK_EFFECTCRAFT`, `CRAFT_LINK_FILMCRAFT`.
pub fn env_var(app: App) -> &'static str {
    names(app).variable
}

/// What a search starts from. [`Search::from_environment`] fills it for this process; tests fill
/// it by hand.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Search {
    /// The value of the application's environment variable ([`env_var`]). Empty counts as unset.
    pub env: Option<OsString>,
    /// The path given to [`set_override`].
    pub overridden: Option<PathBuf>,
    /// The home folder, for `~/Applications`. Used only when it is a full path.
    pub home: Option<PathBuf>,
    /// The folders the running executable is in: as it was started and, when that is a link, where
    /// the link leads.
    pub exe_dirs: Vec<PathBuf>,
    /// The value of `PATH`. Its folders that are not full paths are skipped.
    pub path: Option<OsString>,
    /// Whether application bundles are looked for (macOS).
    pub bundles: bool,
}

impl Search {
    /// The search of this process for `app`: its environment, the override, its own executable.
    pub fn from_environment(app: App) -> Self {
        let mut exe_dirs: Vec<PathBuf> = Vec::new();
        if let Ok(exe) = std::env::current_exe() {
            let real = exe.canonicalize().ok();
            for exe in [Some(exe), real].into_iter().flatten() {
                if let Some(dir) = exe.parent()
                    && !exe_dirs.iter().any(|known| known.as_path() == dir)
                {
                    exe_dirs.push(dir.to_path_buf());
                }
            }
        }
        Self {
            env: std::env::var_os(names(app).variable).filter(|value| !value.is_empty()).map(|value| absolute(PathBuf::from(value)).into_os_string()),
            overridden: current_override(app).map(absolute),
            home: std::env::var_os("HOME").filter(|value| !value.is_empty()).map(PathBuf::from),
            exe_dirs,
            path: std::env::var_os("PATH"),
            bundles: cfg!(target_os = "macos"),
        }
    }
}

/// A relative path made absolute from the working folder, so that the file that is checked is the
/// file that is started (a bare name would be looked up on `PATH` when started).
fn absolute(path: PathBuf) -> PathBuf {
    std::path::absolute(&path).unwrap_or(path)
}

/// A program's file name on this system: `.exe` is added on Windows.
fn executable(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

/// The application bundles of `app` in the order they are tried: the patched build before the
/// plain one, and the user's `Applications` folder before the system's.
fn bundle_dirs(app: App, home: Option<&Path>) -> Vec<PathBuf> {
    let gui = names(app).gui;
    let mut dirs = Vec::new();
    for bundle in [format!("{gui} Patched.app"), format!("{gui}.app")] {
        if let Some(home) = home {
            dirs.push(home.join("Applications").join(&bundle));
        }
        dirs.push(Path::new("/Applications").join(&bundle));
    }
    dirs
}

/// Every place `app`'s binary is looked for, in order, whether a file is there or not. Reads
/// neither the environment nor the disk.
pub fn candidates_in(app: App, search: &Search) -> Vec<Helper> {
    let n = names(app);
    let mut programs: Vec<PathBuf> = Vec::new();
    if let Some(value) = search.env.as_ref().filter(|value| !value.is_empty()) {
        programs.push(PathBuf::from(value));
    }
    if let Some(program) = search.overridden.as_ref().filter(|program| !program.as_os_str().is_empty()) {
        programs.push(program.clone());
    }
    if search.bundles {
        for bundle in bundle_dirs(app, search.home.as_deref().filter(|home| home.has_root())) {
            programs.push(bundle.join("Contents").join("MacOS").join(n.gui));
        }
    }
    for dir in &search.exe_dirs {
        for name in [n.gui, n.lower, n.cli] {
            programs.push(dir.join(executable(name)));
        }
    }
    if let Some(path) = &search.path {
        for dir in std::env::split_paths(path) {
            // An empty entry or `.` or `bin` means the working folder: never a place to take a program from.
            if dir.has_root() {
                programs.push(dir.join(executable(n.cli)));
            }
        }
    }
    let mut helpers: Vec<Helper> = Vec::new();
    for program in programs {
        if !helpers.iter().any(|known| known.program == program) {
            helpers.push(Helper::for_program(app, program));
        }
    }
    helpers
}

/// The helpers whose program `is_file`, in the order given.
fn keep_files(helpers: Vec<Helper>, is_file: impl Fn(&Path) -> bool) -> Vec<Helper> {
    helpers.into_iter().filter(|helper| is_file(&helper.program)).collect()
}

/// The helpers that are files on disk, each file once (on a file system that ignores case
/// `EffectCraft` and `effectcraft` next to the executable are one file).
fn existing(helpers: Vec<Helper>) -> Vec<Helper> {
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut kept = Vec::new();
    for helper in keep_files(helpers, Path::is_file) {
        let real = helper.program.canonicalize().unwrap_or_else(|_| helper.program.clone());
        if !seen.contains(&real) {
            seen.push(real);
            kept.push(helper);
        }
    }
    kept
}

/// What [`find`] says when no candidate is a file: what was set and is wrong, then what to do.
fn not_found_message(app: App, search: &Search) -> String {
    let n = names(app);
    let mut parts: Vec<String> = Vec::new();
    if let Some(value) = search.env.as_ref().filter(|value| !value.is_empty()) {
        parts.push(format!("{} is set to {}, which is not a file", n.variable, Path::new(value).display()));
    }
    if let Some(program) = search.overridden.as_ref().filter(|program| !program.as_os_str().is_empty()) {
        parts.push(format!("the location set for {} ({}) is not a file", n.gui, program.display()));
    }
    if search.bundles {
        parts.push(format!("{} Patched was not found: install it in the Applications folder, or set {} to the path of its binary", n.gui, n.variable));
    } else {
        parts.push(format!("{} was not found: put {} next to this program or on PATH, or set {} to the path of its binary", n.gui, n.cli, n.variable));
    }
    parts.join("; ")
}

/// The binaries of `app` that can be started as a helper, in the order they are tried. Existing
/// files only.
pub fn candidates(app: App) -> Vec<Helper> {
    existing(candidates_in(app, &Search::from_environment(app)))
}

/// The helper to start for `app`: the first of [`candidates`]. `NotFound` says what to do about it.
pub fn find(app: App) -> Result<Helper, LinkError> {
    let search = Search::from_environment(app);
    existing(candidates_in(app, &search)).into_iter().next().ok_or_else(|| LinkError::NotFound(not_found_message(app, &search)))
}

/// The paths set with [`set_override`].
struct Overrides {
    effectcraft: Option<PathBuf>,
    filmcraft: Option<PathBuf>,
}

impl Overrides {
    fn set(&mut self, app: App, program: Option<PathBuf>) {
        let program = program.filter(|program| !program.as_os_str().is_empty());
        match app {
            App::Effectcraft => self.effectcraft = program,
            App::Filmcraft => self.filmcraft = program,
        }
    }

    fn get(&self, app: App) -> Option<PathBuf> {
        match app {
            App::Effectcraft => self.effectcraft.clone(),
            App::Filmcraft => self.filmcraft.clone(),
        }
    }
}

static OVERRIDES: Mutex<Overrides> = Mutex::new(Overrides { effectcraft: None, filmcraft: None });

/// Where `app`'s binary is, from a setting, for the whole process: it wins over everything but the
/// environment variable. `None` (or an empty path) takes the override away.
pub fn set_override(app: App, program: Option<PathBuf>) {
    OVERRIDES.lock().unwrap_or_else(PoisonError::into_inner).set(app, program);
}

/// The path last given to [`set_override`] for `app`.
pub fn current_override(app: App) -> Option<PathBuf> {
    OVERRIDES.lock().unwrap_or_else(PoisonError::into_inner).get(app)
}

/// The bundle a program is the executable of: `X.app` for `X.app/Contents/MacOS/<program>`.
fn bundle_of(program: &Path) -> Option<PathBuf> {
    let macos = program.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    let is_app = bundle.extension().and_then(OsStr::to_str).is_some_and(|extension| extension.eq_ignore_ascii_case("app"));
    let inside = macos.file_name() == Some(OsStr::new("MacOS")) && contents.file_name() == Some(OsStr::new("Contents"));
    if inside && is_app { Some(bundle.to_path_buf()) } else { None }
}

/// The application bundle to open for Edit Original: the bundle of the first of [`candidates`]
/// that is inside one, so the application that opens is the one that serves the link when that one
/// is a bundle. `None` when no bundle is found, and always `None` off macOS.
pub fn app_bundle(app: App) -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    candidates(app).iter().find_map(|helper| bundle_of(&helper.program))
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};

    use crate::proto::App;

    use super::{Helper, Overrides, Search, bundle_of, candidates_in, env_var, keep_files, not_found_message};

    /// A search with every source set, for EffectCraft.
    fn full() -> Search {
        Search {
            env: Some(OsString::from("/dev/build/effectcraft-cli")),
            overridden: Some(PathBuf::from("/chosen/EffectCraft")),
            home: Some(PathBuf::from("/home/n")),
            exe_dirs: vec![PathBuf::from("/run/bin")],
            path: Some(std::env::join_paths([Path::new("/usr/local/bin"), Path::new("/opt/bin")]).unwrap()),
            bundles: true,
        }
    }

    fn programs(helpers: &[Helper]) -> Vec<PathBuf> {
        helpers.iter().map(|helper| helper.program.clone()).collect()
    }

    fn paths(list: &[String]) -> Vec<PathBuf> {
        list.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn the_order_is_environment_override_bundles_next_to_the_executable_then_path() {
        let exe = std::env::consts::EXE_SUFFIX;
        let expected = paths(&[
            "/dev/build/effectcraft-cli".to_owned(),
            "/chosen/EffectCraft".to_owned(),
            "/home/n/Applications/EffectCraft Patched.app/Contents/MacOS/EffectCraft".to_owned(),
            "/Applications/EffectCraft Patched.app/Contents/MacOS/EffectCraft".to_owned(),
            "/home/n/Applications/EffectCraft.app/Contents/MacOS/EffectCraft".to_owned(),
            "/Applications/EffectCraft.app/Contents/MacOS/EffectCraft".to_owned(),
            format!("/run/bin/EffectCraft{exe}"),
            format!("/run/bin/effectcraft{exe}"),
            format!("/run/bin/effectcraft-cli{exe}"),
            format!("/usr/local/bin/effectcraft-cli{exe}"),
            format!("/opt/bin/effectcraft-cli{exe}"),
        ]);
        assert_eq!(programs(&candidates_in(App::Effectcraft, &full())), expected);
    }

    #[test]
    fn filmcraft_is_looked_for_under_its_own_names() {
        let search = Search { env: None, overridden: None, ..full() };
        let found = programs(&candidates_in(App::Filmcraft, &search));
        assert_eq!(found.first(), Some(&PathBuf::from("/home/n/Applications/FilmCraft Patched.app/Contents/MacOS/FilmCraft")));
        assert_eq!(found.last(), Some(&PathBuf::from(format!("/opt/bin/filmcraft-cli{}", std::env::consts::EXE_SUFFIX))));
        assert!(found.iter().all(|program| !program.to_string_lossy().to_lowercase().contains("effectcraft")), "{found:?}");
        assert_ne!(env_var(App::Filmcraft), env_var(App::Effectcraft));
    }

    #[test]
    fn the_command_line_tool_takes_the_subcommand_and_anything_else_the_flag() {
        let args = |app: App, program: &str| Helper::for_program(app, PathBuf::from(program)).args;
        let subcommand = vec!["link-serve".to_owned()];
        let flag = vec!["--link-serve".to_owned()];
        assert_eq!(args(App::Effectcraft, "/a/effectcraft-cli"), subcommand);
        assert_eq!(args(App::Effectcraft, "/a/effectcraft-cli-nightly.exe"), subcommand);
        assert_eq!(args(App::Filmcraft, "/a/filmcraft-cli"), subcommand);
        assert_eq!(args(App::Effectcraft, "/a/EffectCraft"), flag);
        assert_eq!(args(App::Effectcraft, "/a/effectcraft"), flag);
        assert_eq!(args(App::Effectcraft, "/a/effectcraft-cli/EffectCraft"), flag, "the folder's name does not count");
        assert_eq!(args(App::Effectcraft, "/a/filmcraft-cli"), flag, "the other application's tool is not this one's");
        // The rule holds wherever the binary was found, not only for the environment variable.
        for helper in candidates_in(App::Effectcraft, &full()) {
            let is_cli = helper.program.file_name().is_some_and(|name| name.to_string_lossy().starts_with("effectcraft-cli"));
            assert_eq!(helper.args, if is_cli { subcommand.clone() } else { flag.clone() }, "{}", helper.program.display());
        }
    }

    #[test]
    fn what_is_not_given_is_not_searched() {
        assert!(candidates_in(App::Effectcraft, &Search::default()).is_empty());
        assert!(candidates_in(App::Filmcraft, &Search::default()).is_empty());

        let empty = Search { env: Some(OsString::new()), overridden: Some(PathBuf::new()), path: Some(OsString::new()), ..Search::default() };
        assert!(candidates_in(App::Effectcraft, &empty).is_empty(), "empty values count as unset");

        let no_home = Search { bundles: true, ..Search::default() };
        let system_only = programs(&candidates_in(App::Effectcraft, &no_home));
        assert_eq!(system_only.len(), 2);
        assert!(system_only.iter().all(|program| program.starts_with("/Applications")), "{system_only:?}");

        let no_bundles = Search { bundles: false, ..full() };
        let found = programs(&candidates_in(App::Effectcraft, &no_bundles));
        assert!(found.iter().all(|program| !program.to_string_lossy().contains(".app")), "{found:?}");
    }

    #[test]
    fn a_folder_that_is_not_a_full_path_is_never_searched() {
        let path = std::env::join_paths([Path::new("bin"), Path::new("."), Path::new("/opt/bin")]).unwrap();
        let search = Search { home: Some(PathBuf::from("relative/home")), path: Some(path), bundles: true, ..Search::default() };
        let found = programs(&candidates_in(App::Effectcraft, &search));
        assert_eq!(found.len(), 3, "the two system bundles and one PATH folder: {found:?}");
        assert!(found.iter().all(|program| program.starts_with("/Applications") || program.starts_with("/opt/bin")), "{found:?}");
    }

    #[test]
    fn a_place_named_twice_is_tried_once_at_its_first_position() {
        let search = Search {
            env: Some(OsString::from("/same/effectcraft-cli")),
            overridden: Some(PathBuf::from("/same/effectcraft-cli")),
            exe_dirs: vec![PathBuf::from("/same")],
            path: Some(OsString::from("/same")),
            ..Search::default()
        };
        let found = programs(&candidates_in(App::Effectcraft, &search));
        let cli = PathBuf::from("/same/effectcraft-cli");
        if std::env::consts::EXE_SUFFIX.is_empty() {
            assert_eq!(found.iter().filter(|program| **program == cli).count(), 1, "{found:?}");
            assert_eq!(found.first(), Some(&cli));
        }
        let first_of_its_kind = |(index, program): (usize, &PathBuf)| found.iter().position(|other| other == program) == Some(index);
        assert!(found.iter().enumerate().all(first_of_its_kind), "{found:?}");
    }

    #[test]
    fn only_files_are_kept_and_the_order_stays() {
        let all = candidates_in(App::Effectcraft, &full());
        let kept = keep_files(all.clone(), |program| program.starts_with("/Applications") || program.starts_with("/opt/bin"));
        assert_eq!(kept.len(), 3);
        assert!(kept.first().is_some_and(|helper| helper.program.starts_with("/Applications/EffectCraft Patched.app")), "{kept:?}");
        assert!(kept.last().is_some_and(|helper| helper.program.starts_with("/opt/bin")), "{kept:?}");
        assert!(keep_files(all, |_| false).is_empty());
    }

    #[test]
    fn a_bundle_is_recognised_by_its_layout() {
        let inside = Path::new("/Users/n/Applications/EffectCraft Patched.app/Contents/MacOS/EffectCraft");
        assert_eq!(bundle_of(inside), Some(PathBuf::from("/Users/n/Applications/EffectCraft Patched.app")));
        assert_eq!(bundle_of(Path::new("/Applications/FilmCraft.APP/Contents/MacOS/FilmCraft")), Some(PathBuf::from("/Applications/FilmCraft.APP")));
        assert_eq!(bundle_of(Path::new("/repo/target/release/effectcraft-cli")), None);
        assert_eq!(bundle_of(Path::new("/Applications/EffectCraft.app/Contents/Helpers/EffectCraft")), None);
        assert_eq!(bundle_of(Path::new("/Applications/EffectCraft/Contents/MacOS/EffectCraft")), None);
        assert_eq!(bundle_of(Path::new("EffectCraft")), None);
    }

    #[test]
    fn not_found_names_the_variable_and_what_was_set_wrong() {
        let plain = not_found_message(App::Filmcraft, &Search { bundles: true, ..Search::default() });
        assert!(plain.contains("FilmCraft"), "{plain}");
        assert!(plain.contains("CRAFT_LINK_FILMCRAFT"), "{plain}");
        assert!(!plain.contains("is not a file"), "{plain}");

        let wrong = not_found_message(App::Effectcraft, &full());
        assert!(wrong.contains("CRAFT_LINK_EFFECTCRAFT"), "{wrong}");
        assert!(wrong.contains("effectcraft-cli"), "the path the variable holds: {wrong}");
        assert!(wrong.contains("EffectCraft") && wrong.contains("chosen"), "the path of the setting: {wrong}");
        assert!(!wrong.contains("FilmCraft"), "{wrong}");

        let elsewhere = not_found_message(App::Effectcraft, &Search::default());
        assert!(elsewhere.contains("effectcraft-cli") && elsewhere.contains("PATH"), "{elsewhere}");
    }

    #[test]
    fn an_override_belongs_to_one_application_and_can_be_taken_away() {
        let mut overrides = Overrides { effectcraft: None, filmcraft: None };
        overrides.set(App::Effectcraft, Some(PathBuf::from("/chosen/EffectCraft")));
        assert_eq!(overrides.get(App::Effectcraft), Some(PathBuf::from("/chosen/EffectCraft")));
        assert_eq!(overrides.get(App::Filmcraft), None);
        overrides.set(App::Filmcraft, Some(PathBuf::from("/chosen/filmcraft-cli")));
        assert_eq!(overrides.get(App::Effectcraft), Some(PathBuf::from("/chosen/EffectCraft")));
        overrides.set(App::Effectcraft, Some(PathBuf::new()));
        assert_eq!(overrides.get(App::Effectcraft), None, "an empty path is no override");
        overrides.set(App::Filmcraft, None);
        assert_eq!(overrides.get(App::Filmcraft), None);
    }
}
