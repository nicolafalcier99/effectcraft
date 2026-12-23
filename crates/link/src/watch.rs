//! Noticing that a linked project was saved.
//!
//! A `.craftlink` footage item shows a project of the other application. The link file itself
//! does not change when that project is saved, so the footage watcher of the engine (which looks
//! at the footage file only) never sees the save. Here both files are stamped: the link file and
//! the project it points to.
//!
//! [`link_stamp`] and [`changed`] are the two questions. [`LinkWatch`] keeps the answers for all
//! link items of a project and says which of them must be reloaded. [`Watcher`] asks it from a
//! worker thread about once a second and wakes the interface only when there is something to
//! reload, so a project on a slow share never holds up the interface and an idle window never
//! redraws for a link that did not change.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use craft_link::linkfile::{self, LinkFile};
use craft_link::{App, Stamp};

/// The stamp of a link file and of the project it points to (`None`: the link file cannot be
/// read as a link, or the project is not there right now).
pub type LinkStamp = (Stamp, Option<Stamp>);

/// How often the [`Watcher`] looks while the window is in front.
pub const FOCUSED_INTERVAL: Duration = Duration::from_secs(1);
/// How often while another application has the front (a second screen). Coming back to the front
/// is a look at once.
pub const UNFOCUSED_INTERVAL: Duration = Duration::from_secs(3);

/// Whether `path` is a link file (by its extension).
pub fn is_link_path(path: &str) -> bool {
    linkfile::is_link_file(Path::new(path))
}

/// The stamp of `link_file` and of the project it points to, as they are on disk now. `None`
/// when the link file is missing.
pub fn link_stamp(link_file: &Path) -> Option<(Stamp, Option<Stamp>)> {
    let own = linkfile::stamp_of(link_file)?;
    let project = LinkFile::read(link_file).ok().and_then(|link| project_stamp(&link, link_file));
    Some((own, project))
}

/// The stamp of the project `link` (read from `link_file`) points to. Only what this application
/// can show is stamped, as `footage::open` of this crate decides it: a FilmCraft project by its
/// extension that is a regular file. A link may name a folder or a device, whose time moves with
/// no save at all, and that must never be a reload.
fn project_stamp(link: &LinkFile, link_file: &Path) -> Option<Stamp> {
    let project = shown_project(link, link_file)?;
    if !project.is_file() {
        return None;
    }
    linkfile::stamp_of(&project)
}

/// The project the link file at `link_file` points to, when it is one this application shows (a
/// FilmCraft project by its extension), on disk right now or not. `None` when the file cannot be
/// read as such a link.
pub fn project_of(link_file: &Path) -> Option<PathBuf> {
    shown_project(&LinkFile::read(link_file).ok()?, link_file)
}

fn shown_project(link: &LinkFile, link_file: &Path) -> Option<PathBuf> {
    if link.app != App::Filmcraft {
        return None;
    }
    let project = link.project_path(link_file);
    let named = project.extension().is_some_and(|x| x.eq_ignore_ascii_case(App::Filmcraft.project_extension()));
    named.then_some(project)
}

/// Whether the item must be reloaded: the link file or its project is not what `seen` says.
///
/// A file that cannot be stamped right now is not a change: an application that saves by delete
/// and rename leaves a moment with no file, and the reload waits until the file is back.
pub fn changed(link_file: &Path, seen: &(Stamp, Option<Stamp>)) -> bool {
    link_stamp(link_file).is_some_and(|now| moved(seen, &now))
}

/// The rule of [`changed`], on two stamps.
fn moved(seen: &LinkStamp, now: &LinkStamp) -> bool {
    now.0 != seen.0 || (now.1.is_some() && now.1 != seen.1)
}

/// The stamps last seen of the link items of a project.
#[derive(Debug, Default)]
pub struct LinkWatch {
    seen: HashMap<String, LinkStamp>,
    /// The stamps of paths no longer given: one that comes back with another is reported.
    gone: HashMap<String, LinkStamp>,
    /// Link files that could not be stamped when first looked at.
    absent: HashSet<String>,
}

impl LinkWatch {
    pub fn new() -> Self {
        Self::default()
    }

    /// Stamp `link_files` (the paths of the project's link items) and return the ones to reload:
    /// those whose link file or project changed since the last look. A path seen for the first
    /// time is only remembered, unless its link file was away at an earlier look: its return is a
    /// change. A path no longer given keeps its stamp: coming back changed is a change too.
    pub fn poll<'a>(&mut self, link_files: impl IntoIterator<Item = &'a str>) -> Vec<String> {
        let mut seen = HashMap::new();
        let mut absent = HashSet::new();
        let mut reload = Vec::new();
        for path in link_files {
            // Two items of one link file: one look.
            if seen.contains_key(path) {
                continue;
            }
            let kept = match (self.seen.get(path).or_else(|| self.gone.get(path)).copied(), link_stamp(Path::new(path))) {
                (Some(old), Some(now)) => {
                    if moved(&old, &now) {
                        reload.push(path.to_string());
                    }
                    // A project that is away for a moment keeps its last stamp, so coming back
                    // unchanged is not a reload and coming back saved is one.
                    (now.0, now.1.or(old.1))
                }
                (None, Some(now)) => {
                    if self.absent.contains(path) {
                        reload.push(path.to_string());
                    }
                    now
                }
                (Some(old), None) => old,
                (None, None) => {
                    absent.insert(path.to_string());
                    continue;
                }
            };
            seen.insert(path.to_string(), kept);
        }
        self.gone.extend(self.seen.drain().filter(|(path, _)| !seen.contains_key(path)));
        self.gone.retain(|path, _| !seen.contains_key(path));
        self.seen = seen;
        self.absent = absent;
        reload
    }
}

/// How long after a link item could not be read it is read again; doubled for each further
/// failure, up to [`LONGEST_RETRY`].
pub const FIRST_RETRY: Duration = Duration::from_secs(6);
/// The longest wait between two tries.
pub const LONGEST_RETRY: Duration = Duration::from_secs(60);

#[derive(Debug)]
struct Waiting {
    /// When to try again (`None`: being tried, or done).
    due: Option<Instant>,
    delay: Duration,
    failed: bool,
}

/// The link files to read again because reading them failed.
#[derive(Debug, Default)]
pub struct Retry {
    waiting: HashMap<String, Waiting>,
}

impl Retry {
    /// `path` could not be read: it is due again after a pause. One already waiting keeps its time.
    pub fn failed(&mut self, path: &str, now: Instant) {
        let w = self.waiting.entry(path.to_string()).or_insert(Waiting { due: None, delay: Duration::ZERO, failed: false });
        w.failed = true;
        if w.due.is_none() {
            w.delay = (w.delay * 2).clamp(FIRST_RETRY, LONGEST_RETRY);
            w.due = now.checked_add(w.delay);
        }
    }

    /// `path` was read: whether it had failed before. The pause it reached is kept, so that a
    /// link that opens but whose frames fail is not asked faster and faster again.
    pub fn done(&mut self, path: &str) -> bool {
        self.waiting.get_mut(path).is_some_and(|w| {
            w.due = None;
            std::mem::take(&mut w.failed)
        })
    }

    /// Start over for `path` (its project was saved).
    pub fn forget(&mut self, path: &str) {
        self.waiting.remove(path);
    }

    /// The paths due at `now`, each once.
    pub fn take_due(&mut self, now: Instant) -> Vec<String> {
        self.waiting
            .iter_mut()
            .filter(|(_, w)| w.due.is_some_and(|due| due <= now))
            .map(|(path, w)| {
                w.due = None;
                path.clone()
            })
            .collect()
    }

    /// How long until the next path is due (`None`: nothing waits).
    pub fn next_in(&self, now: Instant) -> Option<Duration> {
        self.waiting.values().filter_map(|w| w.due).min().map(|due| due.saturating_duration_since(now))
    }
}

/// What the interface and the worker of a [`Watcher`] share.
#[derive(Default)]
struct Shared {
    paths: Vec<String>,
    focused: bool,
    reload: Vec<String>,
    looks: u64,
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The desktop app's link watcher: a worker thread that stamps the link files and their projects
/// and hands over ([`Watcher::take`]) the link files to reload, waking the interface through the
/// callback given to [`Watcher::start`]. The interface tells it what to watch and whether the
/// window is in front; nothing watched means the thread sleeps. Dropping the watcher ends the
/// thread.
pub struct Watcher {
    tx: SyncSender<()>,
    shared: Arc<Mutex<Shared>>,
    paths: Vec<String>,
    focused: Option<bool>,
}

impl Watcher {
    /// Start the worker; `wake` runs on the worker whenever there is something to
    /// [`Watcher::take`]. `None` where there are no threads (the web app) or one could not be
    /// started.
    pub fn start(wake: impl Fn() + Send + Sync + 'static) -> Option<Watcher> {
        Self::start_with(wake, FOCUSED_INTERVAL, UNFOCUSED_INTERVAL)
    }

    /// [`Watcher::start`] with its own intervals (tests).
    pub fn start_with(wake: impl Fn() + Send + Sync + 'static, focused: Duration, unfocused: Duration) -> Option<Watcher> {
        if cfg!(target_arch = "wasm32") {
            return None;
        }
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let shared = Arc::new(Mutex::new(Shared { focused: true, ..Default::default() }));
        let input = Arc::clone(&shared);
        std::thread::Builder::new().name("craft-link-watch".into()).spawn(move || watch(&rx, &input, &wake, focused, unfocused)).ok()?;
        Some(Watcher { tx, shared, paths: Vec::new(), focused: None })
    }

    /// The link files to watch: the paths of the project's link items. A changed set is looked at
    /// at once.
    pub fn set_watched(&mut self, mut paths: Vec<String>) {
        paths.sort();
        paths.dedup();
        if paths != self.paths {
            self.paths.clone_from(&paths);
            lock(&self.shared).paths = paths;
            let _ = self.tx.try_send(());
        }
    }

    /// Whether the window is in front; coming back to the front is a look at once.
    pub fn set_focused(&mut self, focused: bool) {
        if self.focused != Some(focused) {
            self.focused = Some(focused);
            lock(&self.shared).focused = focused;
            let _ = self.tx.try_send(());
        }
    }

    /// The link files whose project (or own file) changed since the last call, once. Empty while
    /// nothing changed.
    pub fn take(&self) -> Vec<String> {
        std::mem::take(&mut lock(&self.shared).reload)
    }

    /// How many times the worker has looked at the disk.
    pub fn looks(&self) -> u64 {
        lock(&self.shared).looks
    }
}

/// The watcher's worker: wait for a message or the interval, look, report only changes.
fn watch(rx: &Receiver<()>, shared: &Mutex<Shared>, wake: &(dyn Fn() + Send + Sync), focused_every: Duration, unfocused_every: Duration) {
    let mut seen = LinkWatch::new();
    let mut paths: Vec<String> = Vec::new();
    let mut focused = true;
    loop {
        let msg = if paths.is_empty() {
            rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            rx.recv_timeout(if focused { focused_every } else { unfocused_every })
        };
        if matches!(msg, Err(RecvTimeoutError::Disconnected)) {
            return;
        }
        {
            let next = lock(shared);
            paths.clone_from(&next.paths);
            focused = next.focused;
        }
        // The disk is looked at with the lock released.
        let reload = seen.poll(paths.iter().map(String::as_str));
        let mut out = lock(shared);
        out.looks += 1;
        let found = !reload.is_empty();
        for path in reload {
            if !out.reload.contains(&path) {
                out.reload.push(path);
            }
        }
        drop(out);
        if found {
            wake();
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    /// An empty folder of this test's own under the system's temporary folder.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("effectcraft-link-watch-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A project file and a link file pointing to it.
    fn linked(dir: &Path) -> (PathBuf, PathBuf) {
        let project = dir.join("film.fcproj");
        std::fs::write(&project, b"one").unwrap();
        let link = dir.join("film - Sequence.craftlink");
        LinkFile::new_for(App::Filmcraft, &project, &link, "1", "Sequence").write(&link).unwrap();
        (project, link)
    }

    /// Wait (at most 10 s) until `ready`: a slow machine's worker gets there late, never early.
    fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
        let t0 = std::time::Instant::now();
        while !ready() {
            assert!(t0.elapsed() < Duration::from_secs(10), "{what} within 10 s");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_saved_project_is_a_change_and_an_untouched_one_is_not() {
        let dir = folder("saved");
        let (project, link) = linked(&dir);
        let seen = link_stamp(&link).unwrap();
        assert!(seen.1.is_some(), "the project is stamped through the link file");
        assert!(!changed(&link, &seen));
        // Another length: the stamp moves whatever the clock's resolution is.
        std::fs::write(&project, b"saved again").unwrap();
        assert!(changed(&link, &seen));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_project_away_for_a_moment_waits_and_reloads_when_it_is_back_saved() {
        let dir = folder("away");
        let (project, link) = linked(&dir);
        let path = link.to_string_lossy().to_string();
        let mut watch = LinkWatch::new();
        assert!(watch.poll([path.as_str()]).is_empty(), "the first look only remembers");
        assert!(watch.poll([path.as_str()]).is_empty(), "nothing changed");
        std::fs::remove_file(&project).unwrap();
        assert!(watch.poll([path.as_str()]).is_empty(), "a save in progress is not a reload");
        std::fs::write(&project, b"saved again").unwrap();
        assert_eq!(watch.poll([path.as_str()]), vec![path.clone()]);
        assert!(watch.poll([path.as_str()]).is_empty(), "reported once");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_named_as_a_project_is_never_a_change() {
        let dir = folder("folder");
        let project = dir.join("film.fcproj");
        std::fs::create_dir_all(&project).unwrap();
        let link = dir.join("film - Sequence.craftlink");
        LinkFile::new_for(App::Filmcraft, &project, &link, "1", "Sequence").write(&link).unwrap();
        let seen = link_stamp(&link).unwrap();
        assert!(seen.1.is_none(), "only a regular file is a project");
        // A file made inside moves the folder's time: still no save of a project.
        std::fs::write(project.join("inside"), b"x").unwrap();
        assert!(!changed(&link, &seen));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_link_file_has_no_stamp_and_is_never_reported() {
        let dir = folder("missing");
        let link = dir.join("gone.craftlink");
        assert!(link_stamp(&link).is_none());
        let path = link.to_string_lossy().to_string();
        let mut watch = LinkWatch::new();
        assert!(watch.poll([path.as_str()]).is_empty());
        assert!(watch.poll([path.as_str()]).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_link_file_that_was_away_is_reported_when_it_is_there() {
        let dir = folder("returns");
        let (project, link) = linked(&dir);
        std::fs::remove_file(&link).unwrap();
        let path = link.to_string_lossy().to_string();
        let mut watch = LinkWatch::new();
        assert!(watch.poll([path.as_str()]).is_empty());
        LinkFile::new_for(App::Filmcraft, &project, &link, "1", "Sequence").write(&link).unwrap();
        assert_eq!(watch.poll([path.as_str()]), vec![path.clone()]);
        assert!(watch.poll([path.as_str()]).is_empty(), "reported once");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_link_given_again_is_reported_once_if_its_project_was_saved_meanwhile() {
        let dir = folder("given-again");
        let (project, link) = linked(&dir);
        let path = link.to_string_lossy().to_string();
        let mut watch = LinkWatch::new();
        assert!(watch.poll([path.as_str()]).is_empty());
        assert!(watch.poll([]).is_empty());
        assert!(watch.poll([path.as_str()]).is_empty(), "not saved meanwhile");
        assert!(watch.poll([]).is_empty());
        std::fs::write(&project, b"saved again").unwrap();
        assert!(watch.poll([]).is_empty());
        assert_eq!(watch.poll([path.as_str()]), vec![path.clone()]);
        assert!(watch.poll([path.as_str()]).is_empty(), "reported once");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_reload_that_failed_once_is_tried_again_and_is_then_done() {
        let mut retry = Retry::default();
        let now = Instant::now();
        assert!(!retry.done("a"), "nothing failed");
        retry.failed("a", now);
        assert!(retry.take_due(now).is_empty(), "not at once");
        assert_eq!(retry.next_in(now), Some(FIRST_RETRY));
        assert_eq!(retry.take_due(now + FIRST_RETRY), vec!["a".to_string()]);
        assert!(retry.take_due(now + LONGEST_RETRY).is_empty(), "handed over once");
        assert!(retry.done("a"), "it had failed");
        assert_eq!(retry.next_in(now), None);
        assert!(!retry.done("a"));
        retry.failed("a", now);
        assert_eq!(retry.next_in(now), Some(FIRST_RETRY * 2));
        retry.forget("a");
        assert_eq!(retry.next_in(now), None);
    }

    #[test]
    fn the_worker_wakes_the_interface_for_a_saved_project_only() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let dir = folder("worker");
        let (project, link) = linked(&dir);
        let path = link.to_string_lossy().to_string();
        let wakes = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&wakes);
        let tick = Duration::from_millis(20);
        let Some(mut w) = Watcher::start_with(
            move || {
                counter.fetch_add(1, Ordering::SeqCst);
            },
            tick,
            tick,
        ) else {
            return;
        };
        w.set_focused(true);
        w.set_watched(vec![path.clone()]);
        // Three more looks: one may have begun before the link was given, the next remembers it,
        // the third finds it unchanged.
        let before = w.looks();
        wait_until("three looks", || w.looks() >= before + 3);
        assert_eq!(wakes.load(Ordering::SeqCst), 0, "an unchanged link wakes nobody");
        assert!(w.take().is_empty());
        // Saved as applications save: written beside, then renamed over, so the worker never
        // sees a half-written file (which would be two changes).
        let beside = dir.join("film.fcproj.tmp");
        std::fs::write(&beside, b"saved again").unwrap();
        std::fs::rename(&beside, &project).unwrap();
        wait_until("a wake", || wakes.load(Ordering::SeqCst) >= 1);
        assert_eq!(w.take(), vec![path]);
        assert!(w.take().is_empty(), "handed over once");
        drop(w);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
