//! The crate's integration tests, one binary: EffectCraft as the serving side of a Craft Link.
//!
//! Each test writes a small project into a temporary folder (one composition with an animated
//! solid and a text layer, built with the engine's own commands and saved as the application
//! saves it) and asks an [`EffectCraftHost`] for it, as FilmCraft does through the helper. The
//! tests assert how the answers relate to the project and to each other, not exact pixel values.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

use craft_link::framing::{read_response, write_request};
use craft_link::proto::PROTOCOL;
use craft_link::{Alpha, App, FrameData, LinkHost, Op, Reply, Request, Response, Stamp, TargetInfo};
use effectcraft_engine::Session;
use effectcraft_link_host::host::EffectCraftHost;
use effectcraft_link_host::project_cache::{FOOTAGE_CHECK_EVERY, ProjectCache};
use serde_json::json;

const COMP: &str = "Link Test";
const WIDTH: u32 = 160;
const HEIGHT: u32 = 90;
const FPS: u32 = 25;
const SECONDS: u32 = 2;
/// A frame late enough for the solid to have moved clear of where it starts.
const LATER_FRAME: i64 = 30;

/// A project file in its own temporary folder, and the session that wrote it (to save changes
/// over the file, as the EffectCraft the user has open does).
struct Fixture {
    /// Removes the folder when the test ends.
    _dir: tempfile::TempDir,
    path: PathBuf,
    session: Session,
    /// The composition's id in the project.
    comp: u64,
}

impl Fixture {
    /// A composition of `WIDTH` x `HEIGHT` on black, `SECONDS` long at `FPS`: a red box that moves
    /// from the left to the right, and a text layer. No footage, so no sound.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        // The folder's real path: the system's temporary folder is behind a symbolic link on macOS.
        let path = dir.path().canonicalize().unwrap().join("link-test.ecproj");
        let mut s = Session::new();
        let comp = s
            .execute("comp.new", json!({"name": COMP, "width": WIDTH, "height": HEIGHT, "frameRate": FPS, "duration": SECONDS, "background": [0, 0, 0]}))
            .unwrap()["comp"]
            .as_u64()
            .unwrap();
        let solid = s.execute("layer.newSolid", json!({"name": "Box", "color": "#ff0000", "width": 40, "height": 40})).unwrap()["layer"].as_u64().unwrap();
        for (time, x) in [(0.0, 30), (1.6, 130)] {
            s.execute("prop.addKey", json!({"layer": solid, "path": "transform/position", "time": time, "value": [x, 45]})).unwrap();
        }
        s.execute("layer.newText", json!({"text": "Link"})).unwrap();
        s.execute("file.saveAs", json!({"path": path})).unwrap();
        Self { _dir: dir, path, session: s, comp }
    }

    /// Save the session over the project file as an application's save does: the whole file
    /// replaced in one step, a moment later, so its modification time moves on any file system.
    fn save(&mut self) {
        std::thread::sleep(Duration::from_millis(50));
        let part = self.path.with_extension("ecproj.part");
        self.session.execute("file.saveAs", json!({"path": part})).unwrap();
        std::fs::rename(&part, &self.path).unwrap();
    }

    /// A change that shows in every pixel and in the list of compositions: a green solid over the
    /// whole frame, and a second composition. Saved over the project file.
    fn change_and_save(&mut self) {
        self.session.execute("layer.newSolid", json!({"comp": self.comp, "name": "Cover", "color": "#00ff00"})).unwrap();
        self.session.execute("comp.new", json!({"name": "Second", "width": 64, "height": 64, "frameRate": FPS, "duration": 1, "open": false})).unwrap();
        self.save();
    }

    fn project(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }
}

/// The composition called `name` among `targets`.
fn target(targets: &[TargetInfo], name: &str) -> TargetInfo {
    match targets.iter().find(|t| t.name == name) {
        Some(t) => t.clone(),
        None => panic!("no composition {name:?} among {targets:?}"),
    }
}

/// Open the fixture's project and return its test composition.
fn open(host: &mut EffectCraftHost, fx: &Fixture) -> (Stamp, TargetInfo) {
    let (stamp, targets) = host.open(&fx.path).unwrap();
    (stamp, target(&targets, COMP))
}

/// An opaque frame at full size.
fn full_frame(host: &mut EffectCraftHost, project: &Path, target: &str, frame: i64) -> FrameData {
    host.frame(project, target, frame, 0, false).unwrap()
}

fn byte_len(width: u32, height: u32) -> usize {
    width as usize * height as usize * 4
}

/// Whether every pixel has the colour of the first one.
fn one_colour(rgba: &[u8]) -> bool {
    match rgba.get(..4) {
        Some(first) => rgba.as_chunks::<4>().0.iter().all(|p| p.as_slice() == first),
        None => true,
    }
}

/// How many pixels differ between two frames of the same size.
fn pixels_differing(a: &[u8], b: &[u8]) -> usize {
    a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0).filter(|(x, y)| x != y).count()
}

/// Write a 64 x 64 PNG of one colour at `path`.
fn paint(path: &Path, colour: &str) {
    let mut s = Session::new();
    s.execute("comp.new", json!({"name": "Paint", "width": 64, "height": 64, "frameRate": FPS, "duration": 1})).unwrap();
    s.execute("layer.newSolid", json!({"color": colour})).unwrap();
    s.execute("comp.saveFrameAs", json!({"path": path})).unwrap();
}

#[test]
fn replaced_footage_shows_without_saving_the_project() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap();
    let (picture, project) = (folder.join("picture.png"), folder.join("footage.ecproj"));
    paint(&picture, "#ff0000");
    let mut s = effectcraft_host::headless_session();
    let item = s.execute("file.import", json!({"paths": [picture]})).unwrap()["items"][0].as_u64().unwrap();
    s.execute("comp.new", json!({"name": COMP, "width": 64, "height": 64, "frameRate": FPS, "duration": 1})).unwrap();
    s.execute("layer.addItem", json!({"item": item})).unwrap();
    let comp = s.active_comp_id().unwrap().0.to_string();
    s.execute("file.saveAs", json!({"path": project})).unwrap();

    let mut host = EffectCraftHost::new();
    let before = full_frame(&mut host, &project, &comp, 0);
    assert!(before.rgba[0] > before.rgba[1], "the picture is red: {:?}", &before.rgba[..4]);
    let mut cache = ProjectCache::new();
    let loaded = cache.get(&project).unwrap();
    let reloads = loaded.session.footage_reloads.load(Ordering::Relaxed);
    std::thread::sleep(FOOTAGE_CHECK_EVERY);
    loaded.refresh_footage();
    assert_eq!(loaded.session.footage_reloads.load(Ordering::Relaxed), reloads, "unchanged footage is not read again");

    // Only the picture is written; the project file stays as it is.
    paint(&picture, "#00ff00");
    std::thread::sleep(FOOTAGE_CHECK_EVERY);
    let after = full_frame(&mut host, &project, &comp, 0);
    assert!(after.rgba[1] > after.rgba[0], "the picture is green now: {:?}", &after.rgba[..4]);
    assert_eq!(after.stamp, before.stamp);
}

#[test]
fn the_host_is_effectcraft() {
    let host = EffectCraftHost::default();
    assert_eq!(host.app(), App::Effectcraft);
    assert!(!host.version().is_empty());
}

#[test]
fn open_lists_the_composition_with_its_size_and_rate() {
    let fx = Fixture::new();
    let mut host = EffectCraftHost::new();
    let (stamp, targets) = host.open(&fx.path).unwrap();
    assert_eq!(targets.len(), 1, "one composition in the project: {targets:?}");
    let t = target(&targets, COMP);
    assert_eq!(t.id, fx.comp.to_string(), "the id is the composition's id in the project file");
    assert_eq!((t.width, t.height), (WIDTH, HEIGHT));
    assert!(t.frame_rate.num > 0 && t.frame_rate.den > 0, "{:?}", t.frame_rate);
    assert!((t.frame_rate.fps() - f64::from(FPS)).abs() < 0.01, "{:?}", t.frame_rate);
    let expected = i64::from(FPS * SECONDS);
    assert!((t.frames - expected).abs() <= 1, "{} frames for {SECONDS} s at {FPS} fps", t.frames);
    assert!(t.has_alpha, "a composition can be drawn without its background");
    assert!(t.audio.is_none(), "a composition without sound lists no audio: {:?}", t.audio);
    // The stamp is the file's.
    assert_eq!(stamp.size, std::fs::metadata(&fx.path).unwrap().len());
    assert!(stamp.mtime_ns > 0);
    // Opened again without a save in between: the same stamp and the same list.
    let (again, targets_again) = host.open(&fx.path).unwrap();
    assert_eq!(again, stamp);
    assert_eq!(targets_again, targets);
}

#[test]
fn a_frame_is_rgba_of_the_composition_size_and_shows_the_layers() {
    let fx = Fixture::new();
    let mut host = EffectCraftHost::new();
    let (stamp, t) = open(&mut host, &fx);
    let f = full_frame(&mut host, &fx.path, &t.id, 0);
    assert_eq!((f.width, f.height), (t.width, t.height));
    assert_eq!(f.rgba.len(), byte_len(f.width, f.height));
    assert!(!one_colour(&f.rgba), "the box is on the background");
    assert_eq!(f.stamp, stamp, "rendered from the file that was opened");
    // Drawn over the background: every pixel opaque.
    assert!(f.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255), "an opaque frame has alpha 255 everywhere");
    assert_ne!(f.alpha, Alpha::Straight, "an opaque frame is not announced as straight alpha");
    // The same frame asked twice is the same picture.
    let again = full_frame(&mut host, &fx.path, &t.id, 0);
    assert!(again.rgba == f.rgba, "the same picture");
    assert_eq!(again.stamp, f.stamp);
}

#[test]
fn a_frame_needs_no_open_first() {
    let fx = Fixture::new();
    let mut host = EffectCraftHost::new();
    let f = full_frame(&mut host, &fx.path, &fx.comp.to_string(), 0);
    assert_eq!((f.width, f.height), (WIDTH, HEIGHT));
    assert_eq!(f.rgba.len(), byte_len(f.width, f.height));
    let (stamp, _) = open(&mut host, &fx);
    assert_eq!(f.stamp, stamp);
}

#[test]
fn max_side_halves_the_frame() {
    let fx = Fixture::new();
    let mut host = EffectCraftHost::new();
    let (_, t) = open(&mut host, &fx);
    let full = full_frame(&mut host, &fx.path, &t.id, 0);
    let max_side = t.width.max(t.height) / 2;
    let half = host.frame(&fx.path, &t.id, 0, max_side, false).unwrap();
    let longest = half.width.max(half.height);
    assert!(longest <= max_side, "{}x{} for max_side {max_side}", half.width, half.height);
    assert!(longest + 1 >= max_side, "as large as asked for, not smaller: {}x{}", half.width, half.height);
    assert!(half.width > 0 && half.height > 0);
    assert!(half.width < full.width && half.height < full.height);
    // The same shape: off by a pixel of rounding at most.
    let cross = (i64::from(half.width) * i64::from(full.height) - i64::from(half.height) * i64::from(full.width)).abs();
    assert!(cross <= i64::from(full.width.max(full.height)), "{}x{} of {}x{}", half.width, half.height, full.width, full.height);
    assert_eq!(half.rgba.len(), byte_len(half.width, half.height));
    assert!(half.rgba.len() < full.rgba.len());
    assert!(!one_colour(&half.rgba), "the smaller frame still shows the layers");
    assert_eq!(half.stamp, full.stamp);
}

#[test]
fn an_animated_layer_moves_between_frames() {
    let fx = Fixture::new();
    let mut host = EffectCraftHost::new();
    let (_, t) = open(&mut host, &fx);
    assert!(t.frames > LATER_FRAME, "{} frames", t.frames);
    let first = full_frame(&mut host, &fx.path, &t.id, 0);
    let later = full_frame(&mut host, &fx.path, &t.id, LATER_FRAME);
    assert_eq!((later.width, later.height), (first.width, first.height));
    let moved = pixels_differing(&first.rgba, &later.rgba);
    assert!(moved > 0, "frame 0 and frame {LATER_FRAME} are the same picture");
    assert!(moved < (first.width * first.height) as usize, "only the box moved, the background stayed");
    assert_eq!(later.stamp, first.stamp, "the same file, the same stamp");
}

#[test]
fn a_frame_outside_the_composition_is_its_first_or_last() {
    let fx = Fixture::new();
    let mut host = EffectCraftHost::new();
    let (_, t) = open(&mut host, &fx);
    let first = full_frame(&mut host, &fx.path, &t.id, 0);
    let last = full_frame(&mut host, &fx.path, &t.id, t.frames - 1);
    assert!(first.rgba != last.rgba, "the box has moved by the last frame");
    assert!(full_frame(&mut host, &fx.path, &t.id, -7).rgba == first.rgba, "before 0 is the first frame");
    assert!(full_frame(&mut host, &fx.path, &t.id, t.frames + 1000).rgba == last.rgba, "past the end is the last frame");
    assert!(full_frame(&mut host, &fx.path, &t.id, i64::MIN).rgba == first.rgba, "the same picture");
    assert!(full_frame(&mut host, &fx.path, &t.id, i64::MAX).rgba == last.rgba, "the same picture");
}

#[test]
fn a_transparent_frame_keeps_the_empty_part_clear() {
    let fx = Fixture::new();
    let mut host = EffectCraftHost::new();
    let (_, t) = open(&mut host, &fx);
    let clear = host.frame(&fx.path, &t.id, 0, 0, true).unwrap();
    assert_eq!((clear.width, clear.height), (t.width, t.height));
    assert_eq!(clear.rgba.len(), byte_len(clear.width, clear.height));
    assert_ne!(clear.alpha, Alpha::Opaque);
    assert!(clear.rgba.as_chunks::<4>().0.iter().any(|p| p[3] == 0), "nothing is drawn beside the box");
    assert!(clear.rgba.as_chunks::<4>().0.iter().any(|p| p[3] == 255), "the box itself is solid");
}

#[test]
fn a_saved_change_shows_in_the_next_frame_with_a_new_stamp() {
    let mut fx = Fixture::new();
    let mut host = EffectCraftHost::new();
    let (stamp, t) = open(&mut host, &fx);
    let before = full_frame(&mut host, &fx.path, &t.id, 0);
    assert_eq!(before.stamp, stamp);

    fx.change_and_save();

    // No `open` in between: the host sees the save by itself.
    let after = full_frame(&mut host, &fx.path, &t.id, 0);
    assert_ne!(after.stamp, before.stamp, "the file was saved in between");
    assert_eq!(after.stamp.size, std::fs::metadata(&fx.path).unwrap().len());
    assert!(after.stamp.mtime_ns >= before.stamp.mtime_ns, "a later save is not older");
    assert_eq!((after.width, after.height), (before.width, before.height));
    assert!(after.rgba != before.rgba, "the new layer covers the frame");
    // The list follows too, and the composition keeps its id.
    let (reopened, targets) = host.open(&fx.path).unwrap();
    assert_eq!(reopened, after.stamp);
    assert_eq!(targets.len(), 2, "{targets:?}");
    assert_eq!(target(&targets, COMP).id, t.id);
    let second = target(&targets, "Second");
    assert_ne!(second.id, t.id);
    assert_eq!((second.width, second.height), (64, 64));
    // The composition added by the save renders, at its own size.
    let f = full_frame(&mut host, &fx.path, &second.id, 0);
    assert_eq!((f.width, f.height), (second.width, second.height));
    assert_eq!(f.stamp, after.stamp);
}

#[test]
fn a_saved_change_shows_in_the_audio_reply_stamp() {
    let mut fx = Fixture::new();
    let mut host = EffectCraftHost::new();
    let (stamp, t) = open(&mut host, &fx);
    assert_eq!(host.audio(&fx.path, &t.id, 0, 480, 48_000).unwrap().stamp, stamp);
    fx.change_and_save();
    let after = host.audio(&fx.path, &t.id, 0, 480, 48_000).unwrap();
    assert_ne!(after.stamp, stamp);
    assert_eq!(after.stamp.size, std::fs::metadata(&fx.path).unwrap().len());
}

#[test]
fn a_silent_composition_gives_silence_of_the_asked_length() {
    let fx = Fixture::new();
    let mut host = EffectCraftHost::new();
    let (stamp, t) = open(&mut host, &fx);
    let sample_rate: u32 = 48_000;
    let frames: u32 = 4_800;
    // From the start, from the middle, across the end and from before the start: always as many
    // frames as asked for, and nothing to hear.
    let past_the_end = i64::from(SECONDS) * i64::from(sample_rate) - 100;
    for start in [0, 24_000, past_the_end, -1_000] {
        let a = host.audio(&fx.path, &t.id, start, frames, sample_rate).unwrap();
        assert_eq!(a.sample_rate, sample_rate);
        assert_eq!(a.frames, frames, "from sample {start}");
        assert!(a.channels >= 1);
        assert_eq!(a.samples.len(), frames as usize * usize::from(a.channels), "from sample {start}");
        assert!(a.samples.iter().all(|s| *s == 0.0), "silence from sample {start}");
        assert_eq!(a.stamp, stamp);
    }
    // Another rate, another length.
    let a = host.audio(&fx.path, &t.id, 0, 441, 44_100).unwrap();
    assert_eq!((a.sample_rate, a.frames), (44_100, 441));
    assert_eq!(a.samples.len(), 441 * usize::from(a.channels));
    // No frames asked for: an empty answer, not an error.
    let none = host.audio(&fx.path, &t.id, 0, 0, sample_rate).unwrap();
    assert_eq!(none.frames, 0);
    assert!(none.samples.is_empty());
}

#[test]
fn an_unknown_target_is_an_error_and_the_host_goes_on() {
    let fx = Fixture::new();
    let mut host = EffectCraftHost::new();
    let (stamp, t) = open(&mut host, &fx);
    for unknown in ["no such composition", "999999", "", "-1"] {
        let e = host.frame(&fx.path, unknown, 0, 0, false).err();
        assert!(e.as_ref().is_some_and(|e| !e.to_string().is_empty()), "frame of {unknown:?}: {e:?}");
        assert!(host.audio(&fx.path, unknown, 0, 480, 48_000).is_err(), "audio of {unknown:?}");
    }
    // A project that is not there is an error too, and not the end of the one that is.
    let missing = fx.path.with_file_name("missing.ecproj");
    assert!(host.open(&missing).is_err());
    assert!(host.frame(&missing, &t.id, 0, 0, false).is_err());
    host.close(&missing);
    // The host still serves the good project.
    let f = full_frame(&mut host, &fx.path, &t.id, 0);
    assert_eq!(f.rgba.len(), byte_len(t.width, t.height));
    assert_eq!(f.stamp, stamp);
    assert!(host.audio(&fx.path, &t.id, 0, 480, 48_000).is_ok());
}

#[test]
fn requests_out_of_range_are_errors_or_bounded_answers_and_the_host_goes_on() {
    let fx = Fixture::new();
    let mut host = EffectCraftHost::new();
    let (stamp, t) = open(&mut host, &fx);
    // A relative path would be read from whatever folder the helper was started in.
    let relative = Path::new("link-test.ecproj");
    assert!(host.open(relative).is_err());
    assert!(host.frame(relative, &t.id, 0, 0, false).is_err());
    assert!(host.audio(relative, &t.id, 0, 480, 48_000).is_err());
    // A sample rate nothing plays at.
    assert!(host.audio(&fx.path, &t.id, 0, 480, 0).is_err(), "audio at 0 Hz");
    // Audio from as far away as a number goes: silence of the asked length.
    for start in [i64::MIN, i64::MAX] {
        let a = host.audio(&fx.path, &t.id, start, 480, 48_000).unwrap();
        assert_eq!(a.frames, 480, "from sample {start}");
        assert_eq!(a.samples.len(), 480 * usize::from(a.channels), "from sample {start}");
        assert!(a.samples.iter().all(|s| *s == 0.0), "silence from sample {start}");
    }
    // More audio than one answer holds: fewer frames than asked for, and the samples of those frames.
    let asked = u32::MAX;
    let long = host.audio(&fx.path, &t.id, 0, asked, 8_000).unwrap();
    assert!(long.frames > 0, "the start of what was asked for");
    assert!(long.frames < asked, "{} frames", long.frames);
    assert_eq!(long.samples.len(), long.frames as usize * usize::from(long.channels));
    // The smallest frame there is, and a `max_side` larger than the composition.
    let dot = host.frame(&fx.path, &t.id, 0, 1, false).unwrap();
    assert!(dot.width >= 1 && dot.height >= 1 && dot.width.max(dot.height) <= 1, "{}x{}", dot.width, dot.height);
    assert_eq!(dot.rgba.len(), byte_len(dot.width, dot.height));
    let whole = host.frame(&fx.path, &t.id, 0, u32::MAX, false).unwrap();
    assert_eq!((whole.width, whole.height), (t.width, t.height), "never larger than the composition");
    assert_eq!(whole.rgba.len(), byte_len(whole.width, whole.height));
    // The host still serves.
    assert_eq!(full_frame(&mut host, &fx.path, &t.id, 0).stamp, stamp);
}

#[test]
fn a_file_that_is_not_a_project_is_an_error_and_the_host_goes_on() {
    let fx = Fixture::new();
    let mut host = EffectCraftHost::new();
    let broken = fx.path.with_file_name("broken.ecproj");
    std::fs::write(&broken, b"{ this is not a project").unwrap();
    assert!(host.open(&broken).is_err());
    assert!(host.frame(&broken, "1", 0, 0, false).is_err());
    let (_, t) = open(&mut host, &fx);
    assert!(!one_colour(&full_frame(&mut host, &fx.path, &t.id, 0).rgba));
}

#[test]
fn a_target_is_found_by_its_name_where_no_id_matches() {
    let fx = Fixture::new();
    let mut host = EffectCraftHost::new();
    let (_, t) = open(&mut host, &fx);
    let by_id = full_frame(&mut host, &fx.path, &t.id, LATER_FRAME);
    let by_name = full_frame(&mut host, &fx.path, COMP, LATER_FRAME);
    assert_eq!((by_name.width, by_name.height), (by_id.width, by_id.height));
    assert!(by_name.rgba == by_id.rgba, "the same picture");
}

#[test]
fn a_closed_project_opens_again() {
    let fx = Fixture::new();
    let mut host = EffectCraftHost::new();
    let (stamp, t) = open(&mut host, &fx);
    let before = full_frame(&mut host, &fx.path, &t.id, 0);
    host.close(&fx.path);
    // Closing twice, or what was never open, is not a failure.
    host.close(&fx.path);
    let (again, t_again) = open(&mut host, &fx);
    assert_eq!(again, stamp);
    assert_eq!(t_again, t);
    assert!(full_frame(&mut host, &fx.path, &t.id, 0).rgba == before.rgba, "the same picture");
}

#[test]
fn two_projects_are_served_side_by_side() {
    let (one, mut two) = (Fixture::new(), Fixture::new());
    two.change_and_save();
    let mut host = EffectCraftHost::new();
    let (_, a) = open(&mut host, &one);
    let (_, b) = open(&mut host, &two);
    let fa = full_frame(&mut host, &one.path, &a.id, 0);
    let fb = full_frame(&mut host, &two.path, &b.id, 0);
    assert!(fa.rgba != fb.rgba, "each project gives its own picture");
    assert!(full_frame(&mut host, &one.path, &a.id, 0).rgba == fa.rgba, "the first is still the first");
    host.close(&one.path);
    assert!(full_frame(&mut host, &two.path, &b.id, 0).rgba == fb.rgba, "closing one leaves the other");
}

/// Run `requests` (and `raw` lines after them) through the server loop in memory and return what
/// it wrote: `answers` responses, and the bytes after them, which must be none.
fn serve(host: &mut EffectCraftHost, requests: &[Request], raw: &[u8], answers: usize) -> Vec<(Response, Vec<u8>)> {
    let mut input = Vec::new();
    for r in requests {
        write_request(&mut input, r).unwrap();
    }
    input.extend_from_slice(raw);
    let mut output = Vec::new();
    craft_link::server::serve(host, input.as_slice(), &mut output).unwrap();
    let mut rest = output.as_slice();
    let mut out = Vec::new();
    for i in 0..answers {
        match read_response(&mut rest) {
            Ok(a) => out.push(a),
            Err(e) => panic!("answer {i} of {answers}: {e}"),
        }
    }
    assert!(rest.is_empty(), "{} bytes after the last answer", rest.len());
    out
}

/// One answer of the server loop: the response line and the payload after it.
type Answer = (Response, Vec<u8>);

/// `hello` answered by EffectCraft, in this protocol.
fn check_hello((response, payload): &Answer) {
    match &response.reply {
        Reply::Hello { protocol, app, version } => {
            assert_eq!(*protocol, PROTOCOL);
            assert_eq!(*app, App::Effectcraft);
            assert!(!version.is_empty());
        }
        other => panic!("hello was answered with {other:?}"),
    }
    assert!(payload.is_empty(), "a hello reply has no payload");
}

/// A served frame at full size: the picture the host gives when asked directly.
fn check_full_frame((response, payload): &Answer, direct: &FrameData, t: &TargetInfo, stamp: Stamp) {
    match &response.reply {
        Reply::Frame { stamp: s, width, height, alpha } => {
            assert_eq!((*width, *height), (t.width, t.height));
            assert_eq!(*s, stamp);
            assert_eq!(*alpha, direct.alpha);
            assert_eq!(payload.len(), byte_len(*width, *height));
            assert!(!one_colour(payload));
            assert!(*payload == direct.rgba, "the same picture");
        }
        other => panic!("frame was answered with {other:?}"),
    }
}

/// A request that failed: an error with words and no payload.
fn check_error((response, payload): &Answer, what: &str) {
    match &response.reply {
        Reply::Error { message } => assert!(!message.is_empty(), "{what}"),
        other => panic!("{what} was answered with {other:?}"),
    }
    assert!(payload.is_empty(), "{what}: an error has no payload");
}

/// A served frame asked for with `max_side`: smaller than the composition, with its own bytes.
fn check_small_frame((response, payload): &Answer, t: &TargetInfo) {
    match &response.reply {
        Reply::Frame { width, height, .. } => {
            assert!(*width < t.width && *height < t.height, "{width}x{height}");
            assert_eq!(payload.len(), byte_len(*width, *height));
        }
        other => panic!("the small frame was answered with {other:?}"),
    }
}

/// Served audio of the silent composition: `frames` frames of 0.0, as 32-bit floats.
fn check_silence((response, payload): &Answer, stamp: Stamp, sample_rate: u32, frames: u32) {
    match &response.reply {
        Reply::Audio { stamp: s, sample_rate: rate, channels, frames: n } => {
            assert_eq!((*rate, *n), (sample_rate, frames));
            assert_eq!(*s, stamp);
            assert_eq!(payload.len(), *n as usize * usize::from(*channels) * 4);
            let silent = payload.as_chunks::<4>().0.iter().all(|b| f32::from_le_bytes(*b) == 0.0);
            assert!(silent, "a composition without sound is silence");
        }
        other => panic!("audio was answered with {other:?}"),
    }
}

/// `open` answered from the same file, with the composition as it was listed before.
fn check_opened((response, payload): &Answer, stamp: Stamp, t: &TargetInfo) {
    match &response.reply {
        Reply::Opened { stamp: s, targets } => {
            assert_eq!(*s, stamp);
            assert_eq!(target(targets, COMP), *t);
        }
        other => panic!("open was answered with {other:?}"),
    }
    assert!(payload.is_empty(), "an open reply has no payload");
}

#[test]
fn the_same_over_the_served_protocol() {
    let fx = Fixture::new();
    let project = fx.project();
    let mut host = EffectCraftHost::new();

    // First conversation: who are you, what is in the project. It ends with the input, no `quit`.
    let first = serve(&mut host, &[Request { id: 1, op: Op::Hello }, Request { id: 2, op: Op::Open { project: project.clone() } }], b"", 2);
    assert_eq!(first[0].0.id, 1);
    check_hello(&first[0]);
    assert_eq!(first[1].0.id, 2);
    assert!(first[1].1.is_empty(), "an open reply has no payload");
    let (stamp, t) = match &first[1].0.reply {
        Reply::Opened { stamp, targets } => (*stamp, target(targets, COMP)),
        other => panic!("open was answered with {other:?}"),
    };
    assert_eq!((t.width, t.height), (WIDTH, HEIGHT));

    // Second conversation, the same host: frames, a request that fails, a line that is no
    // request, audio, close, quit, and one request after quit that nobody answers.
    let frame = |id: u64, target: &str, frame: i64, max_side: u32| Request {
        id,
        op: Op::Frame { project: project.clone(), target: target.to_string(), frame, max_side, transparent: false },
    };
    let (audio_frames, sample_rate): (u32, u32) = (1_000, 48_000);
    let before_the_bad_line = [frame(10, &t.id, 0, 0), frame(11, "no such composition", 0, 0), frame(12, &t.id, LATER_FRAME, t.width.max(t.height) / 2)];
    let after_the_bad_line = [
        Request { id: 13, op: Op::Audio { project: project.clone(), target: t.id.clone(), start: 0, frames: audio_frames, sample_rate } },
        Request { id: 14, op: Op::Close { project: project.clone() } },
        Request { id: 15, op: Op::Open { project: project.clone() } },
        Request { id: 16, op: Op::Quit },
        Request { id: 17, op: Op::Hello },
    ];
    let mut tail = b"this line is not a request\n".to_vec();
    for r in &after_the_bad_line {
        write_request(&mut tail, r).unwrap();
    }
    let answers = serve(&mut host, &before_the_bad_line, &tail, 8);
    let ids: Vec<u64> = answers.iter().map(|(r, _)| r.id).collect();
    assert_eq!(ids, [10, 11, 12, 0, 13, 14, 15, 16], "every request answered in order, the bad line as id 0, nothing after quit");
    for (r, payload) in &answers {
        assert_eq!(r.bytes, payload.len() as u64, "answer {}", r.id);
    }

    // The frame is the one the host gives when asked directly.
    let direct = full_frame(&mut host, &fx.path, &t.id, 0);
    check_full_frame(&answers[0], &direct, &t, stamp);
    // The loop went on after the unknown composition and after the line that is not a request.
    check_error(&answers[1], "an unknown composition");
    check_small_frame(&answers[2], &t);
    check_error(&answers[3], "a line that is not a request");
    check_silence(&answers[4], stamp, sample_rate, audio_frames);
    assert!(matches!(answers[5].0.reply, Reply::Closed), "{:?}", answers[5].0.reply);
    check_opened(&answers[6], stamp, &t);
    assert!(matches!(answers[7].0.reply, Reply::Bye), "{:?}", answers[7].0.reply);
}

#[test]
fn a_saved_change_shows_over_the_served_protocol() {
    let mut fx = Fixture::new();
    let project = fx.project();
    let target_id = fx.comp.to_string();
    let frame = |id: u64| Request { id, op: Op::Frame { project: project.clone(), target: target_id.clone(), frame: 0, max_side: 0, transparent: false } };
    let mut host = EffectCraftHost::new();
    let before = serve(&mut host, &[frame(1)], b"", 1);
    fx.change_and_save();
    let after = serve(&mut host, &[frame(2)], b"", 1);
    match (&before[0].0.reply, &after[0].0.reply) {
        (Reply::Frame { stamp: old, width: w0, height: h0, .. }, Reply::Frame { stamp: new, width: w1, height: h1, .. }) => {
            assert_ne!(old, new, "the save is in the stamp");
            assert_eq!((w0, h0), (w1, h1));
        }
        other => panic!("frames were answered with {other:?}"),
    }
    assert_eq!(before[0].1.len(), after[0].1.len());
    assert!(before[0].1 != after[0].1, "the save is in the picture");
}
