//! Footage that changed on disk: File ▸ Reload Footage (Cmd+Alt+L) and Settings ▸ Import ▸
//! Reload Footage Changed on Disk.
//!
//! Reloading re-reads what the file decides (its size, a movie's duration, streams and frame
//! rate, the codec, a data file's text) and keeps what the project decided: the Photoshop layer
//! or PDF page an item shows and its interpretation (alpha, conformed frame rate, pixel aspect,
//! fields, colour). A Photoshop layer is found again by name when layers were added or removed
//! around it. The media layer then forgets the file and the layer cache is emptied, so the next
//! render reads the new pixels; File ▸ Reload Footage also deletes the disk cache entries made of
//! the file (#3184).
//!
//! The automatic part compares each footage file's size and modification time with what they
//! were when the file was last seen. The desktop app keeps a [`Watcher`]: a worker thread that
//! stamps the files every two seconds while the window is in front (every ten seconds while it
//! is not, and at once when it comes back to the front) and wakes the interface only when a stamp
//! changed, so a file on a slow network share never holds up the interface and an idle app never
//! redraws for footage that didn't change; `footage.reloadChanged` takes the stamps on the spot
//! (CLI, agents, tests). Like the footage check after File ▸ Open, an automatic reload records
//! the state of the disk: it is not an undo step and doesn't modify the project, unless a data
//! file's text, which the project keeps, is new.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::availability::{self, Source};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use effectcraft_project::{FileRead, Footage, FootageKind, ItemId, ItemKind, Project, SourceLayer};
use effectcraft_time::FrameRate;
use serde_json::{Value, json};

use crate::{Services, Session};

/// Prefix of the error an importer returns when a readable indexed-only replacement
/// cannot be installed because a sibling edit of the same path still plays on the MPEG
/// picture clock (the browser's one accepted revision serves every edit of a path).
/// Distinct from a read failure: the accepted bytes still play, so Reload Footage
/// reports the conflict and skips the item — it neither counts a refused reload as
/// successful nor saves metadata measured on the wrong clock, and it does not mark
/// the item missing. The rest of the error is the message to show.
pub const PICTURE_CLOCK_SIBLING_CONFLICT: &str = "picture-clock sibling conflict: ";

/// A file's size and modification time (see [`crate::Services::stamp`]).
pub type Stamp = (u64, u128);

/// The stamps of a set of files, in path order.
pub type Stamps = Vec<(String, Option<Stamp>)>;

/// The files footage items read: each item's file and every frame of an image sequence. Image
/// sequences count only with Automatically Reload Footage set to All Footage (After Effects'
/// default, Non-Sequence Footage, leaves them alone: thousands of frames on a share add up).
/// Items with a stored path that is not followed ([`crate::doc_path`]) are not watched.
fn reload_paths(s: &Session) -> BTreeSet<String> {
    let sequences = s.prefs.import.auto_reload_footage == "all";
    let mut paths = BTreeSet::new();
    for it in s.project.items.values() {
        if let ItemKind::Footage(f) = &it.kind {
            if (!f.sequence.is_empty() && !sequences) || s.stored_paths.check(f).is_err() {
                continue;
            }
            if !f.path.is_empty() {
                paths.insert(f.path.clone());
            }
            paths.extend(f.sequence.iter().cloned());
        }
    }
    paths
}

/// Automatic reload obeys Off; explicit Reload Changed still uses eligible non-sequence files.
/// Link files are left out: reading one asks the other application and can take as long as its
/// timeouts, and this runs on the interface thread. The window reads them on a worker when the
/// linked project is saved.
fn automatic_paths(s: &Session) -> BTreeSet<String> {
    if s.prefs.import.auto_reload_footage == "off" {
        return BTreeSet::new();
    }
    let mut paths = reload_paths(s);
    paths.retain(|p| !craft_link::linkfile::is_link_file(std::path::Path::new(p)));
    paths
}

impl Session {
    /// The stamp `path` had when this project last probed it.
    pub(crate) fn probed_stamp(&self, path: &str) -> Option<Stamp> {
        let (epoch, stamps) = &self.probed_stamps;
        (*epoch == self.script_ui.project_epoch).then(|| stamps.get(path).copied()).flatten()
    }

    /// Remember the stamps files had when they were probed (`None`: forget the file's).
    pub(crate) fn note_probed(&mut self, stamps: impl IntoIterator<Item = (String, Option<Stamp>)>) {
        let epoch = self.script_ui.project_epoch;
        if self.probed_stamps.0 != epoch {
            self.probed_stamps = (epoch, Default::default());
        }
        for (path, stamp) in stamps {
            match stamp {
                Some(stamp) => self.probed_stamps.1.insert(path, stamp),
                None => self.probed_stamps.1.remove(&path),
            };
        }
    }
}

/// Footage item `id` of `project`.
fn footage_of(project: &Project, id: ItemId) -> Option<&Footage> {
    match project.item(id).map(|it| &it.kind) {
        Some(ItemKind::Footage(f)) => Some(f),
        _ => None,
    }
}

/// Note in `project` the file version the values of item `id` were read from. Call it in the
/// change that puts those values in, never without them.
pub(crate) fn note_file_read(project: &mut Project, id: ItemId, path: &str, stamp: Option<Stamp>) {
    project.file_reads.set(id, FileRead { path: path.into(), stamp, refused: None });
}

impl Session {
    /// The stamp `path` had at the watcher's first look at this project's files.
    fn opened_stamp(&self, path: &str) -> Option<Stamp> {
        let (epoch, stamps) = &self.opened_stamps;
        (*epoch == self.script_ui.project_epoch).then(|| stamps.get(path).copied().flatten()).flatten()
    }

    /// At the first look at `path`, which finds it at `now`, note what it was last seen as, or
    /// else `now`; later looks leave it.
    fn note_opened(&mut self, path: &str, now: Stamp) {
        let epoch = self.script_ui.project_epoch;
        if self.opened_stamps.0 != epoch {
            self.opened_stamps = (epoch, Default::default());
        }
        let seen = self.footage_stamps.get(path).copied();
        self.opened_stamps.1.entry(path.to_string()).or_insert(seen).get_or_insert(now);
    }

    /// Another project is open: what the last one saw of the files both have says nothing about
    /// when this one's values were read. Files it doesn't use are forgotten.
    pub(crate) fn carry_stamps(&mut self, used: &HashSet<String>) {
        self.footage_stamps.retain(|path, _| used.contains(path));
        self.opened_stamps = (self.script_ui.project_epoch, self.footage_stamps.keys().map(|path| (path.clone(), None)).collect());
    }

    /// The file version the values of item `id` (footage `f`) of `project` come from: what was
    /// noted when they were read, else (an item of a project that opened) what the first look saw.
    fn read_stamp(&self, project: &Project, id: ItemId, f: &Footage) -> Option<Stamp> {
        project.file_reads.get(id, &f.path).and_then(|read| read.stamp).or_else(|| self.opened_stamp(&f.path))
    }

    /// Whether item `id` of the project is behind its file, which is at `disk`. A version the
    /// item could not take is not tried again.
    fn behind(&self, id: ItemId, f: &Footage, disk: Stamp) -> bool {
        match self.project.file_reads.get(id, &f.path).and_then(|read| read.refused) {
            Some(refused) => refused != disk,
            None => self.read_stamp(&self.project, id, f).is_some_and(|stamp| stamp != disk),
        }
    }
}

/// The files (and sequence frames) of those of items `ids` whose path is one of `paths`.
fn item_files(s: &Session, ids: &[ItemId], paths: &BTreeSet<String>) -> BTreeSet<String> {
    let mut files = BTreeSet::new();
    for id in ids {
        if let Some(ItemKind::Footage(f)) = s.project.item(*id).map(|it| &it.kind)
            && paths.contains(&f.path)
        {
            files.insert(f.path.clone());
            files.extend(f.sequence.iter().cloned());
        }
    }
    files
}

/// Record that the items `ids` reading `probed` were probed, their files at the stamps taken
/// before (`before`), or else as they are now.
fn note_read(s: &mut Session, ids: &[ItemId], probed: &BTreeSet<String>, before: &HashMap<String, Stamp>) {
    let stamps: Vec<_> = item_files(s, ids, probed)
        .into_iter()
        .map(|p| {
            let stamp = before.get(&p).copied().or_else(|| s.services.stamp(&p));
            (p, stamp)
        })
        .collect();
    s.note_probed(stamps);
}

/// Embedded data is excluded from availability warnings, but its external file can still be
/// reloaded. Compare these paths without cloning sequences during unrelated project edits.
fn data_paths(project: &effectcraft_project::Project) -> impl Iterator<Item = (ItemId, &str, &[String])> {
    project.items.values().filter_map(|item| match &item.kind {
        ItemKind::Footage(f) if f.kind == FootageKind::Data => Some((item.id, f.path.as_str(), f.sequence.as_slice())),
        _ => None,
    })
}

/// Files and source identities watched by the single background disk worker.
#[derive(Clone, Default)]
pub struct Watched {
    reload: BTreeSet<String>,
    sources: Arc<Vec<Source>>,
    project: Option<Arc<effectcraft_project::Project>>,
    reload_mode: String,
    stored_paths: crate::doc_path::StoredPaths,
}

impl PartialEq for Watched {
    /// Compare watched inputs, excluding unrelated project edits whose latest Arc is refreshed
    /// separately without waking the worker or restarting partial sequence scans.
    fn eq(&self, other: &Self) -> bool {
        self.stored_paths == other.stored_paths
            && self.reload_mode == other.reload_mode
            && self.reload == other.reload
            && (Arc::ptr_eq(&self.sources, &other.sources) || self.sources == other.sources)
    }
}

/// Capture the automatic reload policy and opted-in availability sources for a worker.
/// Watcher::update reuses this source inventory when only unrelated project state changed.
pub fn watched(s: &Session) -> Watched {
    Watched {
        reload: automatic_paths(s),
        sources: Arc::new(if s.check_footage_on_open { availability::sources(s) } else { Vec::new() }),
        project: Some(s.project.clone()),
        reload_mode: s.prefs.import.auto_reload_footage.clone(),
        stored_paths: s.stored_paths.clone(),
    }
}

impl Watched {
    /// A worker may sleep indefinitely only when neither content nor availability is watched.
    fn is_empty(&self) -> bool {
        self.reload.is_empty() && self.sources.is_empty()
    }
    /// Complete the synchronous pass used by explicit commands. Automatic availability uses
    /// Scanner::poll instead, so long sequences cannot consume an unbounded polling pass.
    fn scan(&self, services: &dyn Services) -> Observation {
        Observation { stamps: self.reload.iter().map(|p| (p.clone(), services.stamp(p))).collect(), missing: availability::scan(&self.sources, services) }
    }
}

#[derive(Clone, PartialEq)]
struct Observation {
    stamps: Stamps,
    missing: Vec<bool>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReloadPolicy {
    Automatic,
    Manual,
}

/// A complete disk observation paired with the sources that were actually checked.
pub struct Scan {
    watched: Watched,
    observation: Observation,
    update: Option<availability::Update>,
    policy: ReloadPolicy,
}

impl Scan {
    /// Prepare the availability change before the session applies the observation.
    /// Automatic callers construct this result on the worker; explicit commands run inline.
    fn new(watched: Watched, observation: Observation, policy: ReloadPolicy) -> Self {
        let update = watched.project.as_ref().and_then(|p| availability::prepare(p, &watched.sources, &observation.missing));
        Self { watched, observation, update, policy }
    }

    /// Apply a current observation, returning `stale: true` when its project needs rechecking.
    /// Availability-only scans preserve manual reload stamps; eligible content changes still
    /// follow the existing reload/probe path and return its contextual errors.
    pub fn apply(self, s: &mut Session) -> crate::Result<Value> {
        if let Some(update) = self.update
            && !update.apply(s)
        {
            return Ok(json!({"files": 0, "reloaded": 0, "stale": true}));
        }
        // Availability-only scans must preserve the baseline used by the manual command.
        // A scan captured before automatic reload was disabled must not reload stale paths.
        if self.policy == ReloadPolicy::Automatic && (self.watched.reload_mode == "off" || s.prefs.import.auto_reload_footage == "off") {
            return Ok(json!({"files": 0, "reloaded": 0}));
        }
        let current = match self.policy {
            ReloadPolicy::Automatic => automatic_paths(s),
            ReloadPolicy::Manual => reload_paths(s),
        };
        let stamps = self.observation.stamps.into_iter().filter(|(p, _)| current.contains(p)).collect();
        apply_stamps(s, stamps)
    }
}

/// Size and position in the stack of Photoshop layer `l` in the file `psd` now: the layer
/// at its recorded index when the name still matches, else the first layer with its name.
fn psd_layer(psd: &effectcraft_psd::Psd, l: &SourceLayer) -> Option<(u32, Option<(u32, u32)>)> {
    let found = psd.layers.get(l.index as usize).filter(|x| x.name == l.name).or_else(|| psd.layers.iter().find(|x| x.name == l.name))?;
    let size = (!found.rect.is_empty()).then(|| (found.rect.width(), found.rect.height()));
    Some((u32::try_from(found.index).ok()?, size))
}

/// The pixel size of vector footage `f` in the file `bytes` (its page, framing and layer), or
/// `None` when it cannot be read or shows nothing.
fn vector_size(f: &Footage, bytes: &[u8]) -> Option<(u32, u32)> {
    let doc = crate::vector::footage_doc(f, bytes)?.ok()?;
    (!doc.root.children.is_empty()).then(|| doc.pixel_size())
}

/// What the layer an item shows is in its file now.
#[derive(Clone, Copy)]
enum LayerNow {
    /// A layer of a vector file: the pixel size of what it draws.
    Vector(Option<(u32, u32)>),
    /// A Photoshop layer: its index and own size; `None` when it is gone.
    Psd(Option<(u32, Option<(u32, u32)>)>),
}

/// The files layers are looked up in, each read once.
#[derive(Default)]
struct LayerFiles {
    vector: HashMap<String, Option<Vec<u8>>>,
    psd: HashMap<String, Option<effectcraft_psd::Psd>>,
}

impl LayerFiles {
    /// `None` when `f` shows no layer whose size its file decides.
    fn look(&mut self, services: &dyn Services, f: &Footage) -> Option<LayerNow> {
        // A smart object's size is its embedded file's, recorded at import.
        let l = f.layer.as_ref().filter(|l| l.embedded.is_none())?;
        if crate::vector::is_vector(f) {
            let bytes = self.vector.entry(f.path.clone()).or_insert_with(|| services.read_file(&f.path).ok());
            Some(LayerNow::Vector(bytes.as_deref().and_then(|b| vector_size(f, b))))
        } else {
            let psd = self.psd.entry(f.path.clone()).or_insert_with(|| services.read_file(&f.path).ok().and_then(|b| effectcraft_psd::Psd::parse(b).ok()));
            Some(LayerNow::Psd(psd.as_ref().and_then(|psd| psd_layer(psd, l))))
        }
    }
}

/// What reading an item's file anew gave: the importer's look and what it left out.
type Probe = Result<(Footage, Option<String>), String>;

/// Which read an item asks of its file; items asking the same one share its answer.
type ReadKey = (String, u8, bool);

fn read_key(f: &Footage) -> ReadKey {
    let way = match f.kind {
        FootageKind::Sequence => 0,
        FootageKind::Data => 1,
        FootageKind::Video => 2,
        _ => 3,
    };
    (f.path.clone(), way, f.mpeg_picture_clock)
}

/// Read the file of item footage `f` anew. `data` reads a data file (`None`: not one).
fn probe_item(
    importer: &dyn crate::Importer,
    services: &dyn Services,
    rate: FrameRate,
    data: &dyn Fn(&str) -> Option<Result<Footage, String>>,
    f: &Footage,
) -> Probe {
    // A sequence is probed the way it imports by default, so its run is found again; any
    // other item is its one file, not the run a numbered still sits in (#2074).
    if f.kind == FootageKind::Sequence {
        crate::sequence::probe_path(importer, services, &f.path, rate).map(|p| (p, None))
    } else if f.kind == FootageKind::Data
        && let Some(data) = data(&f.path)
    {
        // Data files are text kept in the project: the media importer can't read them.
        // One that does read data still has its say where the text can't be read.
        data.or_else(|why| importer.probe(&f.path).ok().filter(|p| p.kind == FootageKind::Data).ok_or(why)).map(|p| (p, None))
    } else if f.kind == FootageKind::Video {
        importer.probe_reload(&f.path, f.mpeg_picture_clock)
    } else {
        importer.probe_noting(&f.path)
    }
}

/// The files of held items that an import hands to its worker to read again, with the items as
/// they were then: one gone or changed meanwhile is left alone ([`apply_held`]).
pub(crate) struct HeldReads {
    /// By file: the items reading it.
    files: BTreeMap<String, Vec<(ItemId, Footage)>>,
    rate: FrameRate,
}

/// What a worker read for [`HeldReads`].
#[derive(Default)]
pub(crate) struct HeldAnswers {
    probes: HashMap<ReadKey, Probe>,
    layers: HashMap<ItemId, LayerNow>,
    /// Taken before the files were read.
    stamps: HashMap<String, Stamp>,
}

impl HeldReads {
    /// The reads the items showing `paths` ask for.
    pub(crate) fn new(s: &Session, paths: &[String]) -> Self {
        let ids: Vec<ItemId> = s.project.items.values().filter(|i| matches!(&i.kind, ItemKind::Footage(f) if paths.contains(&f.path))).map(|i| i.id).collect();
        let mut blocked = BTreeSet::new();
        if let Some(importer) = &s.importer {
            importer.reload_begins(&s.project);
            // Decided before anything is read (see [`blocked_paths`]).
            blocked = blocked_paths(s, importer.as_ref(), &ids);
        }
        let mut files: BTreeMap<String, Vec<(ItemId, Footage)>> = BTreeMap::new();
        for id in ids {
            if let Some(ItemKind::Footage(f)) = s.project.item(id).map(|i| &i.kind)
                && !blocked.contains(&f.path)
                && s.stored_paths.check(f).is_ok()
            {
                files.entry(f.path.clone()).or_default().push((id, f.clone()));
            }
        }
        Self { files, rate: s.sequence_rate() }
    }

    /// How many files there are to read.
    pub(crate) fn len(&self) -> usize {
        self.files.len()
    }

    /// Read every file once (on a worker thread). `next` is told each file's path ahead of its
    /// read; `false` from it gives up (`None`).
    pub(crate) fn read(
        &self,
        importer: Option<&dyn crate::Importer>,
        services: &dyn Services,
        data: &dyn Fn(&str) -> Option<Result<Footage, String>>,
        next: &mut dyn FnMut(&str) -> bool,
    ) -> Option<HeldAnswers> {
        let mut out = HeldAnswers::default();
        let mut layers = LayerFiles::default();
        for (path, items) in &self.files {
            if !next(path) {
                return None;
            }
            for p in items.iter().flat_map(|(_, f)| std::iter::once(&f.path).chain(&f.sequence)) {
                if let Entry::Vacant(e) = out.stamps.entry(p.clone())
                    && let Some(stamp) = services.stamp(p)
                {
                    e.insert(stamp);
                }
            }
            let Some(importer) = importer else { continue };
            for (id, f) in items {
                out.probes.entry(read_key(f)).or_insert_with(|| probe_item(importer, services, self.rate, data, f));
                if let Some(layer) = layers.look(services, f) {
                    out.layers.insert(*id, layer);
                }
            }
        }
        Some(out)
    }
}

/// Put what a worker read for `reads` into the items still as they were, with no undo step.
/// Returns whether pictures were let go (the caller then asks for the caches to be purged).
pub(crate) fn apply_held(s: &mut Session, reads: &HeldReads, answers: &HeldAnswers) -> crate::Result<bool> {
    let ids: Vec<ItemId> = reads
        .files
        .values()
        .flatten()
        // (the footage check may have found a missing one meanwhile: that is no other item)
        .filter(|(id, then)| {
            matches!(s.project.item(*id).map(|i| &i.kind), Some(ItemKind::Footage(now)) if Footage { missing: then.missing, ..now.clone() } == *then)
        })
        .map(|(id, _)| *id)
        .collect();
    let paths: Vec<String> = reads.files.keys().cloned().collect();
    reread_held(s, &paths, &answers.stamps, Some((ids.as_slice(), answers)))
}

/// [`reread`] for held files picked again: also let go of the pictures of the items that changed,
/// and leave what was read to the watcher until it changes again. `answers`: the items to update
/// from what a worker read, instead of reading the files here. Returns whether pictures were let go.
pub(crate) fn reread_held(
    s: &mut Session,
    paths: &[String],
    before: &HashMap<String, Stamp>,
    answers: Option<(&[ItemId], &HeldAnswers)>,
) -> crate::Result<bool> {
    let was = s.project.clone();
    match answers {
        None => {
            reread(s, paths, before, false)?;
        }
        Some((ids, answers)) => {
            if !ids.is_empty() && s.importer.is_some() {
                let done = reload(s, ids, false, false, Some(answers), before)?;
                note_read(s, ids, &done.probed, before);
            }
        }
    }
    let mut purge = false;
    // Another size or length now: the pictures kept are of the old file.
    for item in s.project.items.values() {
        if let ItemKind::Footage(f) = &item.kind
            && paths.contains(&f.path)
            && let Some(ItemKind::Footage(old)) = was.item(item.id).map(|it| &it.kind)
            && old != f
        {
            s.forget_decoded(old);
            purge = true;
        }
    }
    // read now: the watcher leaves them alone until they change again
    let read: Vec<_> = before.iter().filter(|(p, stamp)| s.probed_stamp(p) == Some(**stamp)).map(|(p, stamp)| (p.clone(), *stamp)).collect();
    s.footage_stamps.extend(read);
    Ok(purge)
}

/// Footage `f` as its file is now, given the importer's fresh look at the file (`probed`).
fn refreshed(f: &Footage, probed: Footage, layer: Option<LayerNow>) -> Footage {
    let mut nf = f.clone();
    nf.missing = false;
    // A profile read from the file is read again (the file may now carry other primaries, or
    // none); one assigned in Interpret Footage stays.
    if f.color_profile_detected {
        (nf.color_profile, nf.color_profile_detected) = (probed.color_profile, probed.color_profile_detected);
    }
    // An image sequence picks up frames added to (or removed from) its run (an automatic reload
    // then puts the item's own frames back, see `reload`); its frame rate and order are the
    // interpretation's.
    if f.kind == FootageKind::Sequence {
        if probed.kind == FootageKind::Sequence {
            (nf.sequence, nf.width, nf.height) = (probed.sequence, probed.width, probed.height);
            nf.sync_sequence_duration();
        }
        return nf;
    }
    // Even a source with the same duration and frame rate can lose its picture clock.
    nf.mpeg_picture_clock = probed.mpeg_picture_clock;
    nf.codec = probed.codec;
    nf.dolby_vision = probed.dolby_vision;
    nf.has_video = probed.has_video;
    nf.has_audio = probed.has_audio;
    // The markers the file carries now (a WAV's cue points), for Update Markers From Source.
    nf.markers = probed.markers;
    if matches!(f.kind, FootageKind::Video | FootageKind::Audio) {
        nf.duration = probed.duration;
        // Interpret Footage ▸ Conform to frame rate stays; the file's own rate is refreshed.
        match f.native_rate {
            Some(_) => nf.native_rate = Some(probed.native_rate.unwrap_or(probed.frame_rate)),
            None => nf.frame_rate = probed.frame_rate,
        }
    }
    if f.kind == FootageKind::Data {
        nf.data = probed.data;
    }
    let (mut w, mut h) = (probed.width, probed.height);
    match &f.layer {
        // A smart object's size is its embedded file's, recorded at import.
        Some(l) if l.embedded.is_some() => (w, h) = (f.width, f.height),
        Some(l) => match layer {
            Some(LayerNow::Vector(size)) => (w, h) = size.unwrap_or((f.width, f.height)),
            Some(LayerNow::Psd(Some((index, size)))) => {
                if let Some(nl) = nf.layer.as_mut() {
                    nl.index = index;
                }
                // Retain Layer Sizes: the layer's own bounds; otherwise the document's.
                if l.layer_size {
                    (w, h) = size.unwrap_or((f.width, f.height));
                }
            }
            // The layer is gone from the file: keep the item as it was.
            _ => (w, h) = (f.width, f.height),
        },
        // A placed page of an After Effects project keeps the size After Effects stored: the
        // layers' anchors and masks are measured against it, and the page is drawn to fill it
        // (the probe would measure the page as a viewer frames it, #3099).
        None if f.placed_page => (w, h) = (f.width, f.height),
        // A later page of a PDF: the probe measures the first page.
        None if f.page != 0 => (w, h) = (f.width, f.height),
        None => {}
    }
    (nf.width, nf.height) = (w, h);
    nf
}

/// Reload footage items `ids` from their files (File ▸ Reload Footage): an undo step; items
/// whose file can't be read are marked missing. Returns how many items were reloaded.
pub fn reload_items(s: &mut Session, ids: &[ItemId]) -> crate::Result<usize> {
    let all: BTreeSet<String> = ids
        .iter()
        .filter_map(|i| s.project.item(*i))
        .filter_map(|i| match &i.kind {
            ItemKind::Footage(f) => Some(f.path.clone()),
            _ => None,
        })
        .collect();
    let before: HashMap<String, Stamp> = item_files(s, ids, &all).into_iter().filter_map(|p| s.services.stamp(&p).map(|stamp| (p, stamp))).collect();
    let done = reload(s, ids, true, true, None, &before)?;
    note_read(s, ids, &done.probed, &before);
    Ok(done.count)
}

/// The files of items `ids` whose run a reload finds again in their folder: the sequences whose
/// stored path is followed (`reload`).
pub(crate) fn run_paths(s: &Session, ids: &[ItemId]) -> Vec<String> {
    ids.iter()
        .filter_map(|i| match s.project.item(*i).map(|x| &x.kind) {
            Some(ItemKind::Footage(f)) if f.kind == FootageKind::Sequence && s.stored_paths.check(f).is_ok() => Some(f.path.clone()),
            _ => None,
        })
        .collect()
}

/// [`run_paths`] of the items `footage.reloadChanged` would reload now: a watched file of theirs
/// no longer has the stamp last seen ([`apply_stamps`]).
pub(crate) fn changed_run_paths(s: &Session) -> Vec<String> {
    let now: HashMap<String, Stamp> = reload_paths(s).into_iter().filter_map(|p| s.services.stamp(&p).map(|stamp| (p, stamp))).collect();
    let changed: BTreeSet<&String> = now.iter().filter(|(p, now)| s.footage_stamps.get(*p).is_some_and(|seen| seen != *now)).map(|(p, _)| p).collect();
    let ids: Vec<ItemId> = s
        .project
        .items
        .values()
        .filter(|i| matches!(&i.kind, ItemKind::Footage(f) if changed.contains(&f.path) || now.get(&f.path).is_some_and(|disk| s.behind(i.id, f, *disk))))
        .map(|i| i.id)
        .collect();
    run_paths(s, &ids)
}

/// What a [`reload`] did.
#[derive(Default)]
struct Reloaded {
    /// Items reloaded.
    count: usize,
    /// The file of each of them.
    reloaded: Vec<String>,
    /// Files skipped by a non-undoable reload.
    failed: BTreeSet<String>,
    /// Item paths whose file was probed.
    probed: BTreeSet<String>,
    /// Item paths whose picture clock only File ▸ Reload Footage takes.
    deferred: BTreeSet<String>,
}

/// The files of items `ids` that a reload nobody asked for must not read. A browser probe
/// installs bytes shared by every edit of a path, so the most restrictive clock is checked before
/// even an indexed sibling can update the pool.
fn blocked_paths(s: &Session, importer: &dyn crate::Importer, ids: &[ItemId]) -> BTreeSet<String> {
    let own: Vec<&Footage> = ids
        .iter()
        .filter_map(|id| match s.project.item(*id).map(|i| &i.kind) {
            Some(ItemKind::Footage(f)) => Some(f),
            _ => None,
        })
        .collect();
    let targets: BTreeSet<&str> = own.iter().map(|f| f.path.as_str()).collect();
    // An enabled proxy of the same file decodes those shared bytes too.
    let proxies =
        s.project.items.values().filter_map(|i| i.proxy.as_deref().filter(|p| p.enabled && targets.contains(p.footage.path.as_str()))).map(|p| &p.footage);
    let mut blocked = BTreeSet::new();
    let mut checked = BTreeSet::new();
    for f in own.iter().copied().chain(proxies) {
        if f.mpeg_picture_clock && checked.insert(&f.path) && (s.stored_paths.check(f).is_err() || !importer.can_refresh_picture_source(&f.path)) {
            blocked.insert(f.path.clone());
        }
    }
    blocked
}

/// Reload items `ids`. `undoable` makes it an edit; otherwise it records the disk without
/// modifying the project, an item whose file can't be read now (another app is still writing
/// it) keeps its saved metadata, and an image sequence keeps the frames it names (the ones
/// picked: a range of its run, or Force Alphabetical Order). Only an undoable reload may change
/// the MPEG clock. `forget`: also let go of the pictures of everything read (otherwise the
/// caller does so for what changed). `answers`: what a worker already read of the files, instead
/// of reading them here. `before`: stamps the caller took ahead of the read; the others are taken
/// here, ahead of it too.
fn reload(
    s: &mut Session,
    ids: &[ItemId],
    undoable: bool,
    forget: bool,
    answers: Option<&HeldAnswers>,
    before: &HashMap<String, Stamp>,
) -> crate::Result<Reloaded> {
    let Some(importer) = s.importer.clone() else {
        return Err(crate::EngineError::Other("media import is not available in this build".into()));
    };
    // The importer's view of the project is the one at this command, not the one of the
    // last frame: an Undo earlier in the same batch may have put a picture-clock edit back.
    importer.reload_begins(&s.project);
    let services = s.services.clone();
    let mut stamps: HashMap<String, Option<Stamp>> = HashMap::new();
    // One read of a file for all the items that ask the same of it.
    let mut probes: HashMap<ReadKey, Probe> = HashMap::new();
    let mut layers = LayerFiles::default();
    let mut updates: Vec<Change> = vec![];
    let mut reloaded = vec![];
    let mut paths = BTreeSet::new();
    let mut failed = BTreeSet::new();
    let mut read = BTreeSet::new();
    let mut deferred = BTreeSet::new();
    if !undoable {
        failed = blocked_paths(s, importer.as_ref(), ids);
    }
    let blocked = failed.clone();
    for i in ids {
        if let Some(ItemKind::Footage(f)) = s.project.item(*i).map(|x| &x.kind) {
            let followed = s.stored_paths.check(f);
            let stamp = *stamps
                .entry(f.path.clone())
                .or_insert_with(|| before.get(&f.path).copied().or_else(|| answers.is_none().then(|| services.stamp(&f.path)).flatten()));
            // What the item keeps when it can't take the version on disk.
            let refusal = stamp.map(|stamp| {
                let had = s.project.file_reads.get(*i, &f.path).and_then(|read| read.stamp);
                FileRead { path: f.path.clone(), stamp: had, refused: Some(stamp) }
            });
            if blocked.contains(&f.path) {
                if followed.is_ok() {
                    updates.push((*i, None, refusal));
                }
                continue;
            }
            // A path that is not followed is not read.
            let is_followed = followed.is_ok();
            let probed = followed.map_err(|(p, why)| crate::doc_path::refusal(&p, why)).and_then(|_| match answers {
                Some(a) => a.probes.get(&read_key(f)).cloned().unwrap_or_else(|| Err("not read".into())),
                None => probes
                    .entry(read_key(f))
                    .or_insert_with(|| probe_item(importer.as_ref(), services.as_ref(), s.sequence_rate(), &|p| s.read_data_footage(p), f))
                    .clone(),
            });
            let mut read_entry = Some(FileRead { path: f.path.clone(), stamp, refused: None });
            let nf = match probed {
                // A file still being written can probe successfully on a different
                // clock. Keep the edit and its analyses until File ▸ Reload Footage.
                Ok((p, _)) if !undoable && p.mpeg_picture_clock != f.mpeg_picture_clock => {
                    deferred.insert(f.path.clone());
                    updates.push((*i, None, refusal));
                    continue;
                }
                Ok((p, note)) => {
                    if let Some(message) = note.filter(|_| undoable) {
                        s.events.push(crate::Event::Toast { message, error: false });
                    }
                    read.insert(f.path.clone());
                    let layer = match answers {
                        Some(a) => a.layers.get(i).copied(),
                        None => layers.look(services.as_ref(), f),
                    };
                    let mut nf = refreshed(f, p, layer);
                    // Nobody asked for this reload: other frames than the project names would
                    // show. File ▸ Reload Footage picks up added ones.
                    if !undoable && f.kind == FootageKind::Sequence {
                        (nf.sequence, nf.duration) = (f.sequence.clone(), f.duration);
                    }
                    nf
                }
                Err(e) if e.starts_with(PICTURE_CLOCK_SIBLING_CONFLICT) => {
                    // A refused reload, not an unreadable file: the accepted bytes
                    // still play, so the item keeps its saved metadata and is neither
                    // counted as reloaded nor marked missing. An automatic scan
                    // stays silent and retries when the file changes again, as for a
                    // deferred clock change.
                    if undoable {
                        let message = e[PICTURE_CLOCK_SIBLING_CONFLICT.len()..].to_string();
                        s.events.push(crate::Event::Toast { message, error: true });
                    } else {
                        failed.insert(f.path.clone());
                        updates.push((*i, None, refusal));
                    }
                    continue;
                }
                Err(e) if undoable => {
                    // Marked missing, the file is also refused (a Dolby Vision profile the probe
                    // can't show, say): the reason is said too.
                    s.events.push(crate::Event::Toast { message: format!("Reload Footage: {}: {e}", f.path), error: true });
                    read_entry = refusal;
                    Footage { missing: true, ..f.clone() }
                }
                Err(_) => {
                    failed.insert(f.path.clone());
                    if is_followed {
                        updates.push((*i, None, refusal));
                    }
                    continue;
                }
            };
            paths.insert(f.path.clone());
            paths.extend(f.sequence.iter().chain(&nf.sequence).cloned());
            reloaded.push(f.path.clone());
            updates.push((*i, Some(nf), read_entry));
        }
    }
    apply_reloads(s, updates, undoable)?;
    // A second edit of the same path may have reloaded on its own clock.
    // Drop stale decoders even for deferred files so playback checks the new bytes.
    failed.extend(deferred.difference(&paths).cloned());
    paths.extend(deferred.iter().cloned());
    if forget {
        forget_media(s, &paths);
    }
    // An explicit reload also reads files again that kept their size and time (the check on hit
    // can't tell those apart): their entries in the disk cache go (#3184), when the cache is
    // switched on if it is off now. An automatic one only follows a changed stamp, which the
    // check catches.
    if undoable {
        match &s.disk_cache {
            Some(dc) => dc.drop_files(paths.iter().map(String::as_str)),
            None => s.pending_disk_drops.extend(paths),
        }
    }
    Ok(Reloaded { count: reloaded.len(), reloaded, failed, probed: read, deferred })
}

/// Read the items of the Craft Link files `links` again after a project opened: a project of the
/// other application saved while this one was closed may have another size or length now. No
/// message and no undo step, the project stays unmodified, and an item that cannot be read now
/// keeps what it says. Returns the files that could not be read.
pub fn reload_links(s: &mut Session, links: &[String]) -> crate::Result<BTreeSet<String>> {
    Ok(reread(s, links, &HashMap::new(), true)?.failed)
}

/// [`reload_links`] for any files: `before` holds the stamps the caller took ahead of the read,
/// `forget` is [`reload`]'s.
fn reread(s: &mut Session, paths: &[String], before: &HashMap<String, Stamp>, forget: bool) -> crate::Result<Reloaded> {
    if s.importer.is_none() {
        return Ok(Reloaded::default());
    }
    let ids: Vec<ItemId> = s.project.items.values().filter(|i| matches!(&i.kind, ItemKind::Footage(f) if paths.contains(&f.path))).map(|i| i.id).collect();
    if ids.is_empty() {
        return Ok(Reloaded::default());
    }
    let done = reload(s, &ids, false, forget, None, before)?;
    note_read(s, &ids, &done.probed, before);
    Ok(done)
}

/// One linked file to read again away from the interface thread ([`link_reads`]): the read asks
/// the other application's helper, which can take as long as its timeouts.
pub struct LinkRead {
    path: String,
    video: bool,
}

/// What a [`LinkRead`] found, for [`apply_link`].
pub struct LinkAnswer {
    pub path: String,
    probed: Result<Footage, String>,
}

/// The reads of the link files `links` that items of the project show, each file once.
pub fn link_reads<'a>(s: &Session, links: impl IntoIterator<Item = &'a String>) -> Vec<LinkRead> {
    links
        .into_iter()
        .filter_map(|path| {
            s.project.items.values().find_map(|item| match &item.kind {
                ItemKind::Footage(f) if f.path == *path && s.stored_paths.check(f).is_ok() => {
                    Some(LinkRead { path: path.clone(), video: f.kind == FootageKind::Video })
                }
                _ => None,
            })
        })
        .collect()
}

impl LinkRead {
    /// Read the file (on a worker thread).
    pub fn read(self, importer: &dyn crate::Importer) -> LinkAnswer {
        let probed = if self.video {
            importer.probe_reload(&self.path, false).map(|(footage, _)| footage)
        } else {
            importer.probe_noting(&self.path).map(|(footage, _)| footage)
        };
        LinkAnswer { path: self.path, probed }
    }
}

/// Put what a worker read of a link file into the items that show it, as [`reload_links`] does:
/// no undo step, the project stays unmodified. `None`: it could not be read, and the items keep
/// what they say. Otherwise whether an item changed (its old pictures are then let go).
pub fn apply_link(s: &mut Session, answer: LinkAnswer) -> crate::Result<Option<bool>> {
    let Ok(probed) = answer.probed else { return Ok(None) };
    let stamp = s.services.stamp(&answer.path);
    s.note_probed([(answer.path.clone(), stamp)]);
    let updates: Vec<Change> = s
        .project
        .items
        .values()
        .filter_map(|item| match &item.kind {
            ItemKind::Footage(f) if f.path == answer.path && s.stored_paths.check(f).is_ok() => {
                let new = refreshed(f, probed.clone(), LayerFiles::default().look(s.services.as_ref(), f));
                let read = FileRead { path: f.path.clone(), stamp, refused: None };
                (new != *f).then_some((item.id, Some(new), Some(read)))
            }
            _ => None,
        })
        .collect();
    if updates.is_empty() {
        return Ok(Some(false));
    }
    apply_reloads(s, updates, false)?;
    forget_links(s, &[answer.path]);
    Ok(Some(true))
}

/// Let go of the pictures and sound kept of the link files `links`: their projects were saved,
/// or they can be read again.
pub fn forget_links(s: &mut Session, links: &[String]) {
    forget_media(s, &links.iter().cloned().collect());
}

/// One item's new values (`None`: they stay) and the file version noted with them.
type Change = (ItemId, Option<Footage>, Option<FileRead>);

fn write_changes(project: &mut Project, changes: Vec<Change>) {
    for (id, footage, read) in changes {
        if let Some(footage) = footage
            && let Some(it) = project.item_mut(id)
        {
            it.kind = ItemKind::Footage(footage);
        }
        if let Some(read) = read {
            project.file_reads.set(id, read);
        }
    }
}

/// Puts reloaded footage into the project: an undoable edit, or (not undoable) a disk change
/// that leaves the project's dirty state as it was, except that new text of a data file, which
/// the project holds, leaves it modified.
fn apply_reloads(s: &mut Session, mut changes: Vec<Change>, undoable: bool) -> crate::Result<()> {
    if undoable {
        s.edit("Reload Footage", None, |proj, _| {
            write_changes(proj, changes.clone());
            Ok(())
        })?;
    }
    // Only what differs: touching the project otherwise would detach it from the saved
    // snapshot, and a later edit and Undo would no longer read as saved. (An edit that changed
    // no value was dropped, the versions noted in it too.)
    changes.retain_mut(|(id, footage, read)| {
        let Some(it) = s.project.item(*id) else { return false };
        if footage.as_ref().is_some_and(|f| matches!(&it.kind, ItemKind::Footage(cur) if cur == f)) {
            *footage = None;
        }
        if read.as_ref().is_some_and(|r| s.project.file_reads.get(*id, &r.path) == Some(r)) {
            *read = None;
        }
        footage.is_some() || read.is_some()
    });
    if changes.is_empty() {
        return Ok(());
    }
    // A data file's text is kept in the project: new text is not in the saved file.
    let new_text = changes.iter().any(|(id, footage, _)| {
        footage.as_ref().is_some_and(|f| f.kind == FootageKind::Data && footage_of(&s.project, *id).is_some_and(|cur| cur.data != f.data))
    });
    let values = changes.iter().any(|(_, footage, _)| footage.is_some());
    let clean = !s.is_dirty();
    s.edit_without_undo(|p| write_changes(p, changes));
    if !values {
        // Only the versions noted: nothing shows otherwise, so no new revision, and a saved
        // project is this one. (Not `mark_saved`: a batch takes that for a save, and would not
        // undo it in a rollback.)
        if clean {
            s.saved_project = s.project.clone();
        }
        return Ok(());
    }
    s.bump();
    if clean && !new_text {
        // Only the disk changed: the project isn't modified.
        s.mark_saved();
    }
    Ok(())
}

/// Whether two footage values differ only in what a read nobody asked for takes from the file
/// ([`refreshed`]; the picture clock it never changes).
fn same_settings(a: &Footage, b: &Footage) -> bool {
    let timed = |f: &Footage| matches!(f.kind, FootageKind::Video | FootageKind::Audio);
    let both_detected = a.color_profile_detected && b.color_profile_detected;
    let conformed = a.native_rate.is_some() && b.native_rate.is_some();
    let blank = |f: &Footage| {
        let mut f = f.clone();
        f.missing = false;
        if both_detected {
            f.color_profile = Default::default();
        }
        f.codec = Default::default();
        f.dolby_vision = Default::default();
        f.has_video = false;
        f.has_audio = false;
        f.markers = Default::default();
        if timed(&f) {
            f.duration = Default::default();
            match f.native_rate {
                Some(_) if conformed => f.native_rate = None,
                Some(_) => {}
                None => f.frame_rate = FrameRate::new(24, 1),
            }
        }
        if f.kind == FootageKind::Data {
            f.data = None;
        }
        (f.width, f.height) = (0, 0);
        if let Some(layer) = f.layer.as_mut() {
            layer.index = 0;
        }
        f
    };
    blank(a) == blank(b)
}

impl Session {
    /// Call after putting an older state of the project back (undo, redo, a history jump, a
    /// rollback, a dialog's Cancel), with the project that was replaced. What was read from disk
    /// on its own is no undo step: a restored item that is behind its file gets the values of the
    /// state just left where that one has the same file under the same settings, and else its
    /// file is read again. A link file is left to the window's worker.
    pub fn settle_footage(&mut self, left: &Project) {
        self.queue_links(left);
        let setting = self.prefs.import.auto_reload_footage.as_str();
        if setting == "off" || self.importer.is_none() {
            return;
        }
        let sequences = setting == "all";
        let mut take: Vec<Change> = vec![];
        let mut unread: Vec<ItemId> = vec![];
        for item in self.project.items.values() {
            let ItemKind::Footage(f) = &item.kind else { continue };
            let Some(seen) = self.footage_stamps.get(&f.path).copied() else { continue };
            if !self.behind(item.id, f, seen)
                || (!f.sequence.is_empty() && !sequences)
                || craft_link::linkfile::is_link_file(std::path::Path::new(&f.path))
                || self.stored_paths.check(f).is_err()
            {
                continue;
            }
            let same = footage_of(left, item.id).filter(|was| was.path == f.path && same_settings(f, was));
            let own = self.read_stamp(&self.project, item.id, f);
            match same {
                Some(was) if left.file_reads.get(item.id, &f.path).and_then(|read| read.refused) == Some(seen) => {
                    let had = self.project.file_reads.get(item.id, &was.path).and_then(|read| read.stamp);
                    take.push((item.id, None, Some(FileRead { path: f.path.clone(), stamp: had, refused: Some(seen) })));
                }
                // (an item at the version probed last is newer than what was seen: Redo of File ▸
                // Reload Footage)
                Some(was) if self.read_stamp(left, item.id, was) == Some(seen) && own != self.probed_stamp(&f.path) => {
                    take.push((item.id, Some(was.clone()), Some(FileRead { path: f.path.clone(), stamp: Some(seen), refused: None })));
                }
                _ => unread.push(item.id),
            }
        }
        if let Err(e) = apply_reloads(self, take, false).and_then(|()| self.read_behind(&unread)) {
            log::warn!("reading footage again after a history change: {e}");
        }
    }

    /// Read the files of those of items `ids` that are behind them as they are now.
    fn read_behind(&mut self, ids: &[ItemId]) -> crate::Result<()> {
        let mut now: HashMap<String, Stamp> = HashMap::new();
        let mut behind = vec![];
        for id in ids {
            let Some(f) = footage_of(&self.project, *id) else { continue };
            // (a file that is away is a change the watcher reports when it returns)
            let Some(disk) = now.get(&f.path).copied().or_else(|| self.services.stamp(&f.path)) else { continue };
            now.insert(f.path.clone(), disk);
            if self.behind(*id, f, disk) {
                behind.push(*id);
            }
        }
        if behind.is_empty() {
            return Ok(());
        }
        let done = reload(self, &behind, false, false, None, &now)?;
        note_read(self, &behind, &done.probed, &now);
        Ok(())
    }

    /// Link items that came back, or came back with other values: the window's worker reads them.
    fn queue_links(&mut self, left: &Project) {
        let Some(queue) = &mut self.link_read_queue else { return };
        for item in self.project.items.values() {
            if let ItemKind::Footage(f) = &item.kind
                && craft_link::linkfile::is_link_file(std::path::Path::new(&f.path))
                && footage_of(left, item.id) != Some(f)
            {
                queue.insert(f.path.clone());
            }
        }
    }
}

/// Make the media layer and the layer cache let go of `paths`, so renders read them again. Disk
/// cache entries check the files they were made of when read (#3184); File ▸ Reload Footage
/// also drops the entries of its files ([`reload`]).
pub(crate) fn forget_media(s: &mut Session, paths: &BTreeSet<String>) {
    for p in paths {
        s.footage.forget(p);
    }
    // (thumbnails look at no file: a reload gives them new keys, #3271)
    s.footage_reloads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    s.note_reloaded(paths);
    s.layer_cache.clear();
    s.events.push(crate::Event::PurgeCaches);
}

/// Compare fresh stamps of the watched files with the ones last seen, and with the version each
/// item's values come from. A file seen for the first time is only remembered. An item behind its
/// file is read again: it gets its size and duration from it. The pictures of a file whose stamp
/// moved are read again. A file that can't be stamped right now (an app saving by delete and
/// rename) keeps its last stamp, and one that can't be read (still being written) is tried again
/// once it changes again; missing files are left to the footage check. Returns `{files,
/// reloaded}`.
pub fn apply_stamps(s: &mut Session, now: Vec<(String, Option<Stamp>)>) -> crate::Result<Value> {
    let mut moved = BTreeSet::new();
    let mut disk = HashMap::new();
    for (path, stamp) in now {
        let Some(stamp) = stamp else { continue };
        s.note_opened(&path, stamp);
        // (a file no item uses now stays: its pictures are of the version last seen)
        if s.footage_stamps.insert(path.clone(), stamp).is_some_and(|old| old != stamp) {
            moved.insert(path.clone());
        }
        disk.insert(path, stamp);
    }
    let ids: Vec<ItemId> = s
        .project
        .items
        .values()
        .filter(
            |i| matches!(&i.kind, ItemKind::Footage(f) if disk.get(&f.path).is_some_and(|disk| s.behind(i.id, f, *disk)) && s.stored_paths.check(f).is_ok()),
        )
        .map(|i| i.id)
        .collect();
    let done = if ids.is_empty() { Reloaded::default() } else { reload(s, &ids, false, false, None, &disk)? };
    if !done.probed.is_empty() {
        note_read(s, &ids, &done.probed, &disk);
    }
    // (an item read though its file did not move is brought up to date without a word)
    let reloaded = done.reloaded.iter().filter(|p| moved.contains(*p)).count();
    // A file deferred for its picture clock is let go of too, so playback checks the new bytes.
    let forget: BTreeSet<String> = moved.iter().filter(|p| done.deferred.contains(*p) || !done.failed.contains(*p)).cloned().collect();
    if !forget.is_empty() {
        // Changed frames of image sequences (their items keep their metadata) among them.
        forget_media(s, &forget);
    }
    // Unreadable or awaiting an explicit clock change: nothing to report.
    let files = moved.iter().filter(|p| !done.failed.contains(*p)).count();
    if files > 0 {
        s.toast(if reloaded > 0 {
            format!("Reloaded {reloaded} footage item(s) changed on disk")
        } else {
            format!("Reloaded {files} footage file(s) changed on disk")
        });
    }
    Ok(json!({"files": files, "reloaded": reloaded}))
}

/// `footage.reloadChanged`: stamp the watched files now and reload the ones that changed.
pub(crate) fn command(s: &mut Session, _: &Value) -> crate::Result<Value> {
    let services = s.services.clone();
    let watched = Watched {
        reload: reload_paths(s),
        sources: Arc::new(availability::sources(s)),
        project: Some(s.project.clone()),
        reload_mode: s.prefs.import.auto_reload_footage.clone(),
        stored_paths: s.stored_paths.clone(),
    };
    let observation = watched.scan(services.as_ref());
    Scan::new(watched, observation, ReloadPolicy::Manual).apply(s)
}

/// How often the watched files are stamped while the window is in front.
pub const FOCUSED_INTERVAL: Duration = Duration::from_secs(2);
/// How often they are stamped while another app has the front: a file saved there is noticed
/// as soon as the window comes back, so this only covers a second screen.
pub const UNFOCUSED_INTERVAL: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Watch {
    paths: Watched,
    focused: bool,
    recheck: bool,
}

/// The desktop app's footage watcher: a worker thread that stamps the watched files and hands
/// the stamps over ([`Watcher::take`]) only when one of them changed since it last looked,
/// waking the interface through the callback given to [`Watcher::start`]. The interface tells it
/// what to watch and whether the window is in front; nothing watched means the thread sleeps.
/// Dropping the watcher ends the thread.
pub struct Watcher {
    tx: SyncSender<()>,
    pending: Arc<Mutex<Watch>>,
    result: Arc<Mutex<Option<Scan>>>,
    paths: Watched,
    focused: Option<bool>,
}

impl Watcher {
    /// Start the worker, stamping through `services`; `wake` runs on the worker whenever new
    /// stamps are ready to [`Watcher::take`]. `None` where there are no threads (the web app,
    /// whose footage lives in browser storage) or one couldn't be started.
    pub fn start(services: Arc<dyn Services>, wake: impl Fn() + Send + Sync + 'static) -> Option<Watcher> {
        Self::start_with(services, wake, FOCUSED_INTERVAL, UNFOCUSED_INTERVAL)
    }

    /// [`Watcher::start`] with its own stamping intervals (tests).
    pub fn start_with(services: Arc<dyn Services>, wake: impl Fn() + Send + Sync + 'static, focused: Duration, unfocused: Duration) -> Option<Watcher> {
        if cfg!(target_arch = "wasm32") {
            return None;
        }
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let pending = Arc::new(Mutex::new(Watch { focused: true, ..Default::default() }));
        let input = pending.clone();
        let result: Arc<Mutex<Option<Scan>>> = Arc::default();
        let out = Arc::clone(&result);
        std::thread::Builder::new().name("footage-watch".into()).spawn(move || watch(&rx, &input, &*services, &out, &wake, focused, unfocused)).ok()?;
        Some(Watcher { tx, pending, result, paths: Watched::default(), focused: None })
    }

    /// Refresh the project snapshot after an edit without rebuilding sequence paths or waking
    /// the worker when the sources, path provenance and reload policy are unchanged.
    pub fn update(&mut self, s: &Session) {
        let same_sources = availability::sources_match(s, &self.paths.sources);
        let same_data = self.paths.project.as_ref().is_some_and(|before| data_paths(before).eq(data_paths(&s.project)));
        if same_sources && same_data && self.paths.stored_paths == s.stored_paths && self.paths.reload_mode == s.prefs.import.auto_reload_footage {
            let project = Some(s.project.clone());
            self.paths.project = project.clone();
            self.pending.lock().unwrap_or_else(PoisonError::into_inner).paths.project = project;
        } else {
            self.set_watched(watched(s));
        }
    }

    /// The files to watch ([`watched`]); a changed set is stamped at once.
    pub fn set_watched(&mut self, paths: Watched) {
        let changed = paths != self.paths;
        self.paths = paths.clone();
        self.pending.lock().unwrap_or_else(PoisonError::into_inner).paths = paths;
        if changed {
            let _ = self.tx.try_send(());
        }
    }

    /// An observation raced with an edit: refresh from the latest snapshot, through the same
    /// bounded queue. Unrelated edits update the snapshot without waking or rescanning.
    pub fn recheck(&self) {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner).recheck = true;
        let _ = self.tx.try_send(());
    }

    /// Whether the window is in front; coming back to the front stamps the files at once.
    pub fn set_focused(&mut self, focused: bool) {
        if self.focused != Some(focused) {
            self.focused = Some(focused);
            self.pending.lock().unwrap_or_else(PoisonError::into_inner).focused = focused;
            let _ = self.tx.try_send(());
        }
    }

    /// Stamps the worker found changed (or the first ones for a new set of files), once; for
    /// [`apply_stamps`]. `None` while nothing changed.
    pub fn take(&self) -> Option<Scan> {
        self.result.lock().unwrap_or_else(PoisonError::into_inner).take().filter(|s| s.watched == self.paths)
    }
}

/// The watcher's worker: wait for a message or the interval, stamp, report only changes.
fn watch(
    rx: &Receiver<()>,
    pending: &Mutex<Watch>,
    services: &dyn Services,
    out: &Mutex<Option<Scan>>,
    wake: &(dyn Fn() + Send + Sync),
    focused_every: Duration,
    unfocused_every: Duration,
) {
    let mut paths = Watched::default();
    let mut focused = true;
    let mut last: Option<Observation> = None;
    let mut scanner = availability::Scanner::default();
    loop {
        let msg = if paths.is_empty() {
            rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            rx.recv_timeout(if focused { focused_every } else { unfocused_every })
        };
        if matches!(msg, Err(RecvTimeoutError::Disconnected)) {
            return;
        }
        let mut next = pending.lock().unwrap_or_else(PoisonError::into_inner);
        let changed = next.paths != paths;
        let regained = next.focused && !focused;
        focused = next.focused;
        let recheck = std::mem::take(&mut next.recheck);
        paths = next.paths.clone();
        if changed {
            scanner.reset(&paths.sources);
        }
        if changed || recheck {
            last = None;
        }
        drop(next);
        if msg.is_ok() && !changed && !regained && !recheck {
            continue;
        }
        if paths.is_empty() {
            continue;
        }
        let stamps =
            Observation { stamps: paths.reload.iter().map(|p| (p.clone(), services.stamp(p))).collect(), missing: scanner.poll(&paths.sources, services) };
        if last.as_ref() != Some(&stamps) {
            last = Some(stamps.clone());
            *out.lock().unwrap_or_else(PoisonError::into_inner) = Some(Scan::new(paths.clone(), stamps, ReloadPolicy::Automatic));
            wake();
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod watcher_tests {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// Files whose stamps the test sets; counts how often they were stamped.
    #[derive(Default)]
    struct Disk {
        stamps: Mutex<HashMap<String, Stamp>>,
        looks: AtomicUsize,
    }
    impl Disk {
        fn set(&self, path: &str, stamp: Stamp) {
            self.stamps.lock().unwrap_or_else(PoisonError::into_inner).insert(path.into(), stamp);
        }
    }
    impl Services for Disk {
        fn read_file(&self, path: &str) -> std::io::Result<Vec<u8>> {
            Err(std::io::Error::new(std::io::ErrorKind::NotFound, path.to_string()))
        }
        fn write_file(&self, _: &str, _: &[u8]) -> std::io::Result<()> {
            Err(std::io::Error::other("read-only"))
        }
        fn exists(&self, path: &str) -> bool {
            self.stamp(path).is_some()
        }
        fn is_dir(&self, _: &str) -> bool {
            true
        }
        fn stamp(&self, path: &str) -> Option<Stamp> {
            self.looks.fetch_add(1, Ordering::SeqCst);
            self.stamps.lock().unwrap_or_else(PoisonError::into_inner).get(path).copied()
        }
    }

    const TICK: Duration = Duration::from_millis(20);
    const LONG: Duration = Duration::from_secs(60);

    fn wait_for(w: &Watcher, wakes: &AtomicUsize, n: usize) -> Stamps {
        let t0 = std::time::Instant::now();
        loop {
            if wakes.load(Ordering::SeqCst) >= n
                && let Some(s) = w.take()
            {
                return s.observation.stamps;
            }
            assert!(t0.elapsed() < Duration::from_secs(10), "no report {n} within 10 s");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Wait (at most 10 s) until `ready`: a slow machine's worker gets there late, never early.
    fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
        let t0 = std::time::Instant::now();
        while !ready() {
            assert!(t0.elapsed() < Duration::from_secs(10), "{what} within 10 s");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn start(disk: &Arc<Disk>, focused: Duration, unfocused: Duration) -> Option<(Watcher, Arc<AtomicUsize>)> {
        let wakes = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&wakes);
        let w = Watcher::start_with(
            Arc::clone(disk) as Arc<dyn Services>,
            move || {
                counter.fetch_add(1, Ordering::SeqCst);
            },
            focused,
            unfocused,
        )?;
        Some((w, wakes))
    }

    #[test]
    fn a_deferred_browser_source_cannot_be_replaced_by_an_indexed_sibling() {
        struct Browser;
        impl crate::Importer for Browser {
            fn probe(&self, _: &str) -> Result<Footage, String> {
                panic!("must not publish the candidate bytes")
            }
            fn can_refresh_picture_source(&self, _: &str) -> bool {
                false
            }
        }
        let mut s = Session { importer: Some(Arc::new(Browser)), ..Default::default() };
        let path = "both.ts".to_string();
        let project = Arc::make_mut(&mut s.project);
        for mpeg_picture_clock in [false, true] {
            let f = Footage { path: path.clone(), kind: FootageKind::Video, mpeg_picture_clock, ..Default::default() };
            project.add_item("shared", Default::default(), None, ItemKind::Footage(f));
        }
        s.footage_stamps.insert(path.clone(), (1, 1));
        let result = apply_stamps(&mut s, vec![(path, Some((2, 1)))]).unwrap();
        assert_eq!(result, json!({"files":0,"reloaded":0}));
    }

    #[test]
    fn a_deferred_browser_source_cannot_be_replaced_under_an_enabled_picture_clock_proxy() {
        struct Browser;
        impl crate::Importer for Browser {
            fn probe(&self, _: &str) -> Result<Footage, String> {
                panic!("must not publish the candidate bytes")
            }
            fn can_refresh_picture_source(&self, _: &str) -> bool {
                false
            }
        }
        let mut s = Session { importer: Some(Arc::new(Browser)), ..Default::default() };
        let path = "both.ts".to_string();
        let f = Footage { path: path.clone(), kind: FootageKind::Video, ..Default::default() };
        let project = Arc::make_mut(&mut s.project);
        project.add_item("indexed", Default::default(), None, ItemKind::Footage(f.clone()));
        let other = Footage { path: "original.mov".into(), ..f.clone() };
        let id = project.add_item("proxied", Default::default(), None, ItemKind::Footage(other));
        let proxy = effectcraft_project::Proxy { footage: Footage { mpeg_picture_clock: true, ..f }, enabled: true };
        project.item_mut(id).unwrap().proxy = Some(Box::new(proxy));
        s.footage_stamps.insert(path.clone(), (1, 1));
        let result = apply_stamps(&mut s, vec![(path, Some((2, 1)))]).unwrap();
        assert_eq!(result, json!({"files":0,"reloaded":0}));
    }

    #[test]
    fn a_changed_file_can_refresh_an_indexed_edit_while_deferring_picture_timing() {
        struct Indexed;
        impl crate::Importer for Indexed {
            fn probe(&self, path: &str) -> Result<Footage, String> {
                Ok(Footage { path: path.into(), kind: FootageKind::Video, width: 128, ..Default::default() })
            }
        }

        let mut s = Session { importer: Some(Arc::new(Indexed)), ..Default::default() };
        let path = "both.ts".to_string();
        let old = Footage { path: path.clone(), kind: FootageKind::Video, width: 64, ..Default::default() };
        let picture = Footage { mpeg_picture_clock: true, ..old.clone() };
        let project = Arc::make_mut(&mut s.project);
        let a = project.add_item("picture", Default::default(), None, ItemKind::Footage(picture.clone()));
        let b = project.add_item("indexed", Default::default(), None, ItemKind::Footage(old));
        s.footage_stamps.insert(path.clone(), (1, 1));
        let result = apply_stamps(&mut s, vec![(path, Some((2, 1)))]).unwrap();
        assert_eq!(result, json!({"files":1,"reloaded":1}));
        assert!(matches!(&s.project.item(a).unwrap().kind, ItemKind::Footage(f) if *f == picture));
        assert!(matches!(&s.project.item(b).unwrap().kind, ItemKind::Footage(f) if f.width == 128 && !f.mpeg_picture_clock));
    }

    /// A sibling conflict is reported without committing footage metadata: the indexed
    /// edit keeps its saved footage (not missing, duration unchanged), the reload does
    /// not count it, and the conflict message is shown without its marker. An actual
    /// read error still marks the item missing.
    #[test]
    fn a_sibling_conflict_reload_is_reported_and_skips_the_update() {
        struct Conflict;
        impl crate::Importer for Conflict {
            fn probe(&self, _: &str) -> Result<Footage, String> {
                panic!("the indexed edit reloads on its saved clock")
            }
            fn probe_with_origin(&self, path: &str, _: bool) -> Result<Footage, String> {
                Err(format!("{PICTURE_CLOCK_SIBLING_CONFLICT}{path}: another edit uses the MPEG picture clock"))
            }
        }
        let mut s = Session { importer: Some(Arc::new(Conflict)), ..Default::default() };
        let indexed = Footage {
            path: "both.ts".into(),
            kind: FootageKind::Video,
            width: 64,
            duration: effectcraft_time::Tick::from_seconds_f64(2.0),
            ..Default::default()
        };
        let picture = Footage { mpeg_picture_clock: true, ..indexed.clone() };
        let project = Arc::make_mut(&mut s.project);
        project.add_item("picture", Default::default(), None, ItemKind::Footage(picture));
        let id = project.add_item("indexed", Default::default(), None, ItemKind::Footage(indexed.clone()));
        let result = s.execute("file.reloadFootage", json!({"items": [id.0]})).unwrap();
        assert_eq!(result["reloaded"], 0, "a refused reload is not counted");
        assert!(matches!(&s.project.item(id).unwrap().kind, ItemKind::Footage(f) if *f == indexed), "saved metadata unchanged, not missing");
        let toasts: Vec<_> =
            s.drain_events().into_iter().filter_map(|e| if let crate::Event::Toast { message, error } = e { Some((message, error)) } else { None }).collect();
        assert_eq!(toasts, vec![("both.ts: another edit uses the MPEG picture clock".to_string(), true)]);
    }

    /// Reload Footage hands the importer the project as of the command, so an Undo earlier
    /// in the same batch counts: a shared-source importer whose view of the picture-clock
    /// edits is only refreshed between batches (the browser's, per frame) would otherwise
    /// let an indexed reload commit new metadata beside the picture-clock edit the Undo
    /// restored.
    #[test]
    fn reload_footage_sees_an_undo_earlier_in_the_same_batch() {
        /// Like the browser's importer: one byte source per path, refusing an indexed
        /// replacement while another edit of the path plays the picture clock, as of the
        /// project it was last shown.
        #[derive(Default)]
        struct Shared {
            picture_edits: Mutex<usize>,
        }
        impl Shared {
            fn show(&self, project: &effectcraft_project::Project) {
                let n = project.items.values().filter(|i| matches!(&i.kind, ItemKind::Footage(f) if f.mpeg_picture_clock)).count();
                *self.picture_edits.lock().unwrap_or_else(PoisonError::into_inner) = n;
            }
        }
        impl crate::Importer for Shared {
            fn probe(&self, _: &str) -> Result<Footage, String> {
                panic!("the indexed edit reloads on its saved clock")
            }
            fn reload_begins(&self, project: &effectcraft_project::Project) {
                self.show(project);
            }
            fn probe_with_origin(&self, path: &str, _: bool) -> Result<Footage, String> {
                if *self.picture_edits.lock().unwrap_or_else(PoisonError::into_inner) > 0 {
                    return Err(format!("{PICTURE_CLOCK_SIBLING_CONFLICT}{path}: another edit uses the MPEG picture clock"));
                }
                Ok(Footage { path: path.into(), kind: FootageKind::Video, width: 128, ..Default::default() })
            }
        }
        let importer = Arc::new(Shared::default());
        let mut s = Session { importer: Some(importer.clone()), ..Default::default() };
        let indexed = Footage { path: "both.ts".into(), kind: FootageKind::Video, width: 64, ..Default::default() };
        let picture = Footage { mpeg_picture_clock: true, ..indexed.clone() };
        let project = Arc::make_mut(&mut s.project);
        let a = project.add_item("picture", Default::default(), None, ItemKind::Footage(picture.clone()));
        let b = project.add_item("indexed", Default::default(), None, ItemKind::Footage(indexed.clone()));
        // An edit moves A off the picture clock, and a frame shows the importer that project.
        s.edit("Indexed", None, |proj, _| {
            if let Some(it) = proj.item_mut(a) {
                it.kind = ItemKind::Footage(Footage { mpeg_picture_clock: false, ..picture.clone() });
            }
            Ok(())
        })
        .unwrap();
        importer.show(&s.project);
        // One batch: Undo puts A back on the picture clock, then B is reloaded.
        assert!(s.undo());
        let result = s.execute("file.reloadFootage", json!({"items": [b.0]})).unwrap();
        assert_eq!(result["reloaded"], 0, "the restored picture-clock edit refuses the indexed replacement");
        assert!(matches!(&s.project.item(b).unwrap().kind, ItemKind::Footage(f) if *f == indexed), "B keeps its saved metadata");
        assert!(matches!(&s.project.item(a).unwrap().kind, ItemKind::Footage(f) if *f == picture), "A keeps the picture clock");
    }

    #[test]
    fn link_files_are_reloaded_only_when_asked() {
        let mut s = Session::default();
        for path in ["/cut.craftlink", "/clip.mov"] {
            let footage = Footage { path: path.into(), ..Default::default() };
            Arc::make_mut(&mut s.project).add_item(path, Default::default(), None, ItemKind::Footage(footage));
        }
        assert_eq!(watched(&s).reload, BTreeSet::from(["/clip.mov".to_string()]), "not by the window's watcher");
        assert!(reload_paths(&s).contains("/cut.craftlink"), "footage.reloadChanged still does");
    }

    /// The interface is woken for the first stamps of a set and for every change, and for
    /// nothing else: an unchanged file polled many times is no wakeup at all.
    #[test]
    fn the_watcher_wakes_the_interface_only_when_a_stamp_changes() {
        let disk = Arc::new(Disk::default());
        disk.set("/a.psd", (10, 1));
        let (mut w, wakes) = start(&disk, TICK, LONG).unwrap();
        w.set_focused(true);
        w.set_watched(Watched { reload: ["/a.psd".to_string()].into(), ..Default::default() });
        assert_eq!(wait_for(&w, &wakes, 1), vec![("/a.psd".to_string(), Some((10, 1)))]);
        let looked = disk.looks.load(Ordering::SeqCst);
        wait_until("it keeps stamping while the window is in front", || disk.looks.load(Ordering::SeqCst) > looked + 3);
        assert_eq!(wakes.load(Ordering::SeqCst), 1, "an unchanged file is no wakeup");
        assert!(w.take().is_none());
        disk.set("/a.psd", (12, 2));
        assert_eq!(wait_for(&w, &wakes, 2), vec![("/a.psd".to_string(), Some((12, 2)))]);
        assert_eq!(wakes.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn watcher_detects_disconnect_and_return_even_when_automatic_reload_is_off() {
        let disk = Arc::new(Disk::default());
        disk.set("/live.png", (1, 1));
        let mut s = Session { services: disk.clone(), check_footage_on_open: true, ..Default::default() };
        s.prefs.import.auto_reload_footage = "off".into();
        let id = Arc::make_mut(&mut s.project).add_item(
            "Live",
            Default::default(),
            None,
            ItemKind::Footage(Footage { path: "/live.png".into(), width: 64, height: 32, ..Default::default() }),
        );
        s.mark_saved();
        let (mut w, _) = start(&disk, TICK, TICK).unwrap();
        w.set_watched(watched(&s));
        disk.stamps.lock().unwrap().clear();
        wait_until("offline warning", || {
            if let Some(scan) = w.take() {
                scan.apply(&mut s).unwrap();
            }
            s.project.item(id).unwrap().has_missing_footage()
        });
        disk.set("/live.png", (1, 1));
        w.set_watched(watched(&s));
        wait_until("reconnected file", || {
            if let Some(scan) = w.take() {
                scan.apply(&mut s).unwrap();
            }
            !s.project.item(id).unwrap().has_missing_footage()
        });
        assert!(!s.is_dirty());
        assert!(s.history.undo.is_empty());
    }

    #[test]
    fn unrelated_edits_reuse_source_snapshots_without_waking_the_worker() {
        let disk = Arc::new(Disk::default());
        disk.set("/plate.png", (1, 1));
        let mut s = Session { services: disk.clone(), check_footage_on_open: true, ..Default::default() };
        s.prefs.import.auto_reload_footage = "off".into();
        let id = Arc::make_mut(&mut s.project).add_item(
            "Plate",
            Default::default(),
            None,
            ItemKind::Footage(Footage { path: "/plate.png".into(), ..Default::default() }),
        );
        let (mut w, wakes) = start(&disk, LONG, LONG).unwrap();
        w.update(&s);
        wait_for(&w, &wakes, 1);
        let sources = w.paths.sources.clone();
        let looks = disk.looks.load(Ordering::SeqCst);
        Arc::make_mut(&mut s.project).item_mut(id).unwrap().name = "Renamed".into();
        w.update(&s);
        assert!(Arc::ptr_eq(&sources, &w.paths.sources), "sequence snapshots are reused");
        assert!(Arc::ptr_eq(w.pending.lock().unwrap().paths.project.as_ref().unwrap(), &s.project));
        std::thread::sleep(TICK * 3);
        assert_eq!(disk.looks.load(Ordering::SeqCst), looks);
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn stale_availability_update_is_rechecked_against_the_latest_project() {
        let disk = Arc::new(Disk::default());
        let mut s = Session { services: disk.clone(), check_footage_on_open: true, ..Default::default() };
        s.prefs.import.auto_reload_footage = "off".into();
        let id = Arc::make_mut(&mut s.project).add_item(
            "Plate",
            Default::default(),
            None,
            ItemKind::Footage(Footage { path: "/gone.png".into(), ..Default::default() }),
        );
        let (mut w, _) = start(&disk, LONG, LONG).unwrap();
        w.update(&s);
        let mut scan = None;
        wait_until("first observation", || {
            scan = w.take();
            scan.is_some()
        });
        Arc::make_mut(&mut s.project).item_mut(id).unwrap().name = "Keep this edit".into();
        assert_eq!(scan.unwrap().apply(&mut s).unwrap()["stale"], true);
        w.update(&s);
        w.recheck();
        wait_until("fresh availability", || {
            if let Some(scan) = w.take() {
                scan.apply(&mut s).unwrap();
            }
            s.project.item(id).unwrap().has_missing_footage()
        });
        assert_eq!(s.project.item(id).unwrap().name, "Keep this edit");
    }

    #[test]
    fn manual_reload_with_automatic_reload_off_keeps_its_baseline_and_reloads_changed_data() {
        struct DataProbe(Arc<Disk>);
        impl crate::Importer for DataProbe {
            fn probe(&self, path: &str) -> std::result::Result<Footage, String> {
                let data = if self.0.stamp(path) == Some((2, 2)) { "updated" } else { "original" };
                Ok(Footage { path: path.into(), kind: FootageKind::Data, data: Some(data.into()), ..Default::default() })
            }
        }
        let disk = Arc::new(Disk::default());
        disk.set("/data.csv", (1, 1));
        let mut s = Session { services: disk.clone(), importer: Some(Arc::new(DataProbe(disk.clone()))), ..Default::default() };
        s.prefs.import.auto_reload_footage = "off".into();
        let id = Arc::make_mut(&mut s.project).add_item(
            "Data",
            Default::default(),
            None,
            ItemKind::Footage(Footage { path: "/data.csv".into(), kind: FootageKind::Data, data: Some("original".into()), ..Default::default() }),
        );
        assert_eq!(s.execute("footage.reloadChanged", json!({})).unwrap(), json!({"files": 0, "reloaded": 0}));
        let baseline = s.footage_stamps.clone();
        assert_eq!(baseline.get("/data.csv"), Some(&(1, 1)));
        let off = watched(&s);
        Scan::new(off.clone(), off.scan(disk.as_ref()), ReloadPolicy::Automatic).apply(&mut s).unwrap();
        assert_eq!(s.footage_stamps, baseline, "availability-only scans retain the manual baseline");
        s.prefs.import.auto_reload_footage = "nonSequence".into();
        disk.set("/data.csv", (2, 2));
        let old = watched(&s);
        let pending = Scan::new(old.clone(), old.scan(disk.as_ref()), ReloadPolicy::Automatic);
        s.prefs.import.auto_reload_footage = "off".into();
        assert_eq!(pending.apply(&mut s).unwrap(), json!({"files": 0, "reloaded": 0}));
        assert_eq!(s.footage_stamps, baseline, "a stale automatic result cannot reload or erase the baseline");
        assert_eq!(s.execute("footage.reloadChanged", json!({})).unwrap(), json!({"files": 1, "reloaded": 1}));
        assert!(matches!(&s.project.item(id).unwrap().kind, ItemKind::Footage(f) if f.data.as_deref() == Some("updated")));
        assert!(s.history.undo.is_empty());
    }

    /// An import turns Tone Map HDR to SDR on for HLG footage; a project saved before the setting
    /// existed has it off. Reload Footage probes the file as an import does, and must refresh what
    /// the file is without giving saved footage the new look.
    #[test]
    fn reload_footage_keeps_the_saved_tone_mapping_of_hlg_footage() {
        use effectcraft_project::ColorSpace;
        use effectcraft_time::Tick;

        fn hlg(seconds: f64, tone_map_hdr: bool) -> Footage {
            Footage {
                path: "/clip.mov".into(),
                kind: FootageKind::Video,
                has_video: true,
                duration: Tick::from_seconds_f64(seconds),
                color_profile: Some(ColorSpace::Rec2100Hlg),
                tone_map_hdr,
                ..Default::default()
            }
        }
        struct HlgProbe;
        impl crate::Importer for HlgProbe {
            fn probe(&self, _: &str) -> std::result::Result<Footage, String> {
                Ok(hlg(2.0, true))
            }
        }
        for saved in [false, true] {
            let mut s = Session { importer: Some(Arc::new(HlgProbe)), ..Default::default() };
            let id = Arc::make_mut(&mut s.project).add_item("Clip", Default::default(), None, ItemKind::Footage(hlg(1.0, saved)));
            assert_eq!(s.execute("file.reloadFootage", json!({"items": [id.0]})).unwrap()["reloaded"], 1);
            let ItemKind::Footage(f) = &s.project.item(id).unwrap().kind else { panic!("not footage") };
            assert_eq!(f.duration, Tick::from_seconds_f64(2.0), "the file was probed again");
            assert_eq!(f.tone_map_hdr_applies(), saved);
        }
    }

    #[test]
    fn watcher_updates_external_data_paths_after_import_relink_and_removal() {
        let disk = Arc::new(Disk::default());
        let mut s = Session { services: disk.clone(), check_footage_on_open: true, ..Default::default() };
        s.prefs.import.auto_reload_footage = "all".into();
        let (mut w, wakes) = start(&disk, LONG, LONG).unwrap();
        w.update(&s);
        disk.set("/first.csv", (1, 1));
        let id = Arc::make_mut(&mut s.project).add_item(
            "Data",
            Default::default(),
            None,
            ItemKind::Footage(Footage { path: "/first.csv".into(), kind: FootageKind::Data, ..Default::default() }),
        );
        w.update(&s);
        assert_eq!(wait_for(&w, &wakes, 1), vec![("/first.csv".into(), Some((1, 1)))]);
        disk.set("/second.csv", (2, 2));
        if let ItemKind::Footage(f) = &mut Arc::make_mut(&mut s.project).item_mut(id).unwrap().kind {
            f.path = "/second.csv".into();
        }
        w.update(&s);
        assert_eq!(wait_for(&w, &wakes, 2), vec![("/second.csv".into(), Some((2, 2)))]);
        Arc::make_mut(&mut s.project).items.remove(&id);
        w.update(&s);
        assert!(w.paths.reload.is_empty());
        assert!(w.pending.lock().unwrap().paths.reload.is_empty());
    }

    /// Behind another app the files are stamped only at the slow interval; the window coming
    /// back to the front stamps them at once.
    #[test]
    fn behind_another_app_the_watcher_rests_until_the_window_is_back() {
        let disk = Arc::new(Disk::default());
        disk.set("/b.psd", (1, 1));
        let (mut w, wakes) = start(&disk, TICK, LONG).unwrap();
        w.set_focused(false);
        w.set_watched(Watched { reload: ["/b.psd".to_string()].into(), ..Default::default() });
        wait_for(&w, &wakes, 1);
        let looked = disk.looks.load(Ordering::SeqCst);
        disk.set("/b.psd", (2, 2));
        std::thread::sleep(TICK * 15);
        assert_eq!(disk.looks.load(Ordering::SeqCst), looked, "no stamping at the front interval while behind");
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        w.set_focused(true);
        assert_eq!(wait_for(&w, &wakes, 2), vec![("/b.psd".to_string(), Some((2, 2)))]);
    }

    /// Nothing to watch: the worker sleeps, stamping nothing; a new set is stamped at once and
    /// reported whole, and dropping the watcher ends the worker.
    #[test]
    fn nothing_watched_is_nothing_stamped_and_a_new_set_is_reported_whole() {
        let disk = Arc::new(Disk::default());
        disk.set("/c.psd", (1, 1));
        disk.set("/d.psd", (2, 2));
        let (mut w, wakes) = start(&disk, TICK, TICK).unwrap();
        w.set_focused(true);
        std::thread::sleep(TICK * 10);
        assert_eq!(disk.looks.load(Ordering::SeqCst), 0);
        w.set_watched(Watched { reload: ["/c.psd".to_string(), "/d.psd".to_string()].into(), ..Default::default() });
        assert_eq!(wait_for(&w, &wakes, 1), vec![("/c.psd".to_string(), Some((1, 1))), ("/d.psd".to_string(), Some((2, 2)))]);
        w.set_watched(Watched { reload: ["/d.psd".to_string()].into(), ..Default::default() });
        assert_eq!(wait_for(&w, &wakes, 2), vec![("/d.psd".to_string(), Some((2, 2)))], "the set is reported whole, so the session forgets /c.psd");
        w.set_watched(Watched::default());
        // The worker may already be past its wait with the old set: that one round of stamps
        // (one file) can still come, and nothing after it.
        let looked = disk.looks.load(Ordering::SeqCst);
        std::thread::sleep(TICK * 10);
        assert!(disk.looks.load(Ordering::SeqCst) <= looked + 1, "nothing watched, nothing stamped");
        let result = Arc::downgrade(&w.result);
        drop(w);
        let t0 = std::time::Instant::now();
        while result.upgrade().is_some() {
            assert!(t0.elapsed() < Duration::from_secs(5), "the worker is still running");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
