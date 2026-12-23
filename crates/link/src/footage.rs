//! A linked FilmCraft sequence as footage.
//!
//! [`open`] reads a `.craftlink` file, asks the FilmCraft helper process for the project's
//! sequences and returns a [`LinkedFootage`]: a `craft_media_source::MediaSource`, the same trait
//! the movie readers of `effectcraft-media` implement (`stream::MediaSource::Craft`). Each frame is
//! asked from the helper (`craft_link::LinkClient::frame`) and kept in a small cache; audio is asked
//! in pieces (`craft_link::LinkClient::audio`). [`probe`] is the same opening, answered as the
//! footage item the Project panel holds.
//!
//! A frame is cached under the stamp (size and modification time) of the project file it was
//! rendered from. A save in FilmCraft changes the stamp, so the next request asks the helper again
//! and the frames of the older save are dropped. The size, rate and length reported by
//! [`MediaSource::info`] are those read when the link was opened: [`LinkedFootage::is_stale`] says
//! when the project was saved since, and opening the link again reads them anew.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use craft_audio::AudioBuffer;
use craft_color::ColorInfo;
use craft_frame::VideoFrame;
use craft_link::{Alpha, App, FrameData, LinkClient, LinkError, LinkFile, Stamp, TargetInfo};
use craft_media_source::{AudioStreamInfo, FrameRequest, MediaError, MediaInfo, MediaKind, MediaSource, Result, SharedSource, VideoStreamInfo};
use effectcraft_project::{AlphaMode, Footage, FootageKind};
use effectcraft_time::FrameRate;

/// Most bytes of frames one linked sequence keeps (about 30 frames of 1920 x 1080).
pub const CACHE_BYTES: usize = 256 << 20;

/// Most audio frames asked from the helper in one request (about 5 s at 48 kHz).
const AUDIO_CHUNK: usize = 1 << 18;

/// Most bytes of audio one [`MediaSource::audio`] call returns.
const MAX_AUDIO_BYTES: usize = 256 << 20;

/// The longest side a linked sequence may have.
const MAX_SIDE: u32 = 16_384;

/// The longest a linked sequence may be, in seconds (a day).
const MAX_SECONDS: f64 = 86_400.0;

/// One frame is asked from the helper at a time (it answers one request at a time anyway): a
/// thread waiting here can still give up when its request was called off, and two threads wanting
/// the same frame ask once.
static ASKING: Mutex<()> = Mutex::new(());

/// How long after the helper did not answer (or could not be started) about a project it is not
/// asked about it again: each such try can take as long as the whole timeout.
const RETRY_PAUSE: Duration = Duration::from_secs(5);

/// The projects the helper last failed to answer about, with when and how.
static UNANSWERED: Mutex<BTreeMap<PathBuf, (Instant, LinkError)>> = Mutex::new(BTreeMap::new());

/// The projects a request was not answered about since [`take_unanswered`] last ran.
static MISSED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

thread_local! {
    /// An answer on this thread was rendered from another save than the one on disk.
    static STALE: Cell<bool> = const { Cell::new(false) };
}

/// The projects the helper did not answer about (or could not be started for) since the last
/// call: what was shown meanwhile lacks their pictures, so they are to be asked again. A refusal
/// is an answer and is not among them.
pub fn take_unanswered() -> BTreeSet<PathBuf> {
    std::mem::take(&mut *lock(&MISSED))
}

/// How long requests about `project` still fail at once with the last failure (`None`: the next
/// one asks the helper).
pub fn pause_left(project: &Path) -> Option<Duration> {
    if cfg!(target_arch = "wasm32") {
        return None;
    }
    lock(&UNANSWERED).get(project).and_then(|(when, _)| RETRY_PAUSE.checked_sub(when.elapsed()))
}

/// Note that an answer about `project` was rendered from the save of `stamp`: a helper that
/// cannot read the file just then answers from the last one it read ([`take_stale`]).
pub fn note_answer(project: &Path, stamp: Stamp) {
    if craft_link::linkfile::stamp_of(project).is_some_and(|now| now != stamp) {
        STALE.set(true);
    }
}

/// Whether an answer on this thread since the last call was older than the project on disk. What
/// is made of it must not be kept under the newer save's stamp.
pub fn take_stale() -> bool {
    STALE.replace(false)
}

/// A FilmCraft sequence shown through a link: see the module text.
pub struct LinkedFootage {
    client: Arc<LinkClient>,
    link: LinkFile,
    /// Absolute path of the FilmCraft project.
    project: PathBuf,
    /// The sequence as it was when the link was opened.
    target: TargetInfo,
    /// Stamp of the project file when the link was opened.
    opened: Stamp,
    rate: FrameRate,
    info: MediaInfo,
    cache: Mutex<FrameCache>,
}

/// Open the linked sequence the `.craftlink` file at `link_file` names, through the process's
/// shared FilmCraft helper (started here when it is not running yet).
pub fn open(link_file: &Path) -> Result<LinkedFootage> {
    let client = craft_link::client::shared(App::Filmcraft).map_err(|e| {
        if let Some(project) = crate::watch::project_of(link_file) {
            lock(&MISSED).insert(project);
        }
        media_error(e)
    })?;
    open_with(client, link_file)
}

/// [`open`] as the shared source a media pool holds.
pub fn open_shared(link_file: &Path) -> Result<SharedSource> {
    open(link_file).map(|footage| Arc::new(footage) as SharedSource)
}

/// The `.craftlink` file at `path` as the footage item a project holds (what an importer's `probe`
/// answers): [`open`], then [`LinkedFootage::footage`]. The error is a sentence for the user.
pub fn probe(path: &str) -> std::result::Result<Footage, String> {
    open(Path::new(path)).map(|linked| linked.footage(path)).map_err(|e| e.to_string())
}

/// [`open`] through a given client (tests, or a helper found another way).
pub fn open_with(client: Arc<LinkClient>, link_file: &Path) -> Result<LinkedFootage> {
    let shown = link_file.display();
    let link = LinkFile::read(link_file).map_err(link_file_error)?;
    if link.app != App::Filmcraft {
        return Err(MediaError::Unsupported(format!(
            "{shown}: this Craft Link file names a {} {}; {} shows a {} {}",
            link.app.display_name(),
            link.app.target_noun(),
            App::Effectcraft.display_name(),
            App::Filmcraft.display_name(),
            App::Filmcraft.target_noun()
        )));
    }
    // Nothing but a FilmCraft project file is handed to the helper.
    let project = link.project_path(link_file);
    let extension = App::Filmcraft.project_extension();
    let named_as_project = project.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case(extension));
    if !named_as_project {
        return Err(MediaError::Unsupported(format!("{shown}: {} is not a {} project (.{extension})", project.display(), App::Filmcraft.display_name())));
    }
    if !project.is_file() {
        return Err(MediaError::Offline(format!("{shown}: the {} project {} is missing", App::Filmcraft.display_name(), project.display())));
    }
    // A project the helper refuses is not asked about again for every frame either; a frame it
    // cannot render pauses nothing.
    let mut refused = None;
    let answer = asked(&project, || {
        client.open(&project).inspect_err(|e| {
            if matches!(e, LinkError::Remote(_)) {
                refused = Some(e.clone());
            }
        })
    });
    if let Some(e) = refused
        && !cfg!(target_arch = "wasm32")
    {
        lock(&UNANSWERED).insert(project.clone(), (Instant::now(), e));
    }
    let (opened, targets) = answer?;
    let noun = App::Filmcraft.target_noun();
    // The id first: it survives a rename. Then the name, as the helper itself accepts.
    let target = targets
        .iter()
        .find(|t| t.id == link.target)
        .or_else(|| targets.iter().find(|t| t.name == link.target))
        .cloned()
        .ok_or_else(|| MediaError::Decode(format!("{shown}: {} has no {noun} \"{}\"", project.display(), link.target)))?;
    check_target(&target).map_err(|why| MediaError::Decode(format!("{shown}: the {noun} \"{}\" cannot be linked: {why}", target.name)))?;
    let rate = rate_of(&target);
    let info = info_of(&link, &target, rate);
    Ok(LinkedFootage { client, link, project, target, opened, rate, info, cache: Mutex::new(FrameCache::new(CACHE_BYTES)) })
}

impl LinkedFootage {
    /// The link file's contents.
    pub fn link(&self) -> &LinkFile {
        &self.link
    }

    /// Absolute path of the FilmCraft project the frames come from.
    pub fn project(&self) -> &Path {
        &self.project
    }

    /// The sequence as it was when the link was opened.
    pub fn target(&self) -> &TargetInfo {
        &self.target
    }

    /// Stamp of the project file when the link was opened.
    pub fn opened_stamp(&self) -> Stamp {
        self.opened
    }

    /// Stamp of the project file the last frame or audio answer was rendered from (the one of
    /// opening until then).
    pub fn latest_stamp(&self) -> Stamp {
        lock(&self.cache).stamp.unwrap_or(self.opened)
    }

    /// Whether the project file was saved since this link was opened: frames already follow the
    /// save, but the size, rate and length of [`MediaSource::info`] are the older ones until the
    /// link is opened again.
    pub fn is_stale(&self) -> bool {
        craft_link::linkfile::stamp_of(&self.project).is_some_and(|now| now != self.opened)
    }

    /// Bytes of frames held right now.
    pub fn cached_bytes(&self) -> usize {
        lock(&self.cache).bytes
    }

    /// Drop every cached frame.
    pub fn clear_cache(&self) {
        lock(&self.cache).clear();
    }

    /// The footage item of this link: `path` is the `.craftlink` file's path as the project stores it.
    pub fn footage(&self, path: &str) -> Footage {
        let video = self.info.video.is_some();
        Footage {
            path: path.to_string(),
            kind: if video { FootageKind::Video } else { FootageKind::Audio },
            width: self.target.width,
            height: self.target.height,
            pixel_aspect: 1.0,
            frame_rate: self.rate,
            duration: self.info.duration,
            has_video: video,
            has_audio: self.info.has_audio(),
            // The frames come with straight alpha (see `picture_of`), or opaque.
            alpha: if self.target.has_alpha { AlphaMode::Straight } else { AlphaMode::Ignore },
            codec: self.info.video.as_ref().map(|v| v.codec.clone()).unwrap_or_default(),
            ..Default::default()
        }
    }

    /// Frame `frame` of the sequence, counted from 0 (one before the start or past the end is the
    /// first or the last), with its longest side at most `max_side` pixels (0: full size). Straight
    /// alpha, 8 bits a channel.
    pub fn frame(&self, frame: i64, max_side: u32) -> Result<Arc<VideoFrame>> {
        let frame = frame.clamp(0, self.target.frames.saturating_sub(1).max(0));
        if let Some(hit) = self.cached(frame, max_side) {
            return Ok(hit);
        }
        let _turn = lock(&ASKING);
        if craft_media_source::cancel::cancelled() {
            return Err(MediaError::Cancelled);
        }
        if let Some(hit) = self.cached(frame, max_side) {
            return Ok(hit);
        }
        let data = self.ask(|| self.client.frame(&self.project, &self.target.id, frame, max_side, self.target.has_alpha))?;
        // The answer's size is the helper's word: never more than was asked for, nor than a
        // sequence may be (a helper gone wrong could send a picture of 2 GiB for a thumbnail).
        let most = if max_side == 0 { MAX_SIDE } else { max_side };
        if data.width.max(data.height) > most {
            let (w, h) = (data.width, data.height);
            return Err(MediaError::Decode(format!("Craft Link: a frame of {w} x {h} came where at most {most} pixels a side were asked for")));
        }
        let stamp = data.stamp;
        note_answer(&self.project, stamp);
        let picture = Arc::new(picture_of(data)?.with_pts(self.rate.tick_of(frame)));
        lock(&self.cache).insert(FrameKey { frame, max_side, stamp }, picture.clone());
        Ok(picture)
    }

    /// The `max_side` to ask for a frame at `scale` of full size: 0 (full size) unless the scale is
    /// a real reduction.
    fn max_side_for(&self, scale: f32) -> u32 {
        max_side_at(self.target.width.max(self.target.height), scale)
    }

    /// The cached frame rendered from the project file as it is on disk right now: at the size
    /// asked for, else at full size (a larger frame may answer a smaller request).
    fn cached(&self, frame: i64, max_side: u32) -> Option<Arc<VideoFrame>> {
        let stamp = craft_link::linkfile::stamp_of(&self.project)?;
        let mut cache = lock(&self.cache);
        cache.get(&FrameKey { frame, max_side, stamp }).or_else(|| cache.get(&FrameKey { frame, max_side: 0, stamp }))
    }

    /// Ask the helper, once. Nothing is asked again here: the client itself starts a helper that
    /// died again and repeats the request (`LinkClient::request`), and the host reads the project
    /// by itself on a frame or audio request, so a new helper needs no `open` first. A second try
    /// on top of that would start two more helpers for every frame of a sequence that cannot be
    /// rendered. A helper that did not answer is left alone for a while ([`asked`]).
    fn ask<T>(&self, request: impl FnOnce() -> std::result::Result<T, LinkError>) -> Result<T> {
        asked(&self.project, request)
    }
}

impl MediaSource for LinkedFootage {
    fn info(&self) -> &MediaInfo {
        &self.info
    }

    fn video_frame(&self, req: FrameRequest) -> Result<Arc<VideoFrame>> {
        if self.info.video.is_none() {
            return Err(MediaError::NoStream("video"));
        }
        self.frame(self.rate.frame_at(req.time), self.max_side_for(req.scale))
    }

    fn audio(&self, start: i64, frames: usize, sample_rate: u32) -> Result<AudioBuffer> {
        // A sequence without sound is never asked for any.
        let Some(stream) = self.info.audio() else { return Err(MediaError::NoStream("audio")) };
        if sample_rate == 0 {
            return Err(MediaError::Decode("zero requested audio sample rate".into()));
        }
        let channels = usize::try_from(stream.channels).unwrap_or(usize::MAX).max(1);
        let bytes = frames.checked_mul(channels).and_then(|n| n.checked_mul(std::mem::size_of::<f32>()));
        if bytes.is_none_or(|bytes| bytes > MAX_AUDIO_BYTES) {
            return Err(MediaError::Decode("linked audio request exceeds the allocation limit".into()));
        }
        let mut planes: Vec<Vec<f32>> = Vec::new();
        for _ in 0..channels {
            let mut plane = Vec::new();
            plane.try_reserve_exact(frames).map_err(|e| MediaError::Io(e.to_string()))?;
            planes.push(plane);
        }
        let mut done = 0usize;
        while done < frames {
            if craft_media_source::cancel::cancelled() {
                return Err(MediaError::Cancelled);
            }
            let count = (frames - done).min(AUDIO_CHUNK);
            let at = start.saturating_add(i64::try_from(done).unwrap_or(i64::MAX));
            let asked = u32::try_from(count).unwrap_or(u32::MAX);
            let data = self.ask(|| self.client.audio(&self.project, &self.target.id, at, asked, sample_rate))?;
            if data.sample_rate != sample_rate || data.channels == 0 {
                return Err(MediaError::Decode(format!(
                    "Craft Link: asked for audio at {sample_rate} Hz, got {} channels at {} Hz",
                    data.channels, data.sample_rate
                )));
            }
            // Channels by position; one the answer lacks is silent, and so is what a short answer leaves out.
            for samples in data.samples.chunks_exact(usize::from(data.channels)).take(count) {
                for (plane, sample) in planes.iter_mut().zip(samples.iter().copied().chain(std::iter::repeat(0.0))) {
                    plane.push(if sample.is_finite() { sample } else { 0.0 });
                }
            }
            done += count;
            for plane in &mut planes {
                plane.resize(done, 0.0);
            }
            note_answer(&self.project, data.stamp);
            lock(&self.cache).saw(data.stamp);
        }
        Ok(AudioBuffer { sample_rate, channels: planes })
    }
}

/// A helper's (or its client's) link error as the media source's own error, with the link error's
/// text. An I/O error is one a media pool asks again after (and keeps no footage problem for), so
/// everything that can pass is one: a helper that died, did not answer, could not be started or
/// answered nonsense, and a project it could not read just then. Only two applications of different
/// Craft Link versions stay as they are: a decode error, shown as the reason there is no picture.
pub fn media_error(e: LinkError) -> MediaError {
    match &e {
        LinkError::Protocol(m) if m.contains("of Craft Link and this application") => MediaError::Decode(e.to_string()),
        LinkError::Io(_) | LinkError::Protocol(_) | LinkError::Remote(_) | LinkError::NotFound(_) | LinkError::Timeout => MediaError::Io(e.to_string()),
    }
}

/// Why the link file itself cannot be read: a damaged one (or one of another version) stays so.
fn link_file_error(e: LinkError) -> MediaError {
    match &e {
        LinkError::Protocol(_) => MediaError::Decode(e.to_string()),
        LinkError::Io(_) | LinkError::Remote(_) | LinkError::NotFound(_) | LinkError::Timeout => MediaError::Io(e.to_string()),
    }
}

/// Ask the helper about `project`, unless it failed to answer about it less than [`RETRY_PAUSE`]
/// ago: then that failure is the answer. Only the slow failures pause; a quick one (a frame the
/// helper cannot render) holds nobody up.
fn asked<T>(project: &Path, request: impl FnOnce() -> std::result::Result<T, LinkError>) -> Result<T> {
    // No helper is started in a web browser, and there is no clock to time a pause with.
    if cfg!(target_arch = "wasm32") {
        return request().map_err(media_error);
    }
    if let Some((when, e)) = lock(&UNANSWERED).get(project)
        && when.elapsed() < RETRY_PAUSE
    {
        return Err(media_error(e.clone()));
    }
    let answer = request();
    if answer.as_ref().is_err_and(|e| !matches!(e, LinkError::Remote(_))) {
        lock(&MISSED).insert(project.to_path_buf());
    }
    match &answer {
        Err(e @ (LinkError::Timeout | LinkError::NotFound(_))) => {
            lock(&UNANSWERED).insert(project.to_path_buf(), (Instant::now(), e.clone()));
        }
        _ => {
            lock(&UNANSWERED).remove(project);
        }
    }
    answer.map_err(media_error)
}

/// Why a sequence cannot be shown, when its numbers cannot be real: they come from another process
/// and go into buffer sizes and time arithmetic here.
fn check_target(target: &TargetInfo) -> std::result::Result<(), String> {
    let rate = target.frame_rate;
    if !(1..=MAX_SIDE).contains(&target.width) || !(1..=MAX_SIDE).contains(&target.height) {
        return Err(format!("its size is {} x {}", target.width, target.height));
    }
    if rate.num == 0 || rate.den == 0 || rate.fps() > 1000.0 {
        return Err(format!("its frame rate is {}/{}", rate.num, rate.den));
    }
    if target.frames < 1 {
        return Err("it is empty".into());
    }
    if target.frames as f64 > MAX_SECONDS * rate.fps() {
        return Err(format!("it is {} frames long (more than a day)", target.frames));
    }
    if let Some(audio) = target.audio
        && (!(8_000..=384_000).contains(&audio.sample_rate) || !(1..=8).contains(&audio.channels))
    {
        return Err(format!("its sound has {} channels at {} Hz", audio.channels, audio.sample_rate));
    }
    Ok(())
}

/// [`LinkedFootage::max_side_for`] for a sequence whose longest side is `longest` pixels.
fn max_side_at(longest: u32, scale: f32) -> u32 {
    if !scale.is_finite() || scale <= 0.0 || scale >= 1.0 || longest == 0 {
        return 0;
    }
    // The scale is a rounded f32 quotient (a third of 1920 comes as 640.00002): what is above a
    // whole pixel by that rounding alone must not ask for one pixel more than the render's size.
    let side = (f64::from(longest) * f64::from(scale) - 0.01).ceil();
    if side >= f64::from(longest) { 0 } else { (side as u32).max(1) }
}

/// The sequence's frame rate (30 where the project gives none).
fn rate_of(target: &TargetInfo) -> FrameRate {
    let rate = target.frame_rate;
    if rate.num > 0 && rate.den > 0 { FrameRate::new(i64::from(rate.num), i64::from(rate.den)) } else { FrameRate::FPS_30 }
}

fn info_of(link: &LinkFile, target: &TargetInfo, rate: FrameRate) -> MediaInfo {
    let codec = format!("{} {}", App::Filmcraft.display_name(), App::Filmcraft.target_noun());
    let video = (target.width > 0 && target.height > 0).then(|| VideoStreamInfo {
        width: target.width,
        height: target.height,
        frame_rate: rate,
        par: (1, 1),
        codec: codec.clone(),
        pixel_format: "rgba8".into(),
        color: ColorInfo::SRGB_FULL,
        has_alpha: target.has_alpha,
        bitrate: None,
        hdr: None,
        dolby_vision: None,
    });
    let audio_streams: Vec<AudioStreamInfo> = target
        .audio
        .filter(|a| a.sample_rate > 0 && a.channels > 0)
        .map(|a| AudioStreamInfo { sample_rate: a.sample_rate, channels: u32::from(a.channels), codec: codec.clone(), bits_per_sample: Some(32) })
        .into_iter()
        .collect();
    MediaInfo {
        name: if link.name.is_empty() { target.name.clone() } else { link.name.clone() },
        kind: if video.is_some() { MediaKind::Movie } else { MediaKind::AudioOnly },
        duration: rate.tick_of(target.frames.max(0)),
        video,
        audio_streams,
        container: craft_link::proto::LINK_EXTENSION.into(),
        start_timecode: None,
        file_size: None,
    }
}

/// The helper's answer as a picture: straight-alpha RGBA, 8 bits a channel.
fn picture_of(data: FrameData) -> Result<VideoFrame> {
    let FrameData { width, height, alpha, mut rgba, .. } = data;
    let expected = usize::try_from(width).ok().zip(usize::try_from(height).ok()).and_then(|(w, h)| w.checked_mul(h)).and_then(|n| n.checked_mul(4));
    if width == 0 || height == 0 || expected != Some(rgba.len()) {
        return Err(MediaError::Decode(format!("Craft Link: a frame of {width} x {height} came with {} bytes", rgba.len())));
    }
    if alpha == Alpha::Premultiplied {
        unpremultiply(&mut rgba);
    }
    VideoFrame::rgba8(width, height, rgba).map_err(|e| MediaError::Decode(e.to_string()))
}

/// Colour multiplied by alpha back to straight colour, in place.
fn unpremultiply(rgba: &mut [u8]) {
    for [r, g, b, a] in rgba.as_chunks_mut::<4>().0 {
        let alpha = u32::from(*a);
        if alpha == 0 || alpha == 255 {
            continue;
        }
        for c in [r, g, b] {
            let straight = (u32::from(*c) * 255 + alpha / 2) / alpha;
            *c = u8::try_from(straight.min(255)).unwrap_or(u8::MAX);
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct FrameKey {
    frame: i64,
    max_side: u32,
    stamp: Stamp,
}

struct Cached {
    picture: Arc<VideoFrame>,
    bytes: usize,
    /// The cache's clock when the frame was last asked for.
    used: u64,
}

/// Frames of one save of the project, least recently used out first.
struct FrameCache {
    budget: usize,
    bytes: usize,
    clock: u64,
    /// The stamp the helper answered with last: the frames held are all of this stamp.
    stamp: Option<Stamp>,
    frames: HashMap<FrameKey, Cached>,
}

impl FrameCache {
    fn new(budget: usize) -> Self {
        Self { budget, bytes: 0, clock: 0, stamp: None, frames: HashMap::new() }
    }

    fn clear(&mut self) {
        self.frames.clear();
        self.bytes = 0;
    }

    /// The helper answered from the project file of `stamp`: frames of another save go.
    fn saw(&mut self, stamp: Stamp) {
        if self.stamp != Some(stamp) {
            self.clear();
            self.stamp = Some(stamp);
        }
    }

    fn get(&mut self, key: &FrameKey) -> Option<Arc<VideoFrame>> {
        self.clock += 1;
        let clock = self.clock;
        self.frames.get_mut(key).map(|held| {
            held.used = clock;
            held.picture.clone()
        })
    }

    fn insert(&mut self, key: FrameKey, picture: Arc<VideoFrame>) {
        self.saw(key.stamp);
        let bytes = picture.byte_size();
        if let Some(old) = self.frames.remove(&key) {
            self.bytes = self.bytes.saturating_sub(old.bytes);
        }
        // A frame larger than the whole budget is not kept.
        if bytes > self.budget {
            return;
        }
        while self.bytes.saturating_add(bytes) > self.budget {
            let Some(oldest) = self.frames.iter().min_by_key(|(_, held)| held.used).map(|(k, _)| *k) else { break };
            if let Some(gone) = self.frames.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(gone.bytes);
            }
        }
        self.clock += 1;
        self.bytes = self.bytes.saturating_add(bytes);
        self.frames.insert(key, Cached { picture, bytes, used: self.clock });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(side: u32) -> Arc<VideoFrame> {
        Arc::new(VideoFrame::rgba8(side, side, vec![0; (side * side * 4) as usize]).unwrap())
    }

    fn key(frame: i64, size: u64) -> FrameKey {
        FrameKey { frame, max_side: 0, stamp: Stamp { size, mtime_ns: 1 } }
    }

    /// What can pass is asked again (an I/O error to the media pool), what cannot is not; and a
    /// helper that did not answer is not asked about that project again at once.
    #[test]
    fn a_passing_failure_is_tried_again_after_a_pause() {
        for passing in [LinkError::Timeout, LinkError::NotFound("x".into()), LinkError::Remote("x".into()), LinkError::Protocol("x".into())] {
            assert!(matches!(media_error(passing.clone()), MediaError::Io(_)), "{passing:?}");
        }
        let version = LinkError::Protocol("FilmCraft speaks version 2 of Craft Link and this application version 1".into());
        assert!(matches!(media_error(version), MediaError::Decode(_)));
        assert!(matches!(link_file_error(LinkError::Protocol("not a link file".into())), MediaError::Decode(_)));

        let project = Path::new("/nowhere/unanswered.fcproj");
        let mut calls = 0;
        for _ in 0..2 {
            let answer: Result<()> = asked(project, || {
                calls += 1;
                Err(LinkError::Timeout)
            });
            assert!(matches!(answer, Err(MediaError::Io(_))));
        }
        assert_eq!(calls, 1, "the second request did not wait for the helper again");
        assert!(asked(Path::new("/nowhere/other.fcproj"), || Ok(())).is_ok(), "another project is still asked");
    }

    /// A save in the other application (another stamp) throws the older frames away.
    #[test]
    fn frames_of_an_older_save_are_dropped() {
        let mut cache = FrameCache::new(1 << 20);
        cache.insert(key(0, 10), picture(8));
        cache.insert(key(1, 10), picture(8));
        assert!(cache.get(&key(0, 10)).is_some());
        cache.insert(key(0, 11), picture(8));
        assert!(cache.get(&key(0, 10)).is_none());
        assert!(cache.get(&key(1, 10)).is_none());
        assert!(cache.get(&key(0, 11)).is_some());
        assert_eq!(cache.bytes, picture(8).byte_size());
    }

    /// Over the budget the frame asked for longest ago goes, and the bytes held stay inside it.
    #[test]
    fn the_least_recently_used_frame_goes_first() {
        let one = picture(8).byte_size();
        let mut cache = FrameCache::new(one * 2);
        cache.insert(key(0, 10), picture(8));
        cache.insert(key(1, 10), picture(8));
        assert!(cache.get(&key(0, 10)).is_some());
        cache.insert(key(2, 10), picture(8));
        assert!(cache.get(&key(1, 10)).is_none());
        assert!(cache.get(&key(0, 10)).is_some());
        assert!(cache.get(&key(2, 10)).is_some());
        assert!(cache.bytes <= cache.budget);
        // larger than the whole budget: not kept, and nothing else is lost for it
        cache.insert(key(3, 10), picture(64));
        assert!(cache.get(&key(3, 10)).is_none());
        assert!(cache.get(&key(2, 10)).is_some());
    }

    /// A premultiplied answer becomes the straight picture the compositor expects; an answer whose
    /// bytes do not match its size is an error, not a picture.
    #[test]
    fn a_premultiplied_frame_is_made_straight() {
        let stamp = Stamp::default();
        let half = FrameData { stamp, width: 1, height: 2, alpha: Alpha::Premultiplied, rgba: vec![64, 0, 128, 128, 0, 0, 0, 0] };
        let frame = picture_of(half).unwrap();
        let px = frame.to_rgba8().unwrap();
        assert!(px[0] > 64 && px[2] > 250 && px[3] == 128, "{px:?}");
        assert_eq!(px[4..], [0u8; 4]);
        let short = FrameData { stamp, width: 2, height: 2, alpha: Alpha::Opaque, rgba: vec![0; 15] };
        assert!(picture_of(short).is_err());
    }

    /// A render at a third of the size asks for a frame of that size, not one pixel more (the
    /// scale arrives as a rounded quotient); full size and anything that is no reduction ask for all.
    #[test]
    fn a_reduced_render_asks_for_its_own_size() {
        for (longest, wanted) in [(1920u32, 640u32), (1920, 960), (3840, 1280), (1080, 360), (1000, 300)] {
            let asked = max_side_at(longest, wanted as f32 / longest as f32);
            assert_eq!(asked, wanted, "{wanted} of {longest}");
        }
        assert_eq!(max_side_at(1920, 1.0), 0);
        assert_eq!(max_side_at(1920, 2.0), 0);
        assert_eq!(max_side_at(1920, f32::NAN), 0);
        assert!(max_side_at(1920, 0.000_001) >= 1);
    }

    /// Numbers from the other process that cannot be real are refused before they size a buffer.
    #[test]
    fn a_sequence_with_impossible_numbers_is_refused() {
        let good = TargetInfo {
            id: "1".into(),
            name: "Cut".into(),
            width: 1920,
            height: 1080,
            frame_rate: craft_link::Rate { num: 30000, den: 1001 },
            frames: 300,
            has_alpha: false,
            audio: Some(craft_link::AudioInfo { sample_rate: 48_000, channels: 2 }),
        };
        assert!(check_target(&good).is_ok());
        assert!(check_target(&TargetInfo { width: 0, ..good.clone() }).is_err());
        assert!(check_target(&TargetInfo { height: u32::MAX, ..good.clone() }).is_err());
        assert!(check_target(&TargetInfo { frame_rate: craft_link::Rate { num: 25, den: 0 }, ..good.clone() }).is_err());
        assert!(check_target(&TargetInfo { frames: 0, ..good.clone() }).is_err());
        assert!(check_target(&TargetInfo { frames: i64::MAX, ..good.clone() }).is_err());
        assert!(check_target(&TargetInfo { audio: Some(craft_link::AudioInfo { sample_rate: 0, channels: 2 }), ..good.clone() }).is_err());
        assert!(check_target(&TargetInfo { audio: None, ..good }).is_ok());
    }
}
