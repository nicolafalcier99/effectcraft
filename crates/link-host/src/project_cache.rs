//! The projects a helper holds open, each in its own session with no window.
//!
//! A project is opened READ ONLY. The user has the same file open in the real application at the
//! same time, so nothing may be written beside it or about it: no project lock file, no auto-save,
//! no recovery sentinel, no recent-files entry, no settings. All of those are written by the
//! engine only through a session's settings store ([`Session::config`]), and the sessions made
//! here have none. The lock file comes from the command line tool's own `--save` path, which is
//! never taken here.
//!
//! [`ProjectCache::get`] looks at the project file's stamp on every call and reads the file again
//! when it changed, so a save in EffectCraft shows without the client asking for `open` again. A
//! file that cannot be read at that moment (it is being written, or it is briefly not there) is
//! tried again for up to [`RETRY_FOR`]; after that the last good load is kept, with its old stamp.
//!
//! The files a project reads change without the project being saved: a picture replaced, a movie
//! exported again, a linked FilmCraft project saved. [`Loaded::refresh_footage`] looks at them, at
//! most once every [`FOOTAGE_CHECK_EVERY`], and lets go of what was made from a changed one.
//! After each load it also reads the linked sequences once, as the window does when a project
//! opens: one saved while the project was closed may have another size or length now. One that
//! cannot be read is tried again after a pause that grows.
//! Nothing is written, and the stamp of the answers stays the project file's.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use craft_link::linkfile::{is_link_file, stamp_of};
use craft_link::{App, LinkError, LinkFile, Stamp};
use effectcraft_engine::Session;
use effectcraft_engine::project::ItemKind;
use serde_json::json;

/// How many projects stay loaded. One more drops the project used longest ago.
pub const MAX_PROJECTS: usize = 4;
/// How long a project file that cannot be read is tried again before giving up.
pub const RETRY_FOR: Duration = Duration::from_secs(2);
/// How often, at most, the files a loaded project reads are looked at.
pub const FOOTAGE_CHECK_EVERY: Duration = Duration::from_secs(1);
/// The pause before a linked sequence that could not be read is tried again. It doubles with each
/// try that fails, up to [`LINK_RETRY_MAX`]: a helper that does not answer must not hold up every
/// frame request.
pub const LINK_RETRY_AFTER: Duration = Duration::from_secs(1);
/// The longest pause between two such tries.
pub const LINK_RETRY_MAX: Duration = Duration::from_secs(60);
/// A larger file is not read: no project is this large, and the helper reads whatever path a
/// request names.
pub const MAX_PROJECT_BYTES: u64 = 1 << 30;
/// The pause between two tries.
const RETRY_EVERY: Duration = Duration::from_millis(50);

/// A project as it was read from its file.
pub struct Loaded {
    /// The stamp of the project file the session's project was read from. Every answer rendered
    /// from this session carries it.
    pub stamp: Stamp,
    /// The session holding the project: the same kind the command line tool renders with
    /// (`effectcraft_host::headless_session`, what `Backend::headless` takes).
    pub session: Session,
    /// What was last seen of the files the engine's own footage check leaves out.
    seen: Seen,
    /// The linked sequences have not been read since the project was last loaded.
    links_unread: bool,
    /// The linked sequences that could not be read.
    failed: FailedLinks,
}

/// Link files whose read failed, waiting to be tried again.
#[derive(Default)]
struct FailedLinks {
    paths: BTreeSet<String>,
    /// When the last try ended.
    at: Option<Instant>,
    pause: Duration,
}

/// The last look at a loaded project's files. The engine keeps the stamps of the footage files
/// itself ([`Session::footage_stamps`]).
#[derive(Default)]
struct Seen {
    at: Option<Instant>,
    /// By link file: the stamp of the FilmCraft project it shows.
    links: HashMap<String, Option<Stamp>>,
    /// By file of an enabled proxy.
    proxies: HashMap<String, Option<(u64, u128)>>,
}

/// Remember `now` as the stamp of `path` and say whether it is another one than before. A file
/// seen for the first time is only remembered; one that is away for a moment keeps its stamp.
fn moved<T: Copy + PartialEq>(seen: &mut HashMap<String, Option<T>>, path: &str, now: Option<T>) -> bool {
    let old = seen.get(path).copied();
    if old.is_none() || now.is_some() {
        seen.insert(path.to_string(), now);
    }
    old.is_some_and(|old| now.is_some() && now != old)
}

/// The stamp of the FilmCraft project the link file at `link_file` shows; `None` when there is
/// none to look at (only a regular file named as a project is one, as the showing side decides).
fn linked_project_stamp(link_file: &Path) -> Option<Stamp> {
    let link = LinkFile::read(link_file).ok()?;
    if link.app != App::Filmcraft {
        return None;
    }
    let project = link.project_path(link_file);
    let named = project.extension().is_some_and(|x| x.eq_ignore_ascii_case(App::Filmcraft.project_extension()));
    if named && project.is_file() { stamp_of(&project) } else { None }
}

impl Loaded {
    /// Look at the files the project reads, unless that was done less than
    /// [`FOOTAGE_CHECK_EVERY`] ago: footage that changed is read again, and what was decoded and
    /// drawn from it is dropped, so the next render shows the files as they are now.
    pub fn refresh_footage(&mut self) {
        // Here and not at the load: `open` only lists compositions and must not wait for
        // FilmCraft's helper.
        if std::mem::take(&mut self.links_unread) {
            self.read_links();
        } else if self.failed.at.is_some_and(|at| at.elapsed() >= self.failed.pause) {
            self.read_failed_links();
        }
        if self.seen.at.is_none_or(|at| at.elapsed() >= FOOTAGE_CHECK_EVERY) {
            self.look();
        }
    }

    /// The link files that items of the project show.
    fn links(&self) -> Vec<String> {
        self.session
            .project
            .items
            .values()
            .filter_map(|item| match &item.kind {
                ItemKind::Footage(f) if !f.missing && is_link_file(Path::new(&f.path)) => Some(f.path.clone()),
                _ => None,
            })
            .collect()
    }

    /// Read the items of the link files again: the project file holds the size and length they
    /// had when it was saved.
    fn read_links(&mut self) {
        self.failed = FailedLinks::default();
        let links = self.links();
        if links.is_empty() {
            return;
        }
        self.read(&links, LINK_RETRY_AFTER);
        self.session.drain_events();
        self.session.journal.clear();
    }

    /// Try the link files again whose read failed; those no item shows any more are forgotten.
    fn read_failed_links(&mut self) {
        let mut links = self.links();
        links.retain(|path| self.failed.paths.contains(path));
        let pause = self.failed.pause.saturating_mul(2).min(LINK_RETRY_MAX);
        self.failed = FailedLinks::default();
        if links.is_empty() {
            return;
        }
        self.read(&links, pause);
        self.session.drain_events();
        self.session.journal.clear();
    }

    /// Read `links` again. An item that cannot be read keeps what it says, and its file is tried
    /// again after `pause`.
    fn read(&mut self, links: &[String], pause: Duration) {
        let failed = match effectcraft_engine::footage_reload::reload_links(&mut self.session, links) {
            Ok(failed) => failed,
            Err(e) => {
                log::warn!("Craft Link: a linked sequence could not be read again: {e}");
                links.iter().cloned().collect()
            }
        };
        for path in links {
            self.failed.paths.remove(path);
        }
        if !failed.is_empty() {
            log::warn!("Craft Link: {} linked sequence(s) could not be read; trying again in {} s", failed.len(), pause.as_secs());
            self.failed.paths.extend(failed);
            self.failed.pause = pause;
            self.failed.at = Some(Instant::now());
        } else if self.failed.paths.is_empty() {
            self.failed = FailedLinks::default();
        }
    }

    /// The look of [`Loaded::refresh_footage`]. The first one of a file only remembers it.
    fn look(&mut self) {
        let session = &mut self.session;
        // Footage files (and ones that went away or came back): the engine's own check.
        let has_footage = session.project.items.values().any(|i| i.proxy.is_some() || matches!(i.kind, ItemKind::Footage(_)));
        if has_footage && let Err(e) = session.execute_checked("footage.reloadChanged", json!({})) {
            log::warn!("Craft Link: the footage could not be checked: {e}");
        }

        // What that check does not look at: the project behind a link file, and proxies.
        let mut links = Vec::new();
        let mut proxies = Vec::new();
        for item in session.project.items.values() {
            if let ItemKind::Footage(f) = &item.kind
                && !f.missing
                && is_link_file(Path::new(&f.path))
            {
                links.push(f.path.clone());
            }
            if let Some(p) = item.proxy.as_deref().filter(|p| p.enabled && !p.footage.missing) {
                proxies.push(p.footage.path.clone());
            }
        }
        links.retain(|path| moved(&mut self.seen.links, path, linked_project_stamp(Path::new(path))));
        proxies.retain(|path| moved(&mut self.seen.proxies, path, session.services.stamp(path)));
        if !links.is_empty() {
            // Size and length of the sequence may be other ones now.
            self.read(&links, LINK_RETRY_AFTER);
        }
        let session = &mut self.session;
        if !links.is_empty() || !proxies.is_empty() {
            // Also for an item that could not be read now: its old pictures are of another save.
            for path in links.iter().chain(&proxies) {
                session.footage.forget(path);
            }
            session.layer_cache.clear();
        }
        // Nobody shows this session's notices or replays its commands.
        session.drain_events();
        session.journal.clear();
        self.seen.at = Some(Instant::now());
    }
}

/// What is done to every new session before its project is read (attach the GPU compositor).
type Setup = Box<dyn FnMut(&mut Session) + Send>;

/// Reading a loaded project's file again was given up.
struct GaveUp {
    /// What was on disk then (`None`: no file).
    seen: Option<Stamp>,
    at: Instant,
}

struct Entry {
    path: PathBuf,
    loaded: Loaded,
    /// While the file stays as it was when reading it again was given up, the last good load is
    /// used at once instead of waiting on every request; the file is tried once more, without
    /// waiting, each time the retry time has passed.
    gave_up: Option<GaveUp>,
}

/// A project file that could not be opened at all.
struct Refused {
    path: PathBuf,
    seen: Stamp,
    error: LinkError,
    at: Instant,
}

/// One try at reading a project file that failed.
struct Failed {
    /// What was on disk (`None`: no file).
    seen: Option<Stamp>,
    error: LinkError,
    /// Trying again cannot help while the file stays as it is.
    lasting: bool,
}

/// The loaded projects of one helper, at most [`MAX_PROJECTS`].
pub struct ProjectCache {
    /// Least recently used first.
    entries: Vec<Entry>,
    setup: Option<Setup>,
    /// The last project file that could not be opened at all. The same answer is given at once
    /// while the file stays as it is (tried once more each time the retry time has passed).
    refused: Option<Refused>,
    /// The session made for a project that then could not be opened: still empty, used for the
    /// next one.
    spare: Option<Session>,
    retry_for: Duration,
}

impl Default for ProjectCache {
    fn default() -> Self {
        Self::new()
    }
}

impl ProjectCache {
    /// An empty cache. Its sessions render on the CPU, as the command line tool's do without
    /// `--gpu`.
    pub fn new() -> Self {
        ProjectCache { entries: Vec::new(), setup: None, refused: None, spare: None, retry_for: RETRY_FOR }
    }

    /// An empty cache whose every new session is passed to `setup` before its project is read,
    /// for example to attach the GPU compositor (`s.accel = Some(..)`). A settings store `setup`
    /// attaches is taken off again: these sessions persist nothing.
    pub fn with_setup(setup: impl FnMut(&mut Session) + Send + 'static) -> Self {
        ProjectCache { setup: Some(Box::new(setup)), ..Self::new() }
    }

    /// How long a project file that cannot be read is tried again ([`RETRY_FOR`] unless set).
    /// Every other request to the helper waits behind it.
    pub fn set_retry_for(&mut self, wait: Duration) {
        self.retry_for = wait;
    }

    /// The project at `project` (an absolute path), loaded now or before and up to date with its
    /// file. Becomes the most recently used.
    ///
    /// The file's stamp is compared on every call; when it changed, the file is read again into
    /// the same session (as File ▸ Revert does): the session and what `setup` attached to it are
    /// kept, and a read that fails leaves the last good project in place. The engine lets go of
    /// what was decoded from the project's footage on every open, so the first frames after a
    /// save decode their footage again. A file that cannot be read now is tried again for up to
    /// [`RETRY_FOR`], then the last good load is returned with its old stamp. With no earlier
    /// load, a missing file is [`LinkError::NotFound`] and a file EffectCraft cannot open is
    /// [`LinkError::Remote`] with the engine's sentence.
    pub fn get(&mut self, project: &Path) -> Result<&mut Loaded, LinkError> {
        let on_disk = stamp_of(project);
        match self.entries.iter().position(|e| e.path.as_path() == project) {
            Some(i) => {
                let mut entry = self.entries.remove(i);
                if on_disk == Some(entry.loaded.stamp) {
                    entry.gave_up = None;
                } else {
                    let wait = match &entry.gave_up {
                        Some(g) if g.seen == on_disk && g.at.elapsed() < self.retry_for => None,
                        Some(g) if g.seen == on_disk => Some(Duration::ZERO),
                        _ => Some(self.retry_for),
                    };
                    if let Some(wait) = wait {
                        reload(&mut entry, wait);
                    }
                }
                self.entries.push(entry);
            }
            None => {
                let entry = self.first_load(project, on_disk)?;
                while self.entries.len() >= MAX_PROJECTS {
                    // The session is dropped with it: its decoders and caches are freed.
                    self.entries.remove(0);
                }
                self.entries.push(entry);
            }
        }
        match self.entries.last_mut() {
            Some(entry) => Ok(&mut entry.loaded),
            None => Err(LinkError::Io(format!("the project is not loaded: {}", project.display()))),
        }
    }

    /// Forget the project: its session and everything loaded for it are freed. A project that is
    /// not loaded is fine.
    pub fn close(&mut self, project: &Path) {
        self.entries.retain(|e| e.path.as_path() != project);
        if self.refused.as_ref().is_some_and(|r| r.path.as_path() == project) {
            self.refused = None;
        }
    }

    /// Forget every project.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.refused = None;
        self.spare = None;
    }

    /// Whether the project is loaded now.
    pub fn contains(&self, project: &Path) -> bool {
        self.entries.iter().any(|e| e.path.as_path() == project)
    }

    /// How many projects are loaded.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// A project not loaded before: a new session, and the file read into it.
    fn first_load(&mut self, project: &Path, on_disk: Option<Stamp>) -> Result<Entry, LinkError> {
        let Some(first) = on_disk else {
            return Err(not_found(project));
        };
        let wait = match &self.refused {
            Some(r) if r.path.as_path() == project && r.seen == first => {
                if r.at.elapsed() < self.retry_for {
                    // The same file that could not be opened a moment ago: not another wait.
                    return Err(r.error.clone());
                }
                Duration::ZERO
            }
            _ => self.retry_for,
        };
        let mut session = match self.spare.take() {
            Some(s) => s,
            None => self.new_session(),
        };
        let started = Instant::now();
        let failed = loop {
            match attempt(&mut session, project) {
                Ok(stamp) => {
                    self.refused = None;
                    let mut loaded = Loaded { stamp, session, seen: Seen::default(), links_unread: true, failed: FailedLinks::default() };
                    // The files as they are when the project is loaded.
                    loaded.look();
                    return Ok(Entry { path: project.to_path_buf(), loaded, gave_up: None });
                }
                Err(failed) => {
                    // With nothing loaded to show meanwhile, a file that is gone is not waited for.
                    if failed.lasting || failed.seen.is_none() || started.elapsed() >= wait {
                        break failed;
                    }
                }
            }
            std::thread::sleep(RETRY_EVERY);
        };
        // The engine replaces a session's project only after the whole file read well, so this
        // session is as new.
        self.spare = Some(session);
        self.refused = failed.seen.map(|seen| Refused { path: project.to_path_buf(), seen, error: failed.error.clone(), at: Instant::now() });
        Err(failed.error)
    }

    /// A session with no window and nothing that persists.
    fn new_session(&mut self) -> Session {
        let mut s = effectcraft_host::headless_session();
        s.accel_note = Some("Craft Link helper: renders on the CPU".into());
        if let Some(setup) = &mut self.setup {
            setup(&mut s);
        }
        // Read only, whatever `setup` did: without a settings store the engine writes no
        // settings, no recent files, no viewing setup, no recovery sentinel and no auto-save,
        // and it starts no footage check of its own.
        s.config = None;
        s.check_footage_on_open = false;
        // A sequence exported again counts as changed footage too (`Loaded::refresh_footage`).
        s.prefs.import.auto_reload_footage = "all".into();
        s
    }
}

fn not_found(project: &Path) -> LinkError {
    LinkError::NotFound(format!("the project was not found: {}", project.display()))
}

/// Read the project file into `session` once. The stamp is taken BEFORE the file is read: a save
/// that lands in between leaves an older stamp on newer content, which the next call sees as a
/// change and reads again (the other order would hide that save for good).
///
/// On failure the session still holds what it held: the engine reads and checks the whole file
/// before it replaces the project.
fn attempt(session: &mut Session, project: &Path) -> Result<Stamp, Failed> {
    let Some(stamp) = stamp_of(project) else {
        return Err(Failed { seen: None, error: not_found(project), lasting: false });
    };
    let refuse = |error: LinkError| Failed { seen: Some(stamp), error, lasting: true };
    // Never a lossy conversion: that would name another file.
    let Some(path) = project.to_str() else {
        return Err(refuse(LinkError::Io("the project path is not valid text".into())));
    };
    // A request can name anything: a folder, a pipe or a device is not opened (the engine's
    // reader refuses them too), and neither is a file no project is as large as.
    if std::fs::metadata(project).is_ok_and(|m| !m.is_file()) {
        return Err(refuse(LinkError::Remote(format!("not a project file: {path}"))));
    }
    if stamp.size > MAX_PROJECT_BYTES {
        return Err(refuse(LinkError::Remote(format!("too large to be a project file: {path}"))));
    }
    // The engine's own File ▸ Open: project JSON or its XML copy, values brought within limits,
    // footage with a relative path found next to the project file. It reads; it does not write.
    let opened = session.execute_checked("file.open", json!({"path": path}));
    // Nobody shows this session's notices or replays its commands.
    session.drain_events();
    session.journal.clear();
    match opened {
        Ok(_) => Ok(stamp),
        Err(e) => Err(Failed { seen: Some(stamp), error: LinkError::Remote(e.to_string()), lasting: false }),
    }
}

/// The file of a loaded project changed: read it again into the same session. When it cannot be
/// read for `wait`, the entry keeps its last good project and its old stamp.
fn reload(entry: &mut Entry, wait: Duration) {
    let started = Instant::now();
    loop {
        // (the file can be back to what is loaded: a copy put back, a rename undone)
        if stamp_of(&entry.path) == Some(entry.loaded.stamp) {
            entry.gave_up = None;
            return;
        }
        match attempt(&mut entry.loaded.session, &entry.path) {
            Ok(stamp) => {
                entry.loaded.stamp = stamp;
                entry.loaded.links_unread = true;
                entry.gave_up = None;
                // The files the new save names.
                entry.loaded.look();
                return;
            }
            Err(failed) => {
                if failed.lasting || started.elapsed() >= wait {
                    // Said once for each state of the file, not on every later try.
                    if entry.gave_up.as_ref().map(|g| g.seen) != Some(failed.seen) {
                        log::warn!("Craft Link: {} changed but cannot be read ({}); showing it as it was last read", entry.path.display(), failed.error);
                    }
                    entry.gave_up = Some(GaveUp { seen: failed.seen, at: Instant::now() });
                    return;
                }
            }
        }
        std::thread::sleep(RETRY_EVERY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of this test's own, empty.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("craft-link-project-cache-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Save an empty project (or the demo project, which has compositions) at `path`, as the real
    /// application saves: whole, under the final name.
    fn save_project(path: &Path, demo: bool) {
        let mut s = Session::default();
        if demo {
            s.execute("file.openDemoProject", json!({})).unwrap();
        }
        s.execute("file.saveAs", json!({"path": path.to_string_lossy()})).unwrap();
    }

    fn comps(loaded: &Loaded) -> usize {
        loaded.session.project.comps().count()
    }

    fn quick() -> ProjectCache {
        let mut cache = ProjectCache::new();
        cache.retry_for = Duration::from_millis(150);
        cache
    }

    /// Everything in the folder, to show nothing was written beside the project.
    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    /// Finds every linked sequence larger and longer than any project here saved it.
    struct Longer;

    impl effectcraft_engine::Importer for Longer {
        fn probe(&self, path: &str) -> Result<effectcraft_engine::project::Footage, String> {
            Ok(effectcraft_engine::project::Footage {
                path: path.to_string(),
                kind: effectcraft_engine::project::FootageKind::Video,
                has_video: true,
                width: 32,
                height: 18,
                frame_rate: effectcraft_engine::time::FrameRate::new(25, 1),
                duration: effectcraft_engine::time::Tick::from_seconds_f64(2.0),
                ..Default::default()
            })
        }
    }

    #[test]
    fn a_linked_sequence_is_read_again_at_the_first_request_after_a_load() {
        use effectcraft_engine::color::Label;
        use effectcraft_engine::project::{Footage, FootageKind};
        use effectcraft_engine::time::{FrameRate, Tick};
        let dir = folder("links").canonicalize().unwrap();
        let link = dir.join("cut.craftlink");
        std::fs::write(&link, "{}").unwrap();
        let path = dir.join("a.ecproj");
        let mut s = Session::default();
        let saved = Footage {
            path: link.to_string_lossy().into_owned(),
            kind: FootageKind::Video,
            has_video: true,
            width: 16,
            height: 9,
            frame_rate: FrameRate::new(25, 1),
            duration: Tick::from_seconds_f64(1.0),
            ..Default::default()
        };
        std::sync::Arc::make_mut(&mut s.project).add_item("cut", Label::Red, None, ItemKind::Footage(saved));
        s.execute("file.saveAs", json!({"path": path.to_string_lossy()})).unwrap();

        let mut cache = ProjectCache::with_setup(|s| s.importer = Some(std::sync::Arc::new(Longer)));
        let size = |loaded: &Loaded| {
            loaded.session.project.items.values().find_map(|i| match &i.kind {
                ItemKind::Footage(f) => Some((f.width, f.height, f.duration)),
                _ => None,
            })
        };
        let loaded = cache.get(&path).unwrap();
        assert_eq!(size(loaded).map(|(w, ..)| w), Some(16), "loading alone asks nobody");
        loaded.refresh_footage();
        assert_eq!(size(loaded), Some((32, 18, Tick::from_seconds_f64(2.0))));
        assert!(!loaded.session.is_dirty(), "the project is as saved");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// [`Longer`] that fails while `fail` is set, once, and finds the sequence `seconds` long.
    struct Flaky {
        fail: std::sync::Arc<std::sync::atomic::AtomicBool>,
        seconds: std::sync::Arc<std::sync::atomic::AtomicU32>,
    }

    impl effectcraft_engine::Importer for Flaky {
        fn probe(&self, path: &str) -> Result<effectcraft_engine::project::Footage, String> {
            use std::sync::atomic::Ordering;
            if self.fail.swap(false, Ordering::SeqCst) {
                return Err("no answer".into());
            }
            let seconds = f64::from(self.seconds.load(Ordering::SeqCst));
            Ok(effectcraft_engine::project::Footage {
                duration: effectcraft_engine::time::Tick::from_seconds_f64(seconds),
                ..effectcraft_engine::Importer::probe(&Longer, path)?
            })
        }
    }

    #[test]
    fn a_linked_sequence_that_could_not_be_read_is_read_again() {
        use effectcraft_engine::color::Label;
        use effectcraft_engine::project::{Footage, FootageKind};
        use effectcraft_engine::time::{FrameRate, Tick};
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
        let dir = folder("flaky").canonicalize().unwrap();
        let filmcraft = dir.join("cut.fcproj");
        std::fs::write(&filmcraft, "1").unwrap();
        let link = dir.join("cut.craftlink");
        craft_link::LinkFile::new_for(App::Filmcraft, &filmcraft, &link, "1", "cut").write(&link).unwrap();
        let path = dir.join("a.ecproj");
        let mut s = Session::default();
        let saved = Footage {
            path: link.to_string_lossy().into_owned(),
            kind: FootageKind::Video,
            has_video: true,
            width: 16,
            height: 9,
            frame_rate: FrameRate::new(25, 1),
            duration: Tick::from_seconds_f64(1.0),
            ..Default::default()
        };
        std::sync::Arc::make_mut(&mut s.project).add_item("cut", Label::Red, None, ItemKind::Footage(saved));
        s.execute("file.saveAs", json!({"path": path.to_string_lossy()})).unwrap();

        let fail = Arc::new(AtomicBool::new(true));
        let seconds = Arc::new(AtomicU32::new(2));
        let mut cache = {
            let (fail, seconds) = (fail.clone(), seconds.clone());
            ProjectCache::with_setup(move |s| s.importer = Some(Arc::new(Flaky { fail: fail.clone(), seconds: seconds.clone() })))
        };
        let length = |loaded: &Loaded| {
            loaded.session.project.items.values().find_map(|i| match &i.kind {
                ItemKind::Footage(f) => Some(f.duration.seconds()),
                _ => None,
            })
        };
        let pause = LINK_RETRY_AFTER + Duration::from_millis(100);

        // at the first request after the load
        let loaded = cache.get(&path).unwrap();
        loaded.refresh_footage();
        assert_eq!(length(loaded), Some(1.0), "the premise: the first read failed");
        std::thread::sleep(pause);
        loaded.refresh_footage();
        assert_eq!(length(loaded), Some(2.0));

        // after a save of the linked project while serving
        seconds.store(3, Ordering::SeqCst);
        fail.store(true, Ordering::SeqCst);
        std::fs::write(&filmcraft, "22").unwrap();
        std::thread::sleep(pause);
        loaded.refresh_footage();
        assert_eq!(length(loaded), Some(2.0), "the premise: the read of the save failed");
        std::thread::sleep(pause);
        loaded.refresh_footage();
        assert_eq!(length(loaded), Some(3.0));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_missing_project_is_not_found() {
        let dir = folder("missing");
        let mut cache = quick();
        let r = cache.get(&dir.join("nothing.ecproj"));
        assert!(matches!(r, Err(LinkError::NotFound(_))));
        assert!(cache.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_project_is_read_once_and_nothing_is_written() {
        let dir = folder("once");
        let path = dir.join("a.ecproj");
        save_project(&path, true);
        let bytes = std::fs::read(&path).unwrap();
        let stamp = stamp_of(&path).unwrap();
        let mut cache = quick();
        let first = cache.get(&path).unwrap();
        assert_eq!(first.stamp, stamp);
        assert!(comps(first) > 0);
        assert!(first.session.config.is_none());
        let text = path.to_string_lossy().into_owned();
        assert_eq!(first.session.path.as_deref(), Some(text.as_str()));
        let revision = first.session.revision;
        // The same file: the same load, not read again.
        let again = cache.get(&path).unwrap();
        assert_eq!(again.session.revision, revision);
        assert_eq!(again.stamp, stamp);
        assert_eq!(cache.len(), 1);
        // No lock file, no auto-save, no temporary file; the project itself untouched.
        assert_eq!(names(&dir), vec!["a.ecproj".to_string()]);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert_eq!(stamp_of(&path), Some(stamp));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_saved_project_is_read_again() {
        let dir = folder("saved");
        let path = dir.join("a.ecproj");
        save_project(&path, false);
        let mut cache = quick();
        let old = cache.get(&path).unwrap();
        let old_stamp = old.stamp;
        assert_eq!(comps(old), 0);
        save_project(&path, true);
        let new = cache.get(&path).unwrap();
        assert_ne!(new.stamp, old_stamp);
        assert_eq!(Some(new.stamp), stamp_of(&path));
        assert!(comps(new) > 0);
        assert_eq!(cache.len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_unreadable_save_keeps_the_last_good_project() {
        let dir = folder("unreadable");
        let path = dir.join("a.ecproj");
        save_project(&path, true);
        let mut cache = quick();
        let good = cache.get(&path).unwrap();
        let (stamp, count) = (good.stamp, comps(good));
        std::fs::write(&path, b"{ half a proj").unwrap();
        let kept = cache.get(&path).unwrap();
        assert_eq!(kept.stamp, stamp);
        assert_eq!(comps(kept), count);
        // Still broken: remembered, so the next request is answered from the last good load
        // without another wait.
        assert_eq!(cache.entries.last().unwrap().gave_up.as_ref().map(|g| g.seen), Some(stamp_of(&path)));
        let kept = cache.get(&path).unwrap();
        assert_eq!(kept.stamp, stamp);
        // Gone altogether: the same.
        std::fs::remove_file(&path).unwrap();
        let kept = cache.get(&path).unwrap();
        assert_eq!(kept.stamp, stamp);
        assert_eq!(comps(kept), count);
        // Saved properly again: read again.
        save_project(&path, false);
        let fresh = cache.get(&path).unwrap();
        assert_eq!(Some(fresh.stamp), stamp_of(&path));
        assert_eq!(comps(fresh), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_file_that_is_no_project_is_an_error_with_no_earlier_load() {
        let dir = folder("garbage");
        let path = dir.join("a.ecproj");
        std::fs::write(&path, b"not a project").unwrap();
        let mut cache = quick();
        assert!(matches!(cache.get(&path), Err(LinkError::Remote(_))));
        assert!(cache.is_empty());
        // Remembered with its stamp: the same file gets the same answer without another wait.
        assert_eq!(cache.refused.as_ref().map(|r| (r.path.clone(), r.seen)), Some((path.clone(), stamp_of(&path).unwrap())));
        assert!(matches!(cache.get(&path), Err(LinkError::Remote(_))));
        // A real project under that name opens.
        save_project(&path, false);
        assert!(cache.get(&path).is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn at_most_four_projects_stay_loaded() {
        let dir = folder("four");
        let paths: Vec<PathBuf> = (0..=MAX_PROJECTS).map(|i| dir.join(format!("p{i}.ecproj"))).collect();
        for p in &paths {
            save_project(p, false);
        }
        let mut cache = quick();
        for p in &paths[..MAX_PROJECTS] {
            cache.get(p).unwrap();
        }
        assert_eq!(cache.len(), MAX_PROJECTS);
        // The first is used again, so the second is now the one used longest ago.
        cache.get(&paths[0]).unwrap();
        cache.get(&paths[MAX_PROJECTS]).unwrap();
        assert_eq!(cache.len(), MAX_PROJECTS);
        assert!(cache.contains(&paths[0]));
        assert!(!cache.contains(&paths[1]));
        assert!(cache.contains(&paths[MAX_PROJECTS]));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn close_forgets_a_project() {
        let dir = folder("close");
        let path = dir.join("a.ecproj");
        save_project(&path, false);
        let mut cache = quick();
        cache.get(&path).unwrap();
        cache.close(&path);
        assert!(cache.is_empty());
        cache.close(&path);
        assert!(cache.get(&path).is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn setup_runs_on_each_new_session_and_cannot_attach_a_settings_store() {
        let dir = folder("setup");
        let path = dir.join("a.ecproj");
        save_project(&path, false);
        let mut cache = ProjectCache::with_setup(|s| {
            s.accel_note = Some("from setup".into());
            s.check_footage_on_open = true;
        });
        let loaded = cache.get(&path).unwrap();
        assert_eq!(loaded.session.accel_note.as_deref(), Some("from setup"));
        assert!(!loaded.session.check_footage_on_open);
        assert!(loaded.session.config.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}
