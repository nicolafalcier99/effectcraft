//! Render Queue runtime: the [`Exporter`] hook (implemented by `effectcraft-export`, wired by
//! `effectcraft-host`), output path resolution, and the render job that works through the queued
//! items, in the background (desktop UI) or blocking (CLI, agents, tests).
//!
//! The queue itself (items, Render Settings, Output Modules, status) lives in the project
//! (`project.render_queue`) so it is saved with it. A running job owns a snapshot of the project;
//! it reports progress through [`JobShared`], and [`Session::poll_render`] copies item status /
//! start time / render time back into the project.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use effectcraft_project::output_version::{self, VERSION_TOKEN};
use effectcraft_project::render_queue::{
    CurrentOrOff, EffectsMode, FrameSample, OutputFormat, OutputModule, PostRenderAction, ProxyUse, RenderQueueItem, RenderSettings, RenderStatus,
    RenderTiming, TemplateVars, expand_template,
};
use effectcraft_project::{Comp, ItemId, ItemKind, Layer, LayerSource, Project};
use effectcraft_render::{ExprHost, FootageSource};
use effectcraft_time::Tick;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{Event, Session};

/// Stack size of the render-queue worker. A template render that evaluates expressions looking up
/// compositions by name needs a little over the 2 MiB default in a debug build, which aborted the process (#4982).
const RENDER_THREAD_STACK: usize = 8 << 20;

/// The builder for the render-queue worker thread.
pub(crate) fn render_thread_builder() -> std::thread::Builder {
    std::thread::Builder::new().name("render-queue".into()).stack_size(RENDER_THREAD_STACK)
}

/// One export handed to the [`Exporter`].
pub struct ExportJob<'a> {
    /// Fail if a continuous vector and its fallback both fail during the draw.
    pub strict_footage: bool,
    /// Background Stop remains observable after the final frame callback.
    pub stop: Option<&'a AtomicBool>,
    pub project: &'a Project,
    pub footage: &'a dyn FootageSource,
    pub expr: Option<&'a dyn ExprHost>,
    /// A private timeline folder can gain external references while the job runs.
    pub staged_timeline: bool,
    pub item: &'a RenderQueueItem,
    /// GPU compositor to render with when the project's renderer is Mercury GPU Acceleration.
    pub accel: Option<&'a dyn effectcraft_render::Accelerator>,
    /// Resolved output path (templates expanded except the `#` frame-number run).
    pub path: &'a str,
    /// Free-space hook (Use Storage Overflow).
    pub storage: Option<&'a dyn effectcraft_project::render_queue::StorageQuota>,
    /// "#n Comp Name", for the render log.
    pub label: String,
    /// Settings ▸ General ▸ Switches Affect Nested Comps.
    pub nested_switches: bool,
    /// The layer caches of the Render Queue run this job belongs to (#3335): consecutive jobs
    /// start warm, and the run trims the accelerator's pooled textures once at its end. `None`:
    /// a one-off export (its own caches, trimmed when it ends).
    pub caches: Option<&'a RunCaches>,
    /// The compositor the queue item's output modules render on (#3335): the first module
    /// chooses (measuring a GPU project's first frames) and stores it here, the others follow.
    pub renderer: Option<&'a Mutex<Option<effectcraft_render::Backend>>>,
    /// Settings ▸ Memory & CPU ▸ GPU Frames Rendered at Once: 1 to 3, `None` for Auto.
    pub gpu_frames: Option<usize>,
    /// Settings ▸ Memory & CPU ▸ Render Threads, as it is now (the session updates it while
    /// the job runs; the exporter reads it before each batch of frames). `0` or `None`: every
    /// thread.
    pub render_threads: Option<&'a std::sync::atomic::AtomicUsize>,
    /// What each of a one-off export's own two layer caches may hold
    /// ([`Session::export_cache_budget`], #3941); `None`: the exporter's default.
    pub cache_budget: Option<usize>,
}

/// What the jobs of one Render Queue run keep between them (#3335): a layer cache per
/// compositor (a buffer an effect made on the GPU is not the CPU's), each with the session's
/// budget for an export's caches ([`Session::export_cache_budget`], #3941). Both are in the
/// memory accountant's common budget (#3301): they give way with the other caches when it is
/// full, so together they never hold more than it.
pub struct RunCaches {
    pub gpu: std::sync::Arc<effectcraft_render::LayerCache>,
    pub cpu: std::sync::Arc<effectcraft_render::LayerCache>,
}

impl RunCaches {
    /// The two caches, each with `budget` bytes, registered with the memory accountant.
    pub fn new(budget: usize) -> Self {
        let (gpu, cpu) = (std::sync::Arc::new(effectcraft_render::LayerCache::new(budget)), std::sync::Arc::new(effectcraft_render::LayerCache::new(budget)));
        let accountant = effectcraft_render::memory::Accountant::global();
        for cache in [&gpu, &cpu] {
            let holder: std::sync::Arc<dyn effectcraft_render::memory::MemoryHolder> = cache.clone();
            accountant.register(&holder);
        }
        RunCaches { gpu, cpu }
    }
}

/// Calls [`effectcraft_render::Accelerator::render_end`] when a Render Queue run ends, however
/// it ends (done, failed, stopped, panicked): its jobs leave the pooled textures to each other.
struct RunEnd<'a>(Option<&'a dyn effectcraft_render::Accelerator>);

impl Drop for RunEnd<'_> {
    fn drop(&mut self) {
        if let Some(a) = self.0 {
            a.render_end();
        }
    }
}

/// What an export wrote.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ExportResult {
    pub path: String,
    pub frames: u64,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
    pub seconds: f64,
    pub audio: bool,
    /// The render log written next to the output, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log: Option<String>,
    /// Files that went to storage overflow folders.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub overflow: Vec<String>,
    /// Where the time went and what ran the job (the render log's summary line).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timing: Option<RenderTiming>,
}

/// Encodes render queue items (implemented by the export layer).
pub trait Exporter: Send + Sync {
    /// Formats this build can write.
    fn formats(&self) -> Vec<OutputFormat>;
    /// Whether Skip Existing Files preserves sequence frames written by earlier items. Exporters
    /// without an existence check (such as memory sinks) must keep the conservative default.
    /// The check must cover the final destination for these settings, including any overflow.
    fn supports_skip_existing(&self, _settings: &effectcraft_project::render_queue::RenderSettings) -> bool {
        false
    }
    /// Whether finished files are written to the file system, where Version Number reads the
    /// output folder for the next free number. An exporter that hands them on instead (a memory
    /// sink: the web app's downloads) has no folder: the number then follows the files the queue's
    /// items last rendered.
    fn writes_files(&self) -> bool {
        true
    }
    /// Render and write one item (blocking). When `progress(done, total)` returns `false`,
    /// return `Err("cancelled")` and clean up the output. For a staged timeline movie,
    /// leave files in place because another project may already reference them.
    /// The timeline owner removes only empty staging directories.
    /// Completed earlier queue items and unrelated files must be preserved.
    fn export(&self, job: &ExportJob, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<ExportResult, String>;
    /// Render a timeline movie privately, without publishing it to the browser's download queue.
    /// Its memory may grow to `budget` bytes, what the timeline's earlier movies left: a write
    /// past it fails before memory grows, with [`TIMELINE_MOVIES_TOO_LARGE`].
    #[cfg(target_arch = "wasm32")]
    fn timeline_movie(&self, _job: &ExportJob, _budget: u64, _progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<(ExportResult, Vec<u8>), String> {
        Err("this exporter cannot stage timeline movies".into())
    }
    /// [`Exporter::export`] as a future: renders whose GPU readbacks are deferred (a browser
    /// job worker's WebGPU device) await the device between a frame's passes. The default runs
    /// the blocking export.
    fn export_async<'a>(&'a self, job: &'a ExportJob<'a>, progress: &'a mut dyn FnMut(u64, u64) -> bool) -> LocalFuture<'a, Result<ExportResult, String>> {
        Box::pin(async move { self.export(job, progress) })
    }
}

/// A boxed future that stays on its thread.
pub type LocalFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + 'a>>;

/// The error string an [`Exporter`] returns when cancelled.
pub const CANCELLED: &str = "cancelled";

/// Most bytes a browser timeline export's pre-rendered movies may hold, all together: the
/// archive, the transfer and the download blob need memory too.
pub const TIMELINE_MOVIES_BUDGET: u64 = 256 << 20;

/// The error of a timeline movie that would pass [`TIMELINE_MOVIES_BUDGET`].
pub const TIMELINE_MOVIES_TOO_LARGE: &str = "timeline movies exceed 256 MiB. Export a shorter composition or use the desktop app";

/// Live progress of a render job (serde for agents / the control channel).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct JobState {
    /// Item being rendered.
    pub current: Option<u64>,
    /// Names from the render snapshot, including the output module currently writing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comp_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// Frames in successful outputs and segments before the current one, within this item.
    /// Only the in-process CLI needs this offset. Keep the control protocol unchanged.
    #[serde(skip)]
    pub completed_output_frames: u64,
    /// Frames done / total of the current output segment.
    pub done: u64,
    pub total: u64,
    /// Seconds since the job started / since the current item started.
    pub elapsed: f64,
    pub item_elapsed: f64,
    /// Seconds since the current output module started.
    #[serde(default)]
    pub output_elapsed: f64,
    /// Estimated seconds left for the current output module.
    pub remaining: Option<f64>,
    /// Items rendered so far / items in this job.
    pub items_done: usize,
    pub items_total: usize,
    pub finished: bool,
    /// A pause is asked ([`Session::pause_render`]). The frames in progress finish first.
    #[serde(default)]
    pub paused: bool,
    /// The worker stands still: no frame is being rendered or encoded.
    #[serde(default)]
    pub held: bool,
}

impl JobState {
    pub fn frame_fraction(&self) -> f32 {
        if self.total == 0 { 0.0 } else { (self.done as f32 / self.total as f32).clamp(0.0, 1.0) }
    }
}

/// The last item outcome delivered by the render job, including items removed from the queue.
#[derive(Clone)]
pub struct LastRenderItem {
    pub id: u64,
    pub status: RenderStatus,
    pub seconds: f64,
}

/// Per-item status changes from the job thread, applied to the project by `poll_render`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "camelCase")]
pub enum ItemUpdate {
    Started {
        id: u64,
        unix: u64,
    },
    Finished {
        id: u64,
        status: RenderStatus,
        seconds: f64,
        output: Option<String>,
        /// Where the time went (done items only).
        #[serde(default)]
        timing: Option<RenderTiming>,
    },
}

impl ItemUpdate {
    fn id(&self) -> u64 {
        match self {
            Self::Started { id, .. } | Self::Finished { id, .. } => *id,
        }
    }

    /// Put what happened on the queue item it happened to.
    fn apply(&self, item: &mut RenderQueueItem) {
        match self {
            Self::Started { unix, .. } => {
                item.status = RenderStatus::Rendering;
                item.started = Some(*unix);
                item.render_time = None;
                item.last_timing = None;
            }
            Self::Finished { status, seconds, output, timing, .. } => {
                item.status = status.clone();
                // A rendered item is done: untick Render so the next Render does not take it again.
                if matches!(status, RenderStatus::Done) {
                    item.render = false;
                }
                item.render_time = Some(*seconds);
                if output.is_some() {
                    item.last_output = output.clone();
                }
                item.last_timing = timing.clone();
            }
        }
    }

    fn outcome(&self) -> Option<LastRenderItem> {
        match self {
            Self::Finished { id, status, seconds, .. } => Some(LastRenderItem { id: *id, status: status.clone(), seconds: *seconds }),
            Self::Started { .. } => None,
        }
    }
}

#[derive(Default)]
pub struct JobShared {
    pub cancel: AtomicBool,
    /// A pause is asked: the worker starts no new batch of frames while it is set (it is
    /// [`JobState::paused`], read without the lock).
    pause: AtomicBool,
    pub state: Mutex<JobState>,
    pub updates: Mutex<Vec<ItemUpdate>>,
    /// A waiting control request retains its own items across requeue/removal/project edits.
    reply: Mutex<Option<RenderReply>>,
    /// The items of this run that are not finished. Items join it while it runs
    /// ([`Session::start_or_join_render`]).
    pub(crate) waiting: Mutex<Waiting>,
    /// Settings ▸ Memory & CPU ▸ Render Threads for this run's exports: set when the job
    /// starts and again at every poll, so a change applies while it runs.
    pub threads: std::sync::atomic::AtomicUsize,
    /// Each item's latest terminal status for this run, in finishing order. Polls drain
    /// `updates` before the job ends, so the completion message reads these instead.
    outcomes: Mutex<Vec<(u64, RenderStatus)>>,
}

/// One queue item of a run: the project as it was when Render was pressed for it, and what it
/// writes (one output per output module and segment, see [`Session::segments`]).
#[derive(Clone)]
pub(crate) struct RunEntry {
    project: Arc<Project>,
    /// That press refused footage that cannot be read ([`ExportJob::strict_footage`]).
    strict_footage: bool,
    /// Settings ▸ General ▸ Switches Affect Nested Comps at the item's Render press.
    nested_switches: bool,
    modules: Vec<(RenderQueueItem, String)>,
}

/// An item of a running render: its project snapshot and its outputs.
type RunOutputs = (Arc<Project>, Vec<(RenderQueueItem, String)>);

impl RunEntry {
    fn id(&self) -> Option<u64> {
        self.modules.first().map(|(item, _)| item.id)
    }
}

/// The items of a running render that are not finished.
#[derive(Default)]
pub(crate) struct Waiting {
    /// Not started yet, in the order they render.
    queue: std::collections::VecDeque<RunEntry>,
    /// The one that renders now.
    current: Option<RunEntry>,
    /// The worker found nothing left and is ending: nothing can join this run any more.
    pub(crate) closed: bool,
    /// The highest item id that was ever in this run ([`Session::queue_id_floor`]).
    top: u64,
}

impl Waiting {
    /// Add `items` after the waiting ones, each with `project`, the project as it was at its
    /// Render press, whether that press was strict about its footage, and its Switches Affect
    /// Nested Comps setting.
    fn push(&mut self, project: &Arc<Project>, strict_footage: bool, nested_switches: bool, items: Vec<Vec<(RenderQueueItem, String)>>) {
        for modules in items.into_iter().filter(|modules| !modules.is_empty()) {
            let entry = RunEntry { project: project.clone(), strict_footage, nested_switches, modules };
            self.top = self.top.max(entry.id().unwrap_or(0));
            self.queue.push_back(entry);
        }
    }
}

/// Where a queue item is in the running render ([`Session::run_place`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunPlace {
    /// It renders now.
    Rendering,
    /// It starts after the items before it.
    Waiting,
}

impl RunPlace {
    /// The `inRun` value of `renderQueue.list`.
    pub fn id(self) -> &'static str {
        match self {
            RunPlace::Rendering => "rendering",
            RunPlace::Waiting => "waiting",
        }
    }
}

#[derive(Default)]
struct RenderReply {
    items: Vec<Value>,
    finished: bool,
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl JobShared {
    /// Retain the requesting command's items before the UI can edit or replace the queue.
    pub fn retain_reply_items(&self, items: Vec<Value>) {
        *lock(&self.reply) = Some(RenderReply { items, finished: false });
    }

    /// Whether completion and post-render actions have been applied to this run.
    pub fn reply_finished(&self) -> bool {
        lock(&self.reply).as_ref().is_some_and(|reply| reply.finished)
    }

    /// Final items for this run, independent of the current project and any later render.
    pub fn completed_items(&self) -> Option<Vec<Value>> {
        lock(&self.reply).as_ref().filter(|reply| reply.finished).map(|reply| reply.items.clone())
    }

    fn record_outcomes(&self, updates: &[ItemUpdate]) {
        let mut outcomes = lock(&self.outcomes);
        for update in updates {
            if let ItemUpdate::Finished { id, status, .. } = update {
                outcomes.retain(|(seen, _)| seen != id);
                outcomes.push((*id, status.clone()));
            }
        }
    }

    /// Items with a terminal update in this run, applied or still pending.
    pub(crate) fn ended(&self, id: u64) -> bool {
        let applied = lock(&self.outcomes).iter().any(|(seen, _)| *seen == id);
        applied || lock(&self.updates).iter().any(|u| matches!(u, ItemUpdate::Finished { id: seen, .. } if *seen == id))
    }

    fn update_reply(&self, updates: &[ItemUpdate]) {
        let mut reply = lock(&self.reply);
        let Some(reply) = reply.as_mut() else { return };
        for update in updates {
            let id = match update {
                ItemUpdate::Started { id, .. } | ItemUpdate::Finished { id, .. } => *id,
            };
            let Some(item) = reply.items.iter_mut().find(|item| item["id"].as_u64() == Some(id)).and_then(Value::as_object_mut) else { continue };
            match update {
                ItemUpdate::Started { unix, .. } => {
                    item.insert("status".into(), json!(RenderStatus::Rendering));
                    item.insert("statusLabel".into(), json!(RenderStatus::Rendering.label()));
                    item.insert("started".into(), json!(unix));
                    item.insert("render_time".into(), Value::Null);
                    item.remove("last_timing");
                }
                ItemUpdate::Finished { status, seconds, output, timing, .. } => {
                    // Each finish reports its own run: an item stopped before it started has no timing
                    match timing {
                        Some(timing) => item.insert("last_timing".into(), json!(timing)),
                        None => item.remove("last_timing"),
                    };
                    item.insert("status".into(), json!(status));
                    item.insert("statusLabel".into(), json!(status.label()));
                    if matches!(status, RenderStatus::Done) {
                        item.insert("render".into(), json!(false));
                    }
                    item.insert("render_time".into(), json!(seconds));
                    if let Some(output) = output {
                        item.insert("last_output".into(), json!(output));
                    }
                }
            }
        }
    }

    pub fn snapshot(&self) -> JobState {
        lock(&self.state).clone()
    }

    /// The first path this run holds for `item`'s output `module`, else for the item.
    fn held_output(&self, item: u64, module: &OutputModule) -> Option<String> {
        let q = lock(&self.waiting);
        let entry = q.current.iter().chain(q.queue.iter()).find(|e| e.id() == Some(item))?;
        entry.modules.iter().find(|(m, _)| m.output == *module).or_else(|| entry.modules.first()).map(|(_, path)| path.clone())
    }

    /// Where `item` is in this run; `None`: not in it (never was, or finished).
    fn place(&self, item: u64) -> Option<RunPlace> {
        let q = lock(&self.waiting);
        if q.current.as_ref().and_then(RunEntry::id) == Some(item) {
            Some(RunPlace::Rendering)
        } else if q.queue.iter().any(|e| e.id() == Some(item)) {
            Some(RunPlace::Waiting)
        } else {
            None
        }
    }

    /// The outputs of the items still in this run, each with the project it renders: the one
    /// rendering, then the waiting ones.
    fn run_outputs(&self) -> Vec<RunOutputs> {
        let q = lock(&self.waiting);
        q.current.iter().chain(q.queue.iter()).map(|e| (e.project.clone(), e.modules.clone())).collect()
    }

    /// Make the waiting items follow the queue: an item that is gone (removed, or undone) or
    /// unticked leaves the run, and the others render in the order of the list.
    fn sync(&self, queue: &[RenderQueueItem]) {
        let mut q = lock(&self.waiting);
        let before = q.queue.len();
        let place = |e: &RunEntry| e.id().and_then(|id| queue.iter().position(|i| i.id == id && i.render));
        q.queue.retain(|e| place(e).is_some());
        let mut entries: Vec<RunEntry> = q.queue.drain(..).collect();
        entries.sort_by_key(|e| place(e).unwrap_or(usize::MAX));
        q.queue.extend(entries);
        let dropped = before - q.queue.len();
        if dropped > 0 {
            let mut state = lock(&self.state);
            state.items_total = state.items_total.saturating_sub(dropped);
        }
    }

    /// Close the run after its worker died: the ids of the items it leaves unfinished.
    fn abandon(&self) -> Vec<u64> {
        let mut q = lock(&self.waiting);
        q.closed = true;
        let current = q.current.take();
        current.iter().chain(q.queue.iter()).filter_map(RunEntry::id).collect()
    }

    /// The job is over (`state` is this job's, locked): a pause that was asked ends with it.
    fn end(&self, state: &mut JobState) {
        state.finished = true;
        state.paused = false;
        state.held = false;
        self.pause.store(false, Ordering::Relaxed);
    }
}

/// A running (or finished, not yet polled) render job.
pub struct RenderJob {
    pub shared: Arc<JobShared>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// Rendering in a worker ([`crate::offload`]).
    pub remote: Option<crate::offload::RemoteRender>,
}

impl RenderJob {
    /// A job record with no local thread or worker, sharing `shared`: lets a host (or a test
    /// built without an exporter) hold an active job without rendering.
    pub fn detached(shared: Arc<JobShared>) -> Self {
        Self { shared, thread: None, remote: None }
    }

    pub fn is_finished(&self) -> bool {
        lock(&self.shared.state).finished
    }
    pub fn cancel(&self) {
        self.shared.cancel.store(true, Ordering::Relaxed);
    }
    /// Block until the worker thread ends.
    pub fn wait(&mut self) {
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Everything the worker needs, detached from the session.
struct Work {
    strict_footage: bool,
    project: Arc<Project>,
    footage: Arc<dyn FootageSource>,
    expr: Option<Arc<dyn ExprHost>>,
    accel: Option<Arc<dyn effectcraft_render::Accelerator>>,
    exporter: Arc<dyn Exporter>,
    storage: Option<Arc<dyn effectcraft_project::render_queue::StorageQuota>>,
    /// Per queue item: one (item with that output module, resolved path) per output module
    /// (and per segment, see [`Session::segments`]).
    items: Vec<Vec<(RenderQueueItem, String)>>,
    /// Settings ▸ General ▸ Switches Affect Nested Comps.
    nested_switches: bool,
    /// Settings ▸ Memory & CPU ▸ GPU Frames Rendered at Once.
    gpu_frames: Option<usize>,
    /// What each of the run's two layer caches may hold ([`Session::export_cache_budget`]).
    cache_budget: usize,
}

/// Where a relative render output goes when there is no default folder and the project is unsaved:
/// `~/Movies` when it exists, else the home folder itself.
pub(crate) fn default_output_base(home: Option<std::path::PathBuf>) -> Option<std::path::PathBuf> {
    let home = home.filter(|h| !h.as_os_str().is_empty())?;
    let movies = home.join("Movies");
    Some(if movies.is_dir() { movies } else { home })
}

/// The files renders handed on instead of writing them ([`Exporter::writes_files`] is false: the
/// web app's downloads) since the session started, of every output module and every item, also
/// one removed from the queue since. With no folder to read, Version Number counts these, so no
/// render is handed a name an earlier one had ([`Session::versioned_output`]).
///
/// It also records how each item's last render here ended, for the open project only.
#[derive(Default)]
pub struct HandedOn {
    /// By item id: the item as it was at its Render press, with that run's updates on it. Undo
    /// and redo read it for an item that was not in the list when its render ended.
    pub(crate) results: HashMap<u64, RenderQueueItem>,
    /// Of items whose render started.
    taken: Vec<String>,
    /// Of the running render's items that have not started yet, by item.
    waiting: Vec<(u64, String)>,
}

impl HandedOn {
    fn names(&self) -> impl Iterator<Item = &str> {
        self.taken.iter().map(String::as_str).chain(self.waiting.iter().map(|(_, path)| path.as_str()))
    }

    /// Item `id` of the running render started: its names stay taken whatever the outcome, as
    /// each output module's file is handed on when that module is done, so a later module that
    /// fails or is stopped leaves the earlier ones handed on.
    fn start(&mut self, id: u64) {
        let (of_item, others): (Vec<_>, Vec<_>) = std::mem::take(&mut self.waiting).into_iter().partition(|(item, _)| *item == id);
        self.waiting = others;
        self.taken.extend(of_item.into_iter().map(|(_, path)| path));
    }

    /// Item `id` of the running render finished: one that never started (stopped before its
    /// turn) handed nothing on and gives its names back.
    fn finish(&mut self, id: u64) {
        self.waiting.retain(|(item, _)| *item != id);
    }
}

/// The most steps from the counted version number to a name no file has.
const MAX_VERSION_STEPS: u32 = 10_000;

/// [`output_version::next_number`] for `name`.`extension` over every name in `folder`: names
/// only, nothing below the folder, no file is opened and no link is followed. A folder that is
/// not there yet holds no version. One that cannot be read, or not to its end, is an error, so the
/// number never comes from part of the folder.
fn next_in_folder(folder: &std::path::Path, name: &str, extension: &str) -> Result<u32, String> {
    let unreadable = |e: std::io::Error| format!("cannot read the output folder {}: {e}", folder.display());
    let mut next = output_version::next_number([], name, extension);
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(next),
        Err(e) => return Err(unreadable(e)),
    };
    // One name at a time: a large folder is counted whole without keeping its names.
    for entry in entries {
        // A name that is not Unicode is no version of one that is.
        if let Ok(file) = entry.map_err(unreadable)?.file_name().into_string() {
            next = next.max(output_version::next_number([file.as_str()], name, extension));
        }
    }
    Ok(next)
}

/// Whether nothing on disk has the name `path`: not a file, a folder or a link (also one that
/// points nowhere, so the link is not looked through).
fn is_free(path: &std::path::Path) -> bool {
    std::fs::symlink_metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

/// Bits per channel an output format writes for a project bit depth (named in the file when
/// Settings ▸ Export ▸ Append Bit Depth to File Name is on).
pub fn output_bits(format: OutputFormat, depth: effectcraft_project::BitDepth) -> u32 {
    use effectcraft_project::BitDepth;
    let project = match depth {
        BitDepth::Bpc8 => 8,
        BitDepth::Bpc16 => 16,
        BitDepth::Bpc32 => 32,
    };
    match format {
        // The default; a module's half float ([`OutputModule::exr_bit_depth`]) is read where the
        // module is known.
        OutputFormat::ExrSequence => 32,
        OutputFormat::PngSequence | OutputFormat::TiffSequence => project.min(16),
        OutputFormat::ProRes => 10,
        OutputFormat::Wav | OutputFormat::Aiff => 16,
        _ => 8,
    }
}

/// The bytes an output writes per frame, estimated from its data rate (H.264 bitrate, Apple's
/// published ProRes target rates at 1080p29.97 scaled by frame size, typical rates otherwise).
pub fn bytes_per_frame(om: &OutputModule, w: u32, h: u32, fps: f64) -> f64 {
    use effectcraft_project::render_queue::ProResProfile::*;
    let fps = fps.max(1.0);
    let px = (w as f64 * h as f64) / (1920.0 * 1080.0);
    let mbps = |m: f64| m * 1_000_000.0 / 8.0;
    match om.format {
        OutputFormat::H264 | OutputFormat::Hevc | OutputFormat::Av1 => om.bitrate_kbps as f64 * 1000.0 / 8.0 / fps,
        OutputFormat::ProRes => {
            let rate = match om.prores_profile {
                Proxy => 45.0,
                Lt => 102.0,
                Standard => 147.0,
                Hq => 220.0,
                P4444 => 330.0,
                P4444Xq => 500.0,
            };
            mbps(rate) * px / 29.97
        }
        // 24-bit RGB rows padded to even bytes, or 32-bit ARGB.
        OutputFormat::Uncompressed => {
            let bpp = if om.channels == effectcraft_project::render_queue::Channels::Rgba { 4 } else { 3 };
            ((w as u64 * bpp).next_multiple_of(2) * h as u64) as f64
        }
        // An 18-byte header and 24-bit BGR, 32-bit BGRA or 8-bit grey (Alpha) pixels, uncompressed.
        OutputFormat::TargaSequence => {
            use effectcraft_project::render_queue::Channels;
            let bpp = match om.channels {
                Channels::Rgb => 3,
                Channels::Rgba => 4,
                Channels::Alpha => 1,
            };
            (18 + w as u64 * h as u64 * bpp) as f64
        }
        OutputFormat::WebM => mbps(8.0) * px / fps,
        OutputFormat::Gif => w as f64 * h as f64 * 0.5,
        OutputFormat::Wav | OutputFormat::Aiff => om.audio_sample_rate as f64 * 4.0 / fps,
        _ => w as f64 * h as f64 * 3.0,
    }
}

pub(crate) fn unix_now() -> u64 {
    web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// How often a paused worker looks whether it may go on, or must stop.
#[cfg(not(target_arch = "wasm32"))]
const PAUSE_POLL: std::time::Duration = std::time::Duration::from_millis(20);

/// Stand still while a pause is asked and the render is not stopped; the seconds this took.
/// Called between batches of frames and between items, when no frame is being rendered or
/// encoded. A flag and a short sleep, not a condition variable: the stop paths set `cancel`
/// without waking anybody.
fn hold_while_paused(shared: &JobShared, notify: &mut dyn FnMut(&JobShared)) -> f64 {
    let asked = || shared.pause.load(Ordering::Relaxed) && !shared.cancel.load(Ordering::Relaxed);
    if !asked() {
        return 0.0;
    }
    // (a browser cannot sleep on its thread; a render there is never paused)
    #[cfg(target_arch = "wasm32")]
    {
        let _ = notify;
        0.0
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let t = web_time::Instant::now();
        lock(&shared.state).held = true;
        notify(shared);
        while asked() {
            std::thread::sleep(PAUSE_POLL);
        }
        lock(&shared.state).held = false;
        notify(shared);
        t.elapsed().as_secs_f64()
    }
}

/// Seconds since `start` without the `held` ones the worker stood still in a pause.
fn worked(start: web_time::Instant, held: f64) -> f64 {
    (start.elapsed().as_secs_f64() - held).max(0.0)
}

/// Render `items` with the session's footage, expressions and GPU (a worker's render). A
/// future: with deferred GPU readbacks (a browser job worker) each frame awaits the device
/// between its passes.
pub(crate) async fn run_items(
    s: &Session,
    strict_footage: bool,
    exporter: Arc<dyn Exporter>,
    items: Vec<Vec<(RenderQueueItem, String)>>,
    shared: &JobShared,
    notify: &mut dyn FnMut(&JobShared),
) {
    let work = Work {
        strict_footage,
        project: s.project.clone(),
        footage: s.footage.clone(),
        expr: s.expr.clone(),
        accel: s.accel.clone(),
        exporter,
        storage: s.storage_quota.clone(),
        items,
        nested_switches: s.prefs.general.switches_affect_nested_comps,
        gpu_frames: s.prefs.memory.gpu_frames(),
        cache_budget: s.export_cache_budget(),
    };
    run_work(work, shared, notify).await;
}

async fn run_work(mut w: Work, shared: &JobShared, notify: &mut dyn FnMut(&JobShared)) {
    let t0 = web_time::Instant::now();
    // Seconds the worker stood still (a pause): not part of the elapsed and render times.
    let mut waited = 0.0;
    {
        // The items wait in the job, where a later Render press adds more while this runs. (A
        // render started here put them there already, before its worker started.)
        let mut q = lock(&shared.waiting);
        q.push(&w.project, w.strict_footage, w.nested_switches, std::mem::take(&mut w.items));
        lock(&shared.state).items_total = q.queue.len();
    }
    // The run's layer caches belong to one picture of the project: an item that joined with a
    // later one starts with fresh caches.
    let mut caches = RunCaches::new(w.cache_budget);
    let mut cached = w.project.clone();
    let _run_end = RunEnd(w.accel.as_deref());
    let mut k = 0;
    loop {
        // A pause asked during the last frames of an item holds here, before the next one starts.
        if !lock(&shared.waiting).queue.is_empty() {
            waited += hold_while_paused(shared, notify);
        }
        let entry = {
            let mut q = lock(&shared.waiting);
            let next = q.queue.pop_front();
            q.closed = next.is_none();
            q.current = next.clone();
            next
        };
        let Some(entry) = entry else { break };
        let Some((item, output)) = entry.modules.first() else { continue };
        let project = &entry.project;
        if shared.cancel.load(Ordering::Relaxed) {
            lock(&shared.updates).push(ItemUpdate::Finished { id: item.id, status: RenderStatus::UserStopped, seconds: 0.0, output: None, timing: None });
            k += 1;
            continue;
        }
        if !Arc::ptr_eq(project, &cached) {
            caches = RunCaches::new(w.cache_budget);
            cached = project.clone();
        }
        let t1 = web_time::Instant::now();
        let mut item_waited = 0.0;
        lock(&shared.updates).push(ItemUpdate::Started { id: item.id, unix: unix_now() });
        {
            let mut s = lock(&shared.state);
            s.current = Some(item.id);
            s.comp_name = project.item(item.comp).map(|i| i.name.clone());
            s.output = Some(output.clone());
            s.completed_output_frames = 0;
            s.done = 0;
            s.total = 0;
            s.items_done = k;
            s.elapsed = worked(t0, waited);
            s.item_elapsed = 0.0;
            s.output_elapsed = 0.0;
            s.remaining = None;
        }
        notify(shared);
        // Every output module encodes the same frames (Composition ▸ Add Output Module); the
        // first module's file is the item's output.
        let mut r: Result<ExportResult, String> = Err("no output module".into());
        let renderer = Mutex::new(None);
        let mut completed_output_frames = 0u64;
        for (mi, (mitem, path)) in entry.modules.iter().enumerate() {
            let output_start = web_time::Instant::now();
            let mut output_waited = 0.0;
            let name = project.item(mitem.comp).map(|i| i.name.clone()).unwrap_or_default();
            let index = project.render_queue.iter().position(|i| i.id == mitem.id).map_or(0, |i| i + 1);
            if mi != 0 {
                {
                    let mut s = lock(&shared.state);
                    s.output = Some(path.clone());
                    s.completed_output_frames = completed_output_frames;
                    s.done = 0;
                    s.total = 0;
                    s.elapsed = worked(t0, waited);
                    s.item_elapsed = worked(t1, item_waited);
                    s.output_elapsed = 0.0;
                    s.remaining = None;
                }
                notify(shared);
            }
            let job = ExportJob {
                strict_footage: entry.strict_footage,
                stop: Some(&shared.cancel),
                project,
                footage: w.footage.as_ref(),
                expr: w.expr.as_deref(),
                staged_timeline: false,
                accel: w.accel.as_deref(),
                item: mitem,
                path,
                storage: w.storage.as_deref(),
                label: format!("#{index} {name} (output module {})", mi + 1),
                nested_switches: entry.nested_switches,
                caches: Some(&caches),
                renderer: Some(&renderer),
                gpu_frames: w.gpu_frames,
                render_threads: Some(&shared.threads),
                cache_budget: Some(w.cache_budget),
            };
            let rr = w
                .exporter
                .export_async(&job, &mut |done, total| {
                    {
                        let mut s = lock(&shared.state);
                        s.done = done;
                        s.total = total;
                        s.elapsed = worked(t0, waited);
                        s.item_elapsed = worked(t1, item_waited);
                        s.output_elapsed = worked(output_start, output_waited);
                        s.remaining = (done > 0 && total > 0).then(|| s.output_elapsed / done as f64 * total.saturating_sub(done) as f64);
                    }
                    notify(shared);
                    // The exporter reports between batches of frames: nothing is being rendered
                    // or encoded now, so a pause holds here and the next batch is the same batch
                    // after it. After the last frames the file is finished instead.
                    if done < total {
                        let held = hold_while_paused(shared, notify);
                        waited += held;
                        item_waited += held;
                        output_waited += held;
                    }
                    !shared.cancel.load(Ordering::Relaxed)
                })
                .await;
            // (the item's timing and output are those of the first output module's export; the
            // others, and the later segments of a split output, are not part of it)
            match rr {
                Ok(res) => {
                    // Publish the offset together with the next counter reset, even if
                    // no progress callback was observed for this segment.
                    completed_output_frames = completed_output_frames.saturating_add(res.frames);
                    if mi == 0 {
                        r = Ok(res);
                    }
                }
                Err(e) => {
                    r = Err(e);
                    break;
                }
            }
        }
        let seconds = worked(t1, item_waited);
        let up = match r {
            Ok(res) => ItemUpdate::Finished { id: item.id, status: RenderStatus::Done, seconds, output: Some(res.path), timing: res.timing },
            Err(e) if e == CANCELLED => ItemUpdate::Finished { id: item.id, status: RenderStatus::UserStopped, seconds, output: None, timing: None },
            Err(e) => {
                log::warn!("render queue: item {} failed: {e}", item.id);
                ItemUpdate::Finished { id: item.id, status: RenderStatus::Failed(e), seconds, output: None, timing: None }
            }
        };
        lock(&shared.updates).push(up);
        lock(&shared.waiting).current = None;
        k += 1;
        notify(shared);
    }
    let mut s = lock(&shared.state);
    s.items_done = k;
    s.current = None;
    s.comp_name = None;
    s.output = None;
    s.elapsed = worked(t0, waited);
    shared.end(&mut s);
}

/// The Render Settings of a queued item that decide which layers its render draws.
#[derive(Clone, Copy, PartialEq)]
struct QueuedRules {
    effects: EffectsMode,
    solo_off: bool,
    guides: bool,
    proxy: ProxyUse,
}

/// The top-level composition times an item's output frames actually sample.
struct QueuedSamples<'a> {
    settings: &'a RenderSettings,
    frames: u64,
    first: Tick,
    last: Tick,
}

impl<'a> QueuedSamples<'a> {
    fn new(settings: &'a RenderSettings, comp: &Comp) -> Self {
        let frames = settings.frame_count(comp);
        let (first, _) = Self::times(settings.sample(comp, 0));
        let (_, last) = Self::times(settings.sample(comp, frames - 1));
        Self { settings, frames, first, last }
    }

    fn times(sample: FrameSample) -> (Tick, Tick) {
        match sample {
            FrameSample::Progressive(time) => (time, time),
            FrameSample::Fields { first, second, .. } => (first, second),
        }
    }

    fn includes(&self, comp: &Comp, layer: &Layer) -> bool {
        if layer.is_active_at(self.first) || layer.is_active_at(self.last) {
            return true;
        }
        if layer.in_point > self.last || layer.out_point <= self.first {
            return false;
        }

        // The last sample of each frame is nondecreasing, including 3:2 pulldown.
        // Find the first frame that might sample the layer, then check both of its fields.
        let mut low = 0;
        let mut high = self.frames - 1;
        while low < high {
            let mid = low + (high - low) / 2;
            let (_, last) = Self::times(self.settings.sample(comp, mid));
            if last < layer.in_point {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        let (first, last) = Self::times(self.settings.sample(comp, low));
        layer.is_active_at(first) || layer.is_active_at(last)
    }
}

/// The reason of the first item of `problems` that failed before it could start.
fn first_failure(problems: &[(u64, RenderStatus)]) -> Option<String> {
    problems.iter().find_map(|(_, status)| if let RenderStatus::Failed(reason) = status { Some(reason.clone()) } else { None })
}

/// What [`Session::check_run`] found.
struct RunCheck {
    /// The items that may not render, each with why.
    refused: Vec<crate::output_guard::Refused>,
    /// How many of them, the first ones, would replace files the project reads.
    replacing: usize,
    /// Outputs that would write a file another output of the run writes.
    duplicates: Vec<crate::output_guard::DuplicateOutput>,
}

/// The error of a render in which every item was refused: `count` items, `replacing` of them
/// because of the file they would replace.
fn refused_reply(first: &crate::output_guard::Refused, count: usize, replacing: usize) -> String {
    match count {
        1 => first.reason.clone(),
        _ if count == replacing => format!("{count} items would replace files the project reads; first: {}", first.reason),
        _ => format!("{count} items were not rendered; first: {}", first.reason),
    }
}

/// The id of a new item of `queue`: above every id in it and above `floor`
/// ([`Session::queue_id_floor`]). Every command that queues an item takes its id from here.
pub(crate) fn next_item_id(queue: &[RenderQueueItem], floor: u64) -> u64 {
    queue.iter().map(|i| i.id).max().unwrap_or(0).max(floor) + 1
}

impl Session {
    /// The project's name for `[projectName]` (file stem, or "Untitled Project").
    pub fn project_name(&self) -> String {
        self.path
            .as_deref()
            .and_then(|p| std::path::Path::new(p).file_stem())
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "Untitled Project".into())
    }

    /// The output path of a queue item: template tokens expanded, ending in the format's
    /// extension exactly once ([`OutputFormat::with_extension`]), relative paths resolved against
    /// the project's folder (an unsaved project's against ~/Movies or home). `None` when the comp is gone or the
    /// output is empty ("Needs Output").
    ///
    /// With the Version Number token (`_r[versionNumber]`) this is the file the next render
    /// writes ([`Session::versioned_output`]); a token that cannot be filled in is left as it is
    /// (rendering the item then fails with the reason).
    pub fn resolve_output(&self, item: &RenderQueueItem) -> Option<String> {
        let tpl = item.output.output.trim();
        if tpl.is_empty() {
            return None;
        }
        if tpl.contains(VERSION_TOKEN)
            && let Ok(path) = self.versioned_output(item)
        {
            return Some(path);
        }
        // The format's extension exactly once, whatever the name or a save dialog added (#293).
        let p = item.output.format.with_extension(&self.template_text(item, tpl)?);
        self.in_output_folder(&p)
    }

    /// The file the next render of an item with the Version Number token writes: the token is
    /// one more than the highest version of the name in the output folder
    /// ([`output_version::next_number`]), then stepped up until no file has the name, so the
    /// automatic number never lands on a file that is there. Fails with the reason when the
    /// token cannot be used.
    ///
    /// The folder, and with Use Storage Overflow the overflow folders, are read on every call
    /// (their names only: no file is opened and no link is followed) and nothing is kept, so a
    /// render never starts from a stale number.
    pub(crate) fn versioned_output(&self, item: &RenderQueueItem) -> Result<String, String> {
        let place = || output_version::TOKEN_PLACE.to_string();
        let tpl = item.output.output.trim();
        let format = item.output.format;
        if format.is_sequence() {
            return Err(output_version::NO_SEQUENCES.into());
        }
        if let Some(problem) = output_version::token_problem(tpl) {
            return Err(problem.into());
        }
        // The text around the token is expanded on its own, so a composition's name can neither
        // bring a second token in nor move this one.
        let (before, after) = tpl.split_once(VERSION_TOKEN).ok_or_else(place)?;
        let before = self.template_text(item, before).ok_or("composition missing")?;
        let after = self.template_text(item, after).ok_or("composition missing")?;
        // The format's extension exactly once, as for every output; the name must still end
        // where the token stands.
        let whole = format.with_extension(&format!("{before}{after}"));
        let extension = whole
            .strip_prefix(before.as_str())
            .and_then(|rest| rest.strip_prefix('.'))
            .filter(|extension| !extension.is_empty() && !extension.contains(['.', '/', '\\']))
            .ok_or_else(place)?;
        // (folder)/(name)(separator)(letter)
        let lettered = self.in_output_folder(&before).ok_or_else(place)?;
        let lettered = std::path::Path::new(&lettered);
        let folder = lettered.parent().map(std::path::Path::to_path_buf).unwrap_or_default();
        let file = lettered.file_name().and_then(|name| name.to_str()).ok_or_else(place)?;
        let mut end = file.char_indices().rev();
        let (Some((_, letter)), Some((at, separator))) = (end.next(), end.next()) else { return Err(place()) };
        let name = &file[..at];
        if name.is_empty() {
            return Err(place());
        }
        // With Use Storage Overflow and a storage hook the exporter can move the file to an
        // overflow folder (the destinations the duplicate check covers too): a version there is
        // taken as well.
        let mut folders = vec![folder.clone()];
        if item.settings.storage_overflow && self.storage_quota.is_some() {
            folders.extend(self.project.render_prefs.overflow_folders.iter().map(std::path::PathBuf::from));
        }
        // An exporter that writes no files (the web app, whose renders become downloads) has no
        // folder to read: the files the queue's items last rendered there count instead, and
        // every file this session's renders handed on there (each output module's, not only the
        // first one an item keeps as its last output).
        let on_disk = self.outputs_on_disk();
        let mut number = if on_disk {
            let mut number = output_version::next_number([], name, extension);
            for folder in &folders {
                number = number.max(next_in_folder(folder, name, extension)?);
            }
            number
        } else {
            let rendered = self
                .project
                .render_queue
                .iter()
                .filter_map(|it| it.last_output.as_deref())
                .chain(self.handed_on.names())
                .map(std::path::Path::new)
                .filter(|path| path.parent().is_some_and(|parent| folders.iter().any(|folder| folder.as_path() == parent)))
                .filter_map(|path| path.file_name()?.to_str());
            output_version::next_number(rendered, name, extension)
        };
        for _ in 0..MAX_VERSION_STEPS {
            let file = format!("{}.{extension}", output_version::with_ending(name, separator, letter, number));
            let candidate = folder.join(&file).to_string_lossy().to_string();
            // Anything under the name counts, in every folder the file can go to, also a link that
            // points nowhere; a name that cannot be looked at is not taken as free. The render log
            // of a failed render, which took its movie away, keeps its version too, so a retry
            // does not write over that log. (The exporter also opens the file only if it is new:
            // another render can take the name after this check.)
            let free = || {
                folders.iter().all(|folder| is_free(&folder.join(&file)))
                    && is_free(std::path::Path::new(&effectcraft_project::render_queue::log_path(&candidate)))
            };
            if !on_disk || free() {
                return Ok(candidate);
            }
            let Some(next) = number.checked_add(1) else { break };
            number = next;
        }
        Err(format!("no free version number for {name}.{extension}"))
    }

    /// Whether renders write files to the file system, so Version Number reads the output folder
    /// (see [`Exporter::writes_files`]).
    fn outputs_on_disk(&self) -> bool {
        !cfg!(target_arch = "wasm32") && self.exporter.as_ref().is_none_or(|exporter| exporter.writes_files())
    }

    /// `text` (a piece of an Output To template) with the item's tokens expanded. `None` when the
    /// comp is gone.
    fn template_text(&self, item: &RenderQueueItem, text: &str) -> Option<String> {
        let comp = self.project.comp(item.comp)?;
        let name = self.project.item(item.comp).map(|i| i.name.clone()).unwrap_or_default();
        let (w, h) = item.output.output_size(comp, &item.settings);
        let rate = item.settings.rate(comp);
        let n = item.settings.frame_count(comp) as i64;
        let f0 = item.settings.first_frame(comp);
        let pname = self.project_name();
        let vars =
            TemplateVars { comp_name: &name, project_name: &pname, width: w, height: h, frame_rate: rate.as_f64(), start_frame: f0, end_frame: f0 + n - 1 };
        Some(expand_template(text, item.output.format, &vars))
    }

    /// An expanded output path as it is when absolute, else in the folder relative outputs go to.
    fn in_output_folder(&self, p: &str) -> Option<String> {
        let path = std::path::Path::new(p);
        if path.is_absolute() {
            return Some(p.to_string());
        }
        // Settings ▸ Export ▸ Default Output Folder, else the project's folder.
        let folder = self.prefs.export.default_output_folder.trim();
        let base = (!folder.is_empty()).then(|| std::path::PathBuf::from(folder));
        // A project saved under a bare filename has the empty path as its parent. It sits in the
        // working directory, so resolve against that rather than falling through to the
        // unsaved-project default below (#1427).
        let base = base.or_else(|| {
            self.path
                .as_deref()
                .and_then(|s| std::path::Path::new(s).parent())
                .map(|d| if d.as_os_str().is_empty() { std::path::PathBuf::from(".") } else { d.to_path_buf() })
        });
        // Unsaved project: ~/Movies, else the home folder (as FilmCraft's exports do). The working directory
        // is `/` for an app started from the macOS Finder, where nothing can be written (#446).
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(std::path::PathBuf::from);
        let base = base.or_else(|| default_output_base(home));
        // (the web has no working directory: relative outputs land in its virtual root)
        let base = base.or_else(|| std::env::current_dir().ok()).or_else(|| cfg!(target_arch = "wasm32").then(|| "/".into()))?;
        Some(base.join(path).to_string_lossy().to_string())
    }

    /// Settings ▸ Export ▸ Segment Sequences / Segment Movie Files: the (item, path) outputs one
    /// output module writes. Sequences go into numbered folders of Files per Segment frames each
    /// (`out/Comp 1_001/Comp 1_00000.png`…); movies into numbered files of about Segment Size MB
    /// each (`Comp 1_001.mp4`…), cut at the frame count the output's data rate gives.
    pub fn segments(&self, item: &RenderQueueItem, path: &str) -> Vec<(RenderQueueItem, String)> {
        let Some(comp) = self.project.comp(item.comp) else { return vec![(item.clone(), path.to_string())] };
        let fmt = item.output.format;
        let frames = item.settings.frame_count(comp);
        let (w, h) = item.settings.output_size(comp);
        let bpf = bytes_per_frame(&item.output, w, h, item.settings.rate(comp).as_f64());
        let Some(per) = self.prefs.segment_frames(frames, fmt.is_sequence(), bpf) else { return vec![(item.clone(), path.to_string())] };
        let p = std::path::Path::new(path);
        let dir = p.parent().map(|d| d.to_path_buf()).unwrap_or_default();
        let stem = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let ext = p.extension().map(|s| s.to_string_lossy().to_string());
        let rate = item.settings.rate(comp);
        let f0 = item.settings.first_frame(comp);
        let mut out = vec![];
        let mut i = 0;
        let mut k = 1;
        while i < frames {
            let n = per.min(frames - i);
            let mut m = item.clone();
            let (start, end) = (rate.tick_of(f0 + i as i64), rate.tick_of(f0 + (i + n) as i64));
            m.settings.time_span = effectcraft_project::render_queue::TimeSpan::Custom { start, end };
            let seg = if fmt.is_sequence() {
                let base = stem.trim_end_matches(['#', '[', ']', '_']).to_string();
                let folder = dir.join(format!("{base}_{k:03}"));
                folder.join(p.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default())
            } else {
                dir.join(match &ext {
                    Some(e) => format!("{stem}_{k:03}.{e}"),
                    None => format!("{stem}_{k:03}"),
                })
            };
            out.push((m, seg.to_string_lossy().to_string()));
            i += n;
            k += 1;
        }
        out
    }

    /// Whether a render job is running.
    pub fn is_rendering(&self) -> bool {
        self.render_job.as_ref().is_some_and(|j| !j.is_finished())
    }

    /// Live job progress.
    pub fn render_progress(&self) -> Option<JobState> {
        self.render_job.as_ref().map(|j| j.shared.snapshot())
    }

    /// Where the queue item `item` is in the running render: `None` when it is not in it, when
    /// no render runs here (a worker's render is not followed item by item) and once the job is
    /// finished. Read from the job, never from the item's saved status: undo brings old statuses
    /// back, and a finished job that was not polled yet holds nothing.
    pub fn run_place(&self, item: u64) -> Option<RunPlace> {
        let job = self.render_job.as_ref().filter(|j| j.remote.is_none() && !j.is_finished())?;
        job.shared.place(item)
    }

    /// Whether a render runs in a worker ([`crate::offload`]): it is not followed item by item,
    /// so its queue stays locked.
    pub fn worker_rendering(&self) -> bool {
        self.render_job.as_ref().is_some_and(|j| j.remote.is_some() && !j.is_finished())
    }

    /// Make the running render follow the queue (called on every project change: remove,
    /// untick, move and undo all come here): see `JobShared::sync`.
    pub(crate) fn sync_run(&self) {
        if let Some(job) = self.render_job.as_ref().filter(|j| j.remote.is_none() && !j.is_finished()) {
            job.shared.sync(&self.project.render_queue);
        }
    }

    /// Whether a pause is asked of the running render ([`Session::pause_render`]).
    pub fn render_paused(&self) -> bool {
        self.render_job.as_ref().is_some_and(|j| {
            let state = lock(&j.shared.state);
            state.paused && !state.finished
        })
    }

    /// No new queue item may have an id at or below this: the highest id in the render job that
    /// is not polled yet, or rendered since the project was opened (`0` when there is none). An
    /// item can leave the list while it renders (undo of its add, deleting its composition); a
    /// new item with its id would show that render's progress, be locked, and end with its
    /// status.
    pub(crate) fn queue_id_floor(&self) -> u64 {
        let rendered = self.handed_on.results.keys().copied().max().unwrap_or(0);
        let Some(job) = &self.render_job else { return rendered };
        let remote = job.remote.as_ref().and_then(|r| r.ids.iter().copied().max()).unwrap_or(0);
        lock(&job.shared.waiting).top.max(remote).max(rendered)
    }

    /// The file an item's Output To stands for now. With the automatic Version Number, an item
    /// in the running render names the file that render holds for it (counting the folder again
    /// would name the next one); otherwise [`Session::resolve_output`].
    pub fn current_output(&self, item: &RenderQueueItem) -> Option<String> {
        if item.output.output.contains(VERSION_TOKEN)
            && let Some(job) = self.render_job.as_ref().filter(|j| j.remote.is_none() && !j.is_finished())
            && let Some(path) = job.shared.held_output(item.id, &item.output)
        {
            return Some(path);
        }
        self.resolve_output(item)
    }

    /// Note the queue items `ids` as they are at their Render press ([`HandedOn::results`]).
    fn record_run_items(&mut self, ids: &[u64]) {
        for item in self.project.render_queue.iter().filter(|i| ids.contains(&i.id)) {
            self.handed_on.results.insert(item.id, item.clone());
        }
    }

    /// Whether the running render can be paused (`pause`) or resumed now, and why not.
    pub fn can_pause_render(&self, pause: bool) -> Result<(), String> {
        let Some(job) = self.render_job.as_ref().filter(|j| !j.is_finished()) else { return Err("not rendering".into()) };
        if job.remote.is_some() || cfg!(target_arch = "wasm32") {
            return Err("a render in a worker cannot be paused".into());
        }
        match (pause, lock(&job.shared.state).paused) {
            (true, true) => Err("the render is already paused".into()),
            (false, false) => Err("the render is not paused".into()),
            _ => Ok(()),
        }
    }

    /// Pause the running render, or resume it. A paused render starts no new batch of frames:
    /// the frames in progress finish (then [`JobState::held`] is set), the file stays open, and
    /// no waiting item starts. Resume goes on with the next frame. Stop works while paused.
    pub fn pause_render(&mut self, pause: bool) -> Result<(), String> {
        self.can_pause_render(pause)?;
        let Some(job) = &self.render_job else { return Err("not rendering".into()) };
        {
            // Under the state's lock, as the worker's end is: a pause never outlives its job.
            let mut state = lock(&job.shared.state);
            if state.finished {
                return Err("not rendering".into());
            }
            state.paused = pause;
            job.shared.pause.store(pause, Ordering::Relaxed);
        }
        self.toast(if pause { "Render paused" } else { "Render resumed" });
        Ok(())
    }

    /// The latest item result, including a terminal update still awaiting application.
    pub(crate) fn last_render_outcome(&self) -> Option<LastRenderItem> {
        // Workers enqueue their item outcomes before publishing the finished job snapshot.
        // Leave those updates pending for poll_render to apply status and post-render edits.
        self.render_job.as_ref().and_then(|job| lock(&job.shared.updates).iter().rev().find_map(ItemUpdate::outcome)).or_else(|| self.last_render_item.clone())
    }

    /// The (item, resolved output path) of each output of `it`: one per output module and, with
    /// Segment Sequences / Segment Movie Files, per segment. `formats`: the ones that can be
    /// written (`None`: all). Fails with the status the item gets instead.
    pub(crate) fn outputs_of(&self, it: &RenderQueueItem, formats: Option<&[OutputFormat]>) -> Result<Vec<(RenderQueueItem, String)>, RenderStatus> {
        let mut modules = vec![];
        for om in it.output_modules() {
            let mut m = it.clone();
            m.output = om.clone();
            // Version Number: the token is filled in here, once for this render, or the item
            // fails with the reason before anything is written.
            let automatic = om.output.contains(VERSION_TOKEN) && self.project.comp(it.comp).is_some();
            let resolved = if automatic { Some(self.versioned_output(&m).map_err(RenderStatus::Failed)?) } else { self.resolve_output(&m) };
            match resolved {
                Some(p) if formats.is_none_or(|f| f.contains(&om.format)) => {
                    // Settings ▸ Export: Append Bit Depth to File Name, Segment Sequences /
                    // Movie Files.
                    let bits =
                        if om.format == OutputFormat::ExrSequence { om.exr_bit_depth.bits() } else { output_bits(om.format, self.project.settings.bit_depth) };
                    let named = self.prefs.output_name(&p, bits);
                    let outputs = self.segments(&m, &named);
                    // Those settings change the name after the number was chosen: the file
                    // written would not be the one that was checked, every render would take the
                    // same number and write over the last one.
                    if automatic && !matches!(outputs.as_slice(), [(_, only)] if *only == p) {
                        return Err(RenderStatus::Failed(output_version::NOT_WITH_NAME_SETTINGS.into()));
                    }
                    modules.extend(outputs);
                }
                Some(_) => return Err(RenderStatus::Failed(format!("{} export is not available", om.format.label()))),
                None if self.project.comp(it.comp).is_none() => return Err(RenderStatus::Failed("composition missing".into())),
                None => return Err(RenderStatus::NeedsOutput),
            }
        }
        Ok(modules)
    }

    /// What the next Render would write: for each queued item its [`Session::outputs_of`], and
    /// the status of each queued item that has none.
    pub(crate) fn queued_outputs(&self, formats: &[OutputFormat]) -> (Vec<Vec<(RenderQueueItem, String)>>, Vec<(u64, RenderStatus)>) {
        let (mut items, mut problems) = (Vec::new(), Vec::new());
        for it in self.project.render_queue.iter().filter(|i| i.is_queued()) {
            match self.outputs_of(it, Some(formats)) {
                Ok(modules) => items.push(modules),
                Err(status) => problems.push((it.id, status)),
            }
        }
        (items, problems)
    }

    /// The ids of the enabled effects that the next Render would run through and that nothing
    /// provides: a project made with a plug-in or external helper that is not loaded here. The
    /// render leaves such an effect out without an error. Looks at the queued items'
    /// compositions and the compositions nested in them, with each item's sampled times and
    /// Render Settings (Effects, Solo Switches, Guide Layers, Proxy Use) applied: a layer the
    /// renderer does not draw takes no part, unless a drawn layer reads it as its track matte or
    /// through a layer parameter, and a nested composition drawn through its proxy is not entered.
    pub fn queued_missing_effects(&self) -> Vec<String> {
        let mut stack: Vec<_> = self
            .project
            .render_queue
            .iter()
            .filter(|item| item.is_queued())
            .filter_map(|item| {
                let comp = self.project.comp(item.comp)?;
                let rules = QueuedRules {
                    effects: item.settings.effects,
                    solo_off: item.settings.solo == CurrentOrOff::AllOff,
                    guides: item.settings.guide_layers == CurrentOrOff::Current,
                    proxy: item.settings.proxy_use,
                };
                Some((item.comp, rules, Some(QueuedSamples::new(&item.settings, comp))))
            })
            .collect();
        let mut seen_nested = Vec::new();
        let mut missing = std::collections::BTreeSet::new();
        while let Some((id, rules, samples)) = stack.pop() {
            // Items of the same top-level comp can have different frame rates or field times.
            if samples.is_none() {
                if seen_nested.contains(&(id, rules)) {
                    continue;
                }
                seen_nested.push((id, rules));
            }
            let Some(comp) = self.project.comp(id) else { continue };
            // Nested comps may be stretched or time-remapped. Keep their full duration
            // as a conservative bound once their wrapper can take part in the render.
            let sampled = |layer: &&Layer| match &samples {
                Some(samples) => samples.includes(comp, layer),
                None => layer.in_point < comp.duration && layer.out_point > Tick::ZERO,
            };
            let candidates: Vec<&Layer> = comp.layers.iter().filter(sampled).collect();
            // The layers the renderer draws (the filter of `Accelerator::visible_layers`, with the
            // item's Solo Switches and Guide Layers; guide layers draw only in their own
            // comp), and the ones they read.
            let any_solo = !rules.solo_off && comp.any_solo();
            let mut counted: Vec<bool> =
                candidates.iter().map(|l| l.has_video() && !l.environment && (!any_solo || l.switches.solo) && (rules.guides || !l.switches.guide)).collect();
            loop {
                let read: Vec<_> = candidates
                    .iter()
                    .zip(&counted)
                    .filter(|(_, counted)| **counted)
                    .flat_map(|(l, _)| l.track_matte.iter().map(|m| m.layer).chain(l.picked_layers()))
                    .collect();
                let mut changed = false;
                for (layer, counted) in candidates.iter().zip(counted.iter_mut()) {
                    if !*counted && read.contains(&layer.id) {
                        *counted = true;
                        changed = true;
                    }
                }
                if !changed {
                    break;
                }
            }
            for layer in candidates.into_iter().zip(counted).filter_map(|(layer, counted)| counted.then_some(layer)) {
                if let LayerSource::Comp { item } = layer.source {
                    // A proxy of the nested comp that this render uses is drawn instead of the comp.
                    let proxied =
                        self.project.item(item).and_then(|it| it.proxy.as_deref()).is_some_and(|px| rules.proxy.uses(true, px.enabled) && px.footage.has_video);
                    if !proxied {
                        stack.push((item, QueuedRules { guides: false, ..rules }, None));
                    }
                }
                // The renderer runs no effect of a layer with its Effects switch off (after the
                // item's All On / All Off has been applied to it).
                let effects_on = match rules.effects {
                    EffectsMode::Current => layer.switches.effects,
                    EffectsMode::AllOn => true,
                    EffectsMode::AllOff => false,
                };
                if !effects_on {
                    continue;
                }
                missing.extend(layer.effects().into_iter().flat_map(|fx| fx.groups()).filter_map(|g| match &g.kind {
                    effectcraft_project::GroupKind::Effect { effect } if g.enabled && crate::effects::find(effect).is_none() => Some(effect.clone()),
                    _ => None,
                }));
            }
        }
        missing.into_iter().collect()
    }

    /// Start rendering every queued item, refusing outputs that replace footage, proxies or
    /// the project file. Other existing outputs keep the exporter's usual replacement policy.
    /// `wait`: block until done, otherwise render in the background and poll regularly.
    /// While a render runs here, the queued items that are not in it join it instead
    /// ([`Session::start_or_join_render`]).
    pub fn start_render(&mut self, wait: bool) -> Result<Vec<u64>, String> {
        self.start_render_with(wait, true)
    }

    /// [`Session::start_render`]; without `allow_missing`, an item whose composition uses footage
    /// that cannot be read (a file that is not there, or one outside the automation read roots)
    /// is refused too, as it would render without that footage (#4365).
    pub fn start_render_with(&mut self, wait: bool, allow_missing: bool) -> Result<Vec<u64>, String> {
        self.start_or_join_render(wait, allow_missing).map(|(ids, _)| ids)
    }

    /// [`Session::start_render_with`], and whether the items joined a render that was running
    /// already: they start after the items waiting in it, each with the project as it is now
    /// (the rule of every Render press), and the call does not wait for them.
    pub fn start_or_join_render(&mut self, wait: bool, allow_missing: bool) -> Result<(Vec<u64>, bool), String> {
        if self.is_rendering()
            && let Some(ids) = self.join_render(wait, allow_missing)?
        {
            return Ok((ids, true));
        }
        self.start_new_render(wait, allow_missing).map(|ids| (ids, false))
    }

    /// Add the queued items that are not in the running render to it. `Ok(None)`: no render
    /// runs any more, so the caller starts one.
    fn join_render(&mut self, wait: bool, allow_missing: bool) -> Result<Option<Vec<u64>>, String> {
        const BUSY: &str = "a render is already in progress";
        self.poll_render();
        if self.render_ending() {
            return Ok(None);
        }
        let Some(job) = self.render_job.as_ref().filter(|j| !j.is_finished()) else { return Ok(None) };
        // A worker's render keeps the queue locked. A script waits for the render it starts:
        // joined to the user's run it would hold the window until that run ends.
        if job.remote.is_some() || self.running_for_script() {
            return Err(BUSY.into());
        }
        if wait {
            return Err(format!("{BUSY}; pass wait: false to add the queued items to it"));
        }
        // A stopped run still finishes the frames it holds: an item added now would end as
        // stopped without rendering.
        if job.shared.cancel.load(Ordering::Relaxed) {
            return Err(format!("{BUSY}: it is stopping. Press Render again when it has stopped"));
        }
        let shared = job.shared.clone();
        let exporter = self.exporter.clone().ok_or("export is not available in this build")?;
        let in_run = shared.run_outputs();
        let has = |id: u64| in_run.iter().any(|(_, modules)| modules.first().is_some_and(|(item, _)| item.id == id));
        let (mut items, mut problems) = self.queued_outputs(&exporter.formats());
        items.retain(|modules| modules.first().is_some_and(|(item, _)| !has(item.id)));
        problems.retain(|(id, _)| !has(*id));
        // Why an item cannot start at all, for the reply when nothing else joins.
        let cannot_start = first_failure(&problems);
        // A new item may not write a file that an item still in the run writes.
        let RunCheck { refused, replacing, duplicates } = self.check_run(&in_run, &items, allow_missing)?;
        if let Some(first) = duplicates.first() {
            return Err(format!("{}. Nothing was added to the running render", first.reason()));
        }
        items.retain(|modules| modules.first().is_none_or(|(it, _)| !refused.iter().any(|r| r.item == it.id)));
        let ids: Vec<u64> = items.iter().filter_map(|m| m.first().map(|(i, _)| i.id)).collect();
        if !ids.is_empty() {
            let mut q = lock(&shared.waiting);
            if q.closed {
                // The worker ended its run while the items were checked: a new run renders them.
                drop(q);
                self.render_ending();
                return Ok(None);
            }
            q.push(&self.project, !allow_missing, self.prefs.general.switches_affect_nested_comps, items);
            lock(&shared.state).items_total += ids.len();
        }
        self.record_run_items(&ids);
        self.mark_not_rendered(problems, &refused);
        if ids.is_empty() {
            return Err(match refused.as_slice() {
                [] => cannot_start.unwrap_or_else(|| format!("{BUSY}: nothing new is queued")),
                [first, ..] => refused_reply(first, refused.len(), replacing),
            });
        }
        Ok(Some(ids))
    }

    /// Check `items` before they render, after the outputs `in_run` of a running render that they
    /// would join. Outputs that would replace files the project reads are refused; without
    /// `allow_missing` so are items with footage that cannot be read.
    fn check_run(&self, in_run: &[RunOutputs], items: &[Vec<(RenderQueueItem, String)>], allow_missing: bool) -> Result<RunCheck, String> {
        let mut refused = self.check_outputs(items);
        let replacing = refused.len();
        if !allow_missing {
            let unreadable = self.unreadable_footage(items, &refused);
            refused.extend(unreadable);
        }
        let all: Vec<Vec<(RenderQueueItem, String)>> = in_run.iter().map(|(_, modules)| modules).chain(items).cloned().collect();
        // An item of the running render writes the frames of its own snapshot, not of the
        // composition as edited since.
        let snapshots: HashMap<u64, &Project> =
            in_run.iter().filter_map(|(project, modules)| modules.first().map(|(item, _)| (item.id, project.as_ref()))).collect();
        let mut duplicates = self.duplicate_outputs(&all, &refused, &snapshots)?;
        while !allow_missing && !duplicates.is_empty() {
            let conflicts = self.deferred_conflicts(items, &duplicates);
            if conflicts.is_empty() {
                break;
            }
            // The guard reports only the first overlapping writer. Each
            // pass removes at least one item and can expose another overlap.
            refused.extend(conflicts);
            duplicates = self.duplicate_outputs(&all, &refused, &snapshots)?;
        }
        Ok(RunCheck { refused, replacing, duplicates })
    }

    /// Whether the local render was closing (its worker found nothing left to render): then wait
    /// for its end and take its results, so a new run can start.
    fn render_ending(&mut self) -> bool {
        let Some(job) = self.render_job.as_mut().filter(|j| j.remote.is_none()) else { return false };
        if !lock(&job.shared.waiting).closed {
            return false;
        }
        job.wait();
        self.poll_render();
        true
    }

    /// Give the queued items that cannot render their status (`problems`, and the `refused`
    /// ones), and say which were refused.
    fn mark_not_rendered(&mut self, mut problems: Vec<(u64, RenderStatus)>, refused: &[crate::output_guard::Refused]) {
        problems.extend(refused.iter().map(|r| (r.item, RenderStatus::Failed(r.reason.clone()))));
        if !problems.is_empty() {
            self.edit_without_undo(|p| {
                for (id, st) in problems {
                    if let Some(i) = p.render_queue.iter_mut().find(|i| i.id == id) {
                        i.status = st;
                    }
                }
            });
            self.bump();
        }
        if let Some(first) = refused.first() {
            let message = if refused.len() == 1 {
                format!("Not rendered: {}", first.reason)
            } else {
                format!("{} items were not rendered; first: {}", refused.len(), first.reason)
            };
            self.events.push(Event::Toast { message, error: true });
        }
    }

    /// Start a render of every queued item (no render runs).
    fn start_new_render(&mut self, wait: bool, allow_missing: bool) -> Result<Vec<u64>, String> {
        let offload = self.offload.clone().filter(|_| !wait);
        let wait = wait || (cfg!(target_arch = "wasm32") && offload.is_none());
        if self.is_rendering() {
            return Err("a render is already in progress".into());
        }
        self.poll_render();
        let exporter = self.exporter.clone().ok_or("export is not available in this build")?;
        let formats = exporter.formats();
        let (mut items, problems) = self.queued_outputs(&formats);
        // Why an item cannot start at all, for the reply when nothing else renders.
        let cannot_start = first_failure(&problems);
        let RunCheck { refused, replacing, duplicates } = self.check_run(&[], &items, allow_missing)?;
        // Two outputs of this job on one file: the render would replace its own output, so it is
        // refused before anything is written (the items refused above take no part).
        if let Some(refusal) = crate::output_guard::duplicate_refusal(&duplicates) {
            return Err(refusal);
        }
        items.retain(|modules| modules.first().is_none_or(|(it, _)| !refused.iter().any(|r| r.item == it.id)));
        self.mark_not_rendered(problems, &refused);
        if items.is_empty() {
            return Err(match refused.as_slice() {
                [] => cannot_start.unwrap_or_else(|| "nothing is queued: add a composition (Composition ▸ Add to Render Queue) and tick Render".into()),
                [first, ..] => refused_reply(first, refused.len(), replacing),
            });
        }
        let ids: Vec<u64> = items.iter().filter_map(|m| m.first().map(|(i, _)| i.id)).collect();
        self.record_run_items(&ids);
        // Files that are handed on are taken from now: the next number is above them also while
        // this render runs ([`HandedOn`]).
        if !self.outputs_on_disk() {
            self.handed_on.waiting.extend(items.iter().flatten().map(|(item, path)| (item.id, path.clone())));
        }
        if let Some(off) = offload {
            let id = crate::offload::next_id();
            let inbox = Arc::new(crate::offload::Inbox::default());
            let modes: Vec<_> = items.iter().flatten().map(|(item, _)| item.settings.proxy_use).collect();
            let req = crate::offload::WorkerRequest {
                id,
                project: self.project.to_json(),
                files: crate::offload::files_with_proxies(&self.project, &modes),
                job: crate::offload::WorkerJob::Render { items, strict_footage: !allow_missing },
            };
            off.start(req, inbox.clone())?;
            let shared = Arc::new(JobShared::default());
            lock(&shared.state).items_total = ids.len();
            self.render_job = Some(RenderJob { shared, thread: None, remote: Some(crate::offload::RemoteRender { id, inbox, ids: ids.clone() }) });
            self.poll_render();
            return Ok(ids);
        }
        let mut work = Work {
            strict_footage: !allow_missing,
            project: self.project.clone(),
            footage: self.footage.clone(),
            expr: self.expr.clone(),
            accel: self.accel.clone(),
            exporter,
            storage: self.storage_quota.clone(),
            items,
            nested_switches: self.prefs.general.switches_affect_nested_comps,
            gpu_frames: self.prefs.memory.gpu_frames(),
            cache_budget: self.export_cache_budget(),
        };
        let shared = Arc::new(JobShared::default());
        // The limit a render starts with (also one that blocks, which nobody polls).
        shared.threads.store(self.prefs.memory.render_threads(), Ordering::Relaxed);
        // The items are in the run before this returns: a Render press right after this one
        // (before the worker thread has started) must not find them outside it and add them again.
        lock(&shared.waiting).push(&work.project, work.strict_footage, work.nested_switches, std::mem::take(&mut work.items));
        lock(&shared.state).items_total = ids.len();
        if wait {
            effectcraft_render::passes::block_on(run_work(work, &shared, &mut |_| {}));
            self.render_job = Some(RenderJob { shared, thread: None, remote: None });
        } else {
            let sh = shared.clone();
            let thread = render_thread_builder()
                .spawn(move || {
                    if let Err(error) = crate::guard::guarded("render worker", || {
                        effectcraft_render::passes::block_on(run_work(work, &sh, &mut |_| {}));
                        Ok(())
                    }) {
                        // The item that was rendering and the ones that waited (also those that
                        // joined later) fail with the worker.
                        let pending = sh.abandon();
                        let mut updates = lock(&sh.updates);
                        for id in pending {
                            if !updates.iter().any(|u| matches!(u, ItemUpdate::Finished { id: done, .. } if *done == id)) {
                                updates.push(ItemUpdate::Finished {
                                    id,
                                    status: RenderStatus::Failed(error.to_string()),
                                    seconds: 0.0,
                                    output: None,
                                    timing: None,
                                });
                            }
                        }
                        drop(updates);
                        sh.end(&mut lock(&sh.state));
                    }
                })
                .map_err(|e| e.to_string())?;
            self.render_job = Some(RenderJob { shared, thread: Some(thread), remote: None });
        }
        self.poll_render();
        Ok(ids)
    }

    /// Stop the running render (the current item becomes "User Stopped").
    pub fn stop_render(&mut self) -> bool {
        match &self.render_job {
            Some(j) if !j.is_finished() => {
                j.cancel();
                if let Some(r) = &j.remote {
                    // A worker can't be interrupted mid-frame: terminate it and stop what's left.
                    if let Some(off) = &self.offload {
                        off.cancel(r.id);
                    }
                    self.drain_remote_render();
                    let Some(j) = self.render_job.as_ref() else { return true };
                    let Some(r) = j.remote.as_ref() else { return true };
                    let finished: Vec<u64> =
                        lock(&j.shared.updates).iter().filter_map(|u| if let ItemUpdate::Finished { id, .. } = u { Some(*id) } else { None }).collect();
                    for id in &r.ids {
                        let done = finished.contains(id)
                            || self.project.render_queue.iter().any(|i| i.id == *id && matches!(i.status, RenderStatus::Done | RenderStatus::Failed(_)));
                        if !done {
                            lock(&j.shared.updates).push(ItemUpdate::Finished {
                                id: *id,
                                status: RenderStatus::UserStopped,
                                seconds: 0.0,
                                output: None,
                                timing: None,
                            });
                        }
                    }
                    lock(&j.shared.state).finished = true;
                }
                true
            }
            _ => false,
        }
    }

    /// Apply job updates to the queue items; drop the job once it finished. Returns whether
    /// anything changed. Frontends call this every frame while rendering.
    pub fn poll_render(&mut self) -> bool {
        self.drain_remote_render();
        let Some(job) = &self.render_job else { return false };
        // Settings ▸ Memory & CPU ▸ Render Threads changed while it renders: the next batch follows.
        job.shared.threads.store(self.prefs.memory.render_threads(), Ordering::Relaxed);
        // Observe completion before draining updates so a worker finishing between the two
        // reads cannot leave its final item statuses behind when this job is removed.
        let finished = job.is_finished();
        let updates = std::mem::take(&mut *lock(&job.shared.updates));
        job.shared.update_reply(&updates);
        job.shared.record_outcomes(&updates);
        let changed = !updates.is_empty();
        let mut post: Vec<(u64, String)> = vec![];
        if changed {
            for u in &updates {
                match u {
                    ItemUpdate::Started { id, .. } => self.handed_on.start(*id),
                    ItemUpdate::Finished { id, .. } => self.handed_on.finish(*id),
                }
                if let Some(item) = self.handed_on.results.get_mut(&u.id()) {
                    u.apply(item);
                }
            }
            if let Some(last) = updates.iter().rev().find_map(ItemUpdate::outcome) {
                self.last_render_item = Some(last);
            }
            // When each finished item's render started. The item itself may not say: an undo
            // during the render puts back a copy from before it, and only the start time tells a
            // later undo or redo that its copy is older than this result.
            let starts: HashMap<u64, u64> = updates
                .iter()
                .filter(|u| matches!(u, ItemUpdate::Finished { .. }))
                .filter_map(|u| Some((u.id(), self.handed_on.results.get(&u.id())?.started?)))
                .collect();
            self.edit_without_undo(|p| {
                for u in &updates {
                    let Some(i) = p.render_queue.iter_mut().find(|i| i.id == u.id()) else { continue };
                    u.apply(i);
                    if let ItemUpdate::Finished { id, .. } = u
                        && let Some(started) = starts.get(id)
                    {
                        i.started = Some(*started);
                    }
                    if let ItemUpdate::Finished { status: RenderStatus::Done, output: Some(o), .. } = u
                        && !i.post_render.is_none()
                    {
                        post.push((i.id, o.clone()));
                    }
                }
            });
            self.bump();
        }
        let mut completed = None;
        if finished && let Some(mut job) = self.render_job.take() {
            if let Some(t) = job.thread.take() {
                let _ = t.join();
            }
            let st = job.shared.snapshot();
            // Every outcome of the run, including those an earlier poll already applied.
            let outcomes = std::mem::take(&mut *lock(&job.shared.outcomes));
            let failures: Vec<&str> =
                outcomes.iter().filter_map(|(_, status)| if let RenderStatus::Failed(e) = status { Some(e.as_str()) } else { None }).collect();
            let failed = failures.len();
            let stopped = outcomes.iter().any(|(_, status)| matches!(status, RenderStatus::UserStopped));
            // The reason is otherwise only in the Status column's tooltip (#568).
            let msg = if let [only] = failures.as_slice() {
                format!("Render finished with 1 failed item(s): {only}")
            } else if let Some(first) = failures.first() {
                format!("Render finished with {failed} failed item(s), first: {first}")
            } else if stopped {
                "Render stopped".to_string()
            } else {
                format!("Rendered {} item(s) in {:.1} s", st.items_total, st.elapsed)
            };
            if self.project.render_prefs.notify {
                // Notify: the frontend plays a sound and shows a system notification.
                self.events.push(Event::Frontend { command: "renderQueue.notify".into(), params: serde_json::json!({"message": msg, "error": failed > 0}) });
            }
            self.events.push(Event::Toast { message: msg, error: failed > 0 });
            completed = Some(job.shared);
        }
        for (id, path) in post {
            if let Err(e) = self.post_render_action(id, &path) {
                self.events.push(Event::Toast { message: format!("Post-render action: {e}"), error: true });
            }
        }
        if let Some(shared) = completed
            && let Some(reply) = lock(&shared.reply).as_mut()
        {
            reply.finished = true;
        }
        changed || finished
    }

    /// Run an item's Post-Render Action: import the rendered file, and for Import & Replace
    /// Usage swap every layer that used the rendered composition to the new footage (one undo
    /// step).
    pub fn post_render_action(&mut self, id: u64, path: &str) -> Result<Option<ItemId>, String> {
        let Some(item) = self.project.render_queue.iter().find(|i| i.id == id).cloned() else { return Ok(None) };
        if item.post_render.is_none() {
            return Ok(None);
        }
        // A rendered image sequence's first file brings the sequence.
        let footage = self.probe_footage(path)?;
        if item.post_render == PostRenderAction::SetProxy {
            crate::commands::proxy_set(self, item.comp, footage).map_err(|e| e.to_string())?;
            self.toast(format!("Proxy set from {path}"));
            return Ok(None);
        }
        let name = std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| path.to_string());
        let replace = item.post_render == PostRenderAction::ImportAndReplace;
        let comp = item.comp;
        let label = if replace { "Pre-render: Import & Replace Usage" } else { "Post-Render: Import" };
        self.edit(label, None, |proj, st| {
            let fid = proj.add_item(&name, effectcraft_color::Label::Aqua, None, ItemKind::Footage(footage));
            if replace {
                let ids: Vec<ItemId> = proj.comps().map(|(i, _)| *i).filter(|i| *i != comp).collect();
                for cid in ids {
                    let uses = proj.comp(cid).is_some_and(|c| c.layers.iter().any(|l| matches!(l.source, LayerSource::Comp { item } if item == comp)));
                    if !uses {
                        continue;
                    }
                    if let Some(c) = proj.comp_mut(cid) {
                        for l in c.layers.iter_mut_where(|l| matches!(l.source, LayerSource::Comp { item } if item == comp)) {
                            l.source = LayerSource::Footage { item: fid };
                        }
                    }
                }
            }
            st.project_selection = vec![fid];
            Ok(Some(fid))
        })
        .map_err(|e| e.to_string())
    }

    /// The comp to add: `comp` param, the active comp, or the first comp selected in the Project panel.
    pub(crate) fn comp_for_queue(&self, p: &serde_json::Value) -> crate::Result<ItemId> {
        if p.get("comp").is_some() {
            return crate::commands::comp_id(self, p);
        }
        let sel = self.state.project_selection.iter().copied().find(|i| self.project.comp(*i).is_some());
        self.active_comp_id().or(sel).ok_or(crate::EngineError::NoComp)
    }
}
