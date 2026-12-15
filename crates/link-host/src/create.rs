//! A new project from footage: FilmCraft's "Replace With EffectCraft Composition".
//!
//! [`create`] writes a project file that holds one composition, with one footage layer for each
//! [`CreateLayer`], at the times the clips had in the FilmCraft timeline. It runs on a session
//! with no window and no settings store, through the commands `effectcraft-cli run` uses
//! (`comp.new`, `file.import`, `layer.addItem`, `layer.setSwitch`, `layer.rename`,
//! `file.saveAs`), so nothing is written but the project file: no lock file, no autosave, no
//! recent-files entry.
//!
//! Time follows the composition model: a layer has no "source in" of its own. Its `start_time`
//! is where second 0 of the footage sits in the composition, and `in_point` / `out_point` are the
//! visible span in composition time. So a clip that starts at composition frame `S`, `I` seconds
//! into its media, gets `start_time = S / fps - I`.

use std::collections::HashMap;
use std::path::Path;

use craft_link::{CreateLayer, CreateSpec, LinkError};
use effectcraft_engine::project::{ItemId, LayerId, limits};
use effectcraft_engine::time::{FrameRate, TICKS_PER_SECOND, Tick};
use effectcraft_engine::{EngineError, Session};
use serde_json::{Value, json};

/// The extension a new project must have (`App::Effectcraft.project_extension()`).
const PROJECT_EXTENSION: &str = "ecproj";

/// A start time this close to a composition frame is that frame: the seconds FilmCraft sends
/// are a float, and a layer that starts a hair before a frame would show the frame before.
const SNAP_TOLERANCE: Tick = Tick(TICKS_PER_SECOND / 100_000);

/// Write a new project at `project` (which must not exist) holding one composition made from
/// `spec`: its name, size, frame rate and length, and one footage layer per [`CreateLayer`]. A
/// higher `track` is in front. When anything fails no project file is left (the folder made for
/// it stays).
pub fn create(project: &Path, spec: &CreateSpec) -> Result<(), LinkError> {
    check_target(project)?;
    check_spec(spec)?;
    check_media(spec)?;
    let mut session = effectcraft_host::headless_session();
    build(&mut session, spec)?;
    save(&mut session, project)
}

/// Make `spec`'s composition in `session` (a new, empty project) and return its item id. The
/// session needs an importer that reads the layers' files.
pub fn build(session: &mut Session, spec: &CreateSpec) -> Result<u64, LinkError> {
    check_spec(spec)?;
    let rate = FrameRate::new(i64::from(spec.frame_rate.num), i64::from(spec.frame_rate.den));
    let name = if spec.name.trim().is_empty() { "Composition" } else { spec.name.trim() };
    let made = exec(
        session,
        "comp.new",
        json!({"name": name, "width": spec.width, "height": spec.height, "frameRate": spec.frame_rate.fps(), "duration": spec.frames as f64 / spec.frame_rate.fps()}),
    )?;
    let comp = id_of(&made, "comp", "comp.new")?;
    settle_comp(session, comp, spec, rate)?;
    // Lowest track first: each layer goes on top of the ones before it, so the highest track
    // ends in front. Clips of one track keep the order they came in.
    let mut order: Vec<&CreateLayer> = spec.layers.iter().collect();
    order.sort_by_key(|l| l.track);
    let mut items: HashMap<&str, u64> = HashMap::new();
    for layer in order {
        let known = items.get(layer.path.as_str()).copied();
        let item = match known {
            Some(item) => item,
            None => {
                let item = import(session, layer)?;
                items.insert(layer.path.as_str(), item);
                item
            }
        };
        add_layer(session, comp, item, layer, rate)?;
    }
    // The events are for a window (toasts, dialogs to open): there is none.
    session.drain_events();
    Ok(comp)
}

/// Save `session`'s project as the new file `project`. Refuses a file that exists, also one that
/// appeared since [`create`] looked.
pub fn save(session: &mut Session, project: &Path) -> Result<(), LinkError> {
    check_target(project)?;
    let path = project.to_str().ok_or_else(|| LinkError::Remote(format!("cannot create {}: the path is not Unicode text", project.display())))?;
    if let Some(folder) = project.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(folder).map_err(|e| LinkError::Io(format!("cannot create the folder {}: {e}", folder.display())))?;
    }
    // Take the name before writing: of two requests for one path, only the first gets it.
    // `file.saveAs` replaces this empty file with the whole project (a temporary file, renamed).
    match std::fs::File::options().write(true).create_new(true).open(project) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Err(exists(project)),
        Err(e) => return Err(LinkError::Io(format!("cannot create {}: {e}", project.display()))),
    }
    let saved = session.execute("file.saveAs", json!({"path": path}));
    session.drain_events();
    if let Err(e) = saved {
        // A failed save leaves the path as it was: the empty file made above. Take it away.
        if std::fs::metadata(project).is_ok_and(|m| m.len() == 0) {
            let _ = std::fs::remove_file(project);
        }
        return Err(LinkError::Remote(e.to_string()));
    }
    Ok(())
}

fn exists(project: &Path) -> LinkError {
    LinkError::Remote(format!("cannot create {}: a file with this name already exists", project.display()))
}

/// `project` can be a new project file: an absolute `.ecproj` path nothing is at yet.
fn check_target(project: &Path) -> Result<(), LinkError> {
    if !project.is_absolute() {
        return Err(LinkError::Remote(format!("cannot create {}: the path of a new project must be absolute", project.display())));
    }
    if !project.extension().is_some_and(|e| e.eq_ignore_ascii_case(PROJECT_EXTENSION)) {
        return Err(LinkError::Remote(format!("cannot create {}: an EffectCraft project file is named *.{PROJECT_EXTENSION}", project.display())));
    }
    // `symlink_metadata`: a link that points nowhere is a file with this name too.
    if std::fs::symlink_metadata(project).is_ok() {
        return Err(exists(project));
    }
    Ok(())
}

/// The most layers one request may ask for (a request is text from another process).
const MAX_LAYERS: usize = 10_000;

/// The longest side of a composition made here: the largest frame a link serves.
const MAX_SIDE: u32 = 16_384;

/// The longest composition, and the furthest from its start a layer may begin or reach: 24 hours.
/// Times past it would run into the ends of the tick range.
const MAX_SECONDS: f64 = 86_400.0;

/// The furthest into its media a layer may start, in seconds.
const MAX_SOURCE_IN: f64 = 1.0e6;

/// What `file.import` reads as a whole project (a FilmCraft one through a helper of its own),
/// never as footage.
const PROJECT_EXTENSIONS: [&str; 5] = ["ecproj", "ecprojx", "fcproj", "aep", "aepx"];

fn is_project_file(path: &str) -> bool {
    Path::new(path).extension().is_some_and(|e| PROJECT_EXTENSIONS.into_iter().any(|p| e.eq_ignore_ascii_case(p)))
}

fn bad(what: String) -> Result<(), LinkError> {
    Err(LinkError::Remote(format!("cannot make the composition: {what}")))
}

/// Every layer's media is a file that is there: said before anything is made, by the clip's name.
fn check_media(spec: &CreateSpec) -> Result<(), LinkError> {
    for layer in &spec.layers {
        if !Path::new(&layer.path).is_file() {
            return bad(format!("{}: its media was not found at {}", layer_label(layer), layer.path));
        }
    }
    Ok(())
}

/// What `spec` must hold before anything is made from it.
fn check_spec(spec: &CreateSpec) -> Result<(), LinkError> {
    if spec.layers.len() > MAX_LAYERS {
        return bad(format!("{} layers are more than the {MAX_LAYERS} one composition is made from", spec.layers.len()));
    }
    if spec.width == 0 || spec.height == 0 || spec.width.max(spec.height) > MAX_SIDE {
        return bad(format!("its size is {} x {} (a side is 1 to {MAX_SIDE} pixels)", spec.width, spec.height));
    }
    let fps = spec.frame_rate.fps();
    if spec.frame_rate.num == 0 || spec.frame_rate.den == 0 || !(limits::MIN_FPS..=limits::MAX_FPS).contains(&fps) {
        return bad(format!("its frame rate is {}/{}", spec.frame_rate.num, spec.frame_rate.den));
    }
    // 24 hours in frames; an `i64` of frames is compared as a float, which is exact enough here.
    let most = fps * MAX_SECONDS;
    if spec.frames < 1 || spec.frames as f64 > most {
        return bad(format!("its length is {} frames (1 frame to 24 hours)", spec.frames));
    }
    for layer in &spec.layers {
        check_layer(layer, most)?;
    }
    Ok(())
}

/// What one layer must hold; `most` is the most frames a length or a start may be.
fn check_layer(layer: &CreateLayer, most: f64) -> Result<(), LinkError> {
    let label = layer_label(layer);
    if layer.path.is_empty() || !Path::new(&layer.path).is_absolute() {
        return bad(format!("{label}: the path of its media must be absolute, not `{}`", layer.path));
    }
    if is_project_file(&layer.path) {
        return bad(format!("{label}: {} is a project, not footage", layer.path));
    }
    if layer.duration_frames < 1 || layer.duration_frames as f64 > most {
        return bad(format!("{label}: its length is {} frames", layer.duration_frames));
    }
    if (layer.start_frame as f64).abs() > most {
        return bad(format!("{label}: it starts at frame {} of the composition", layer.start_frame));
    }
    // Not a number is in no range.
    if !(0.0..=MAX_SOURCE_IN).contains(&layer.source_in_seconds) {
        return bad(format!("{label}: it starts {} seconds into its media", layer.source_in_seconds));
    }
    Ok(())
}

/// How a layer is named in an error: its clip name, else its file.
fn layer_label(layer: &CreateLayer) -> &str {
    if layer.name.trim().is_empty() { layer.path.as_str() } else { layer.name.as_str() }
}

/// Run a command; its error is the answer FilmCraft shows.
fn exec(session: &mut Session, id: &str, params: Value) -> Result<Value, LinkError> {
    session.execute(id, params).map_err(|e| LinkError::Remote(e.to_string()))
}

/// The id a command answered with under `key`.
fn id_of(result: &Value, key: &str, command: &str) -> Result<u64, LinkError> {
    result.get(key).and_then(Value::as_u64).ok_or_else(|| LinkError::Remote(format!("`{command}` did not answer with the id of what it made")))
}

/// `comp.new` brings a size within the limits and reads the frame rate from a float: refuse a
/// size it changed, and give the composition the exact rate and length FilmCraft asked for.
fn settle_comp(session: &mut Session, comp: u64, spec: &CreateSpec, rate: FrameRate) -> Result<(), LinkError> {
    let cid = ItemId(comp);
    let (width, height, made_rate, made_duration) = match session.project.comp(cid) {
        Some(c) => (c.width, c.height, c.frame_rate, c.duration),
        None => return Err(LinkError::Remote("`comp.new` made no composition".into())),
    };
    if (width, height) != (spec.width, spec.height) {
        return Err(LinkError::Remote(format!(
            "cannot make the composition: EffectCraft has no compositions of {} x {} (the nearest is {width} x {height})",
            spec.width, spec.height
        )));
    }
    let duration = rate.tick_of(spec.frames).max(rate.frame_duration());
    if made_rate == rate && made_duration == duration {
        return Ok(());
    }
    session
        .edit("Composition Settings", None, |project, _| {
            let c = project.comp_mut(cid).ok_or(EngineError::NoComp)?;
            c.frame_rate = rate;
            c.duration = duration;
            c.work_area = (Tick::ZERO, duration);
            Ok(())
        })
        .map_err(|e| LinkError::Remote(e.to_string()))
}

/// Import a layer's file as footage and return the item's id.
fn import(session: &mut Session, layer: &CreateLayer) -> Result<u64, LinkError> {
    let result = exec(session, "file.import", json!({"paths": [layer.path], "sequence": false}))?;
    let items: Vec<u64> = result.get("items").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_u64).collect();
    if let [item] = items.as_slice() {
        return Ok(*item);
    }
    // A file that cannot be read is in `errors` (each names the file), not an `Err`.
    let errors: Vec<&str> = result.get("errors").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
    let label = layer_label(layer);
    Err(LinkError::Remote(if !errors.is_empty() {
        format!("{label}: EffectCraft cannot import its media ({})", errors.join("; "))
    } else if items.is_empty() {
        format!("{label}: EffectCraft cannot use {} as footage", layer.path)
    } else {
        format!("{label}: {} is {} footage items, not one", layer.path, items.len())
    }))
}

/// Where a layer sits in composition time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Placement {
    /// Where second 0 of the media sits.
    start: Tick,
    in_point: Tick,
    out_point: Tick,
}

fn placement(rate: FrameRate, layer: &CreateLayer) -> Placement {
    let in_point = rate.tick_of(layer.start_frame);
    let out_point = rate.tick_of(layer.start_frame.saturating_add(layer.duration_frames.max(1))).max(in_point + rate.frame_duration());
    let start = in_point - Tick::from_seconds_f64(layer.source_in_seconds);
    // A source in point on a composition frame (the usual case: media at the sequence's rate)
    // starts the layer on a frame, as layers made in EffectCraft do. One between frames (media
    // at another rate) is kept exactly, so each frame shows the picture FilmCraft showed.
    let on_frame = rate.snap_nearest(start);
    let start = if (start - on_frame).abs() <= SNAP_TOLERANCE { on_frame } else { start };
    Placement { start, in_point, out_point }
}

/// Put footage `item` on top of the composition's layers, as `layer` says.
fn add_layer(session: &mut Session, comp: u64, item: u64, layer: &CreateLayer, rate: FrameRate) -> Result<(), LinkError> {
    let at = placement(rate, layer);
    let added = exec(session, "layer.addItem", json!({"comp": comp, "item": item, "time": at.start.seconds(), "index": 1}))?;
    let id = id_of(&added, "layer", "layer.addItem")?;
    let (cid, lid) = (ItemId(comp), LayerId(id));
    // `layer.addItem` and `layer.timing` put every time on a composition frame and clamp the
    // span to what they find; the times of a clip are set as they are.
    session
        .edit("Layer Timing", None, |project, _| {
            let made = project.comp_mut(cid).ok_or(EngineError::NoComp)?.layer_mut(lid).ok_or_else(|| EngineError::Other(format!("no layer {id}")))?;
            made.start_time = at.start;
            made.in_point = at.in_point;
            made.out_point = at.out_point;
            Ok(())
        })
        .map_err(|e| LinkError::Remote(e.to_string()))?;
    // Both switches are on in a new layer.
    for (switch, on) in [("video", layer.has_video), ("audio", layer.has_audio)] {
        if !on {
            exec(session, "layer.setSwitch", json!({"comp": comp, "layers": [id], "switch": switch, "value": false}))?;
        }
    }
    // The layer has its file's name; the clip may have been renamed in the timeline.
    let clip_name = layer.name.trim();
    let named = session.project.comp(cid).and_then(|c| c.layer(lid)).map(|l| l.name.clone());
    if !clip_name.is_empty() && named.as_deref() != Some(clip_name) {
        exec(session, "layer.rename", json!({"comp": comp, "layer": id, "name": clip_name}))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use craft_link::Rate;
    use effectcraft_engine::Importer;
    use effectcraft_engine::project::{Footage, FootageKind};

    use serde_json::json;

    use super::{CreateLayer, CreateSpec, FrameRate, ItemId, Session, Tick, build, check_target, placement, save};

    /// Every file is a ten second movie with sound.
    struct Movies;

    impl Importer for Movies {
        fn probe(&self, path: &str) -> Result<Footage, String> {
            Ok(Footage {
                path: path.to_string(),
                kind: FootageKind::Video,
                width: 1920,
                height: 1080,
                frame_rate: FrameRate::FPS_25,
                duration: Tick::from_seconds_f64(10.0),
                has_video: true,
                has_audio: true,
                ..Default::default()
            })
        }
    }

    fn session() -> Session {
        Session { importer: Some(Arc::new(Movies)), ..Default::default() }
    }

    fn clip(name: &str, start_frame: i64, source_in_seconds: f64, duration_frames: i64, track: i32) -> CreateLayer {
        let path = std::env::temp_dir().join(format!("{name}.mov")).to_string_lossy().into_owned();
        CreateLayer { path, name: name.to_string(), start_frame, source_in_seconds, duration_frames, track, has_video: true, has_audio: true }
    }

    fn spec(layers: Vec<CreateLayer>) -> CreateSpec {
        CreateSpec { name: "Intro".into(), width: 1280, height: 720, frame_rate: Rate { num: 25, den: 1 }, frames: 250, layers }
    }

    /// A folder of this test's own, removed when the test ends.
    struct Folder(PathBuf);

    impl Folder {
        fn new(test: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("craft-link-create-{test}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Folder(dir)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_clip_keeps_its_place_and_its_source_in_point() {
        let rate = FrameRate::FPS_25;
        // Two seconds into its media, on a frame: the media's second 0 sits at frame 0.
        let on_frame = placement(rate, &clip("a", 50, 2.0, 75, 1));
        assert_eq!((on_frame.start, on_frame.in_point, on_frame.out_point), (rate.tick_of(0), rate.tick_of(50), rate.tick_of(125)));
        // Between two frames: the offset is kept, not rounded to a frame.
        let between = placement(rate, &clip("b", 50, 2.01, 75, 1));
        assert_eq!(between.in_point - between.start, Tick::from_seconds_f64(2.01));
    }

    #[test]
    fn the_composition_holds_the_clips_at_their_times_with_the_higher_track_in_front() {
        let mut s = session();
        let mut silent = clip("back", 0, 0.0, 100, 1);
        silent.has_audio = false;
        let comp = build(&mut s, &spec(vec![clip("front", 50, 2.0, 75, 2), silent])).unwrap();
        let c = s.project.comp(ItemId(comp)).unwrap();
        assert_eq!((c.width, c.height, c.frame_rate, c.duration), (1280, 720, FrameRate::FPS_25, FrameRate::FPS_25.tick_of(250)));
        let layers: Vec<_> = c.layers.iter().collect();
        assert_eq!(layers.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["front", "back"]);
        let rate = c.frame_rate;
        assert_eq!((layers[0].start_time, layers[0].in_point, layers[0].out_point), (rate.tick_of(0), rate.tick_of(50), rate.tick_of(125)));
        assert_eq!((layers[1].in_point, layers[1].out_point), (rate.tick_of(0), rate.tick_of(100)));
        assert!(layers[0].switches.audio && !layers[1].switches.audio);
        assert!(layers[0].switches.video && layers[1].switches.video);
    }

    #[test]
    fn one_file_used_by_two_clips_is_one_footage_item() {
        let mut s = session();
        let before = s.project.items.len();
        build(&mut s, &spec(vec![clip("a", 0, 0.0, 50, 1), clip("a", 50, 4.0, 50, 1)])).unwrap();
        // The composition and one footage item.
        assert_eq!(s.project.items.len(), before + 2);
    }

    #[test]
    fn saving_writes_the_project_and_nothing_else() {
        let folder = Folder::new("save");
        let project = folder.0.join("Intro.ecproj");
        let mut s = session();
        build(&mut s, &spec(vec![clip("a", 0, 0.0, 50, 1)])).unwrap();
        save(&mut s, &project).unwrap();
        let names: Vec<_> = std::fs::read_dir(&folder.0).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, ["Intro.ecproj"], "no lock file, no temporary file");
        let mut again = Session::default();
        again.execute("file.open", json!({"path": project.to_str().unwrap()})).unwrap();
        assert!(again.project.items.values().any(|i| i.name == "Intro" && i.as_comp().is_some_and(|c| c.layers.len() == 1)));
    }

    #[test]
    fn a_request_outside_the_limits_is_refused_before_anything_is_made() {
        let mut wide = spec(vec![]);
        wide.width = 100_000;
        let mut endless = spec(vec![]);
        endless.frames = i64::MAX;
        let far = spec(vec![clip("a", i64::MIN, 0.0, 50, 1)]);
        let mut nested = clip("a", 0, 0.0, 50, 1);
        nested.path = std::env::temp_dir().join("other.fcproj").to_string_lossy().into_owned();
        for refused in [wide, endless, far, spec(vec![nested])] {
            let mut s = session();
            let before = s.project.items.len();
            assert!(build(&mut s, &refused).is_err());
            assert_eq!(s.project.items.len(), before);
        }
    }

    #[test]
    fn an_existing_file_is_refused_and_left_alone() {
        let folder = Folder::new("exists");
        let project = folder.0.join("Mine.ecproj");
        std::fs::write(&project, b"mine").unwrap();
        assert!(check_target(&project).is_err());
        let mut s = session();
        build(&mut s, &spec(vec![])).unwrap();
        assert!(save(&mut s, &project).is_err());
        assert_eq!(std::fs::read(&project).unwrap(), b"mine");
    }
}
