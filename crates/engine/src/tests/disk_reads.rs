//! Reads from disk that are no undo step: what an edit picked stays, a file is read once for each
//! version, and nothing is saved for it.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use effectcraft_project::{Footage, FootageKind, ItemId, ItemKind};
use effectcraft_time::{FrameRate, Tick};
use serde_json::json;

use crate::Session;

/// A movie or picture as its file says in words: `width height seconds`.
struct Files;

impl crate::Importer for Files {
    fn probe(&self, path: &str) -> Result<Footage, String> {
        if path.ends_with(".csv") {
            return Err(format!("unsupported: {path}"));
        }
        if path.ends_with(".psd") {
            return Ok(Footage { path: path.into(), width: 8, height: 8, has_video: true, codec: "PSD".into(), ..Default::default() });
        }
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let mut n = text.split_whitespace().filter_map(|w| w.parse::<u32>().ok());
        let (Some(width), Some(height), Some(seconds)) = (n.next(), n.next(), n.next()) else { return Err("not media".into()) };
        let movie = path.ends_with(".mp4") || path.ends_with(".craftlink");
        Ok(Footage {
            path: path.into(),
            kind: if movie { FootageKind::Video } else { FootageKind::Still },
            width,
            height,
            has_video: true,
            frame_rate: FrameRate::new(24, 1),
            duration: if movie { Tick::from_seconds_f64(f64::from(seconds)) } else { Tick::default() },
            ..Default::default()
        })
    }
}

struct Scratch {
    dir: tempfile::TempDir,
    s: Session,
}

impl Scratch {
    fn new() -> Self {
        let mut s = Session { importer: Some(std::sync::Arc::new(Files)), ..Default::default() };
        s.execute("comp.new", json!({"width": 64, "height": 64, "duration": 1})).unwrap();
        Scratch { dir: tempfile::tempdir().unwrap(), s }
    }

    fn path(&self, name: &str) -> String {
        self.dir.path().join(name).to_string_lossy().to_string()
    }

    /// Write a file; each text used for one file has its own length or moment, so its stamp moves.
    fn write(&self, name: &str, text: impl AsRef<[u8]>) -> String {
        let path = self.path(name);
        std::fs::write(&path, text).unwrap();
        path
    }

    fn import(&mut self, path: &str) -> ItemId {
        ItemId(self.s.execute("file.import", json!({"paths": [path]})).unwrap()["items"][0].as_u64().unwrap())
    }

    fn look(&mut self) {
        self.s.execute("footage.reloadChanged", json!({})).unwrap();
    }

    fn footage(&self, id: ItemId) -> Footage {
        match self.s.project.item(id).map(|i| &i.kind) {
            Some(ItemKind::Footage(f)) => f.clone(),
            _ => panic!("footage"),
        }
    }

    fn says(&self, id: ItemId) -> (u32, u32, Tick) {
        let f = self.footage(id);
        (f.width, f.height, f.duration)
    }

    fn solid(&mut self) {
        self.s.execute("layer.newSolid", json!({})).unwrap();
    }
}

fn secs(s: f64) -> Tick {
    Tick::from_seconds_f64(s)
}

#[test]
fn an_earlier_read_does_not_overwrite_a_file_imported_or_picked_since() {
    // an undone import gives its id to the next one
    let mut t = Scratch::new();
    let path = t.write("a.csv", "n\n111\n");
    let first = t.import(&path);
    t.look();
    t.write("a.csv", "n\n77777\n");
    t.look();
    assert!(t.s.undo());
    t.write("a.csv", "n\n111\n");
    assert_eq!(t.import(&path), first, "the premise: the same id");
    t.solid();
    assert!(t.s.undo());
    assert_eq!(t.footage(first).data.as_deref(), Some("n\n111\n"), "imported again");

    // replaced away and back
    let mut t = Scratch::new();
    let path = t.write("a.mp4", "64 48 2");
    let id = t.import(&path);
    let imported = t.s.current_state_id();
    t.solid();
    t.look();
    t.write("a.mp4", "64 48 4 ");
    t.look();
    let other = t.write("b.mp4", "64 48 9");
    t.s.execute("file.replaceFootage", json!({"items": [id.0], "path": other})).unwrap();
    t.write("a.mp4", "64 48 2  ");
    t.s.execute("file.replaceFootage", json!({"items": [id.0], "path": path})).unwrap();
    t.solid();
    assert!(t.s.undo());
    assert_eq!(t.says(id).2, secs(2.0), "replaced back");
    assert!(t.s.goto_history(&imported));
    assert_eq!(t.says(id).2, secs(2.0), "a state from before the first read");
}

/// [`Files`], counting what it is asked to read.
#[derive(Default)]
struct Counted(AtomicUsize);

impl crate::Importer for Counted {
    fn probe(&self, path: &str) -> Result<Footage, String> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Files.probe(path)
    }
}

impl Scratch {
    fn counted() -> (Self, Arc<Counted>) {
        let mut t = Scratch::new();
        let counted = Arc::new(Counted::default());
        t.s.importer = Some(counted.clone());
        (t, counted)
    }

    fn reopen(&mut self) {
        let project = self.path("p.ecproj");
        self.s.execute("file.save", json!({"path": project})).unwrap();
        self.s.execute("file.open", json!({"path": project})).unwrap();
    }
}

#[test]
fn a_thousand_items_are_not_read_for_an_undo_or_a_look_after_opening() {
    let (mut t, counted) = Scratch::counted();
    let paths: Vec<String> = (0..1000).map(|i| t.write(&format!("f{i}.png"), "64 48 0")).collect();
    t.s.execute("file.import", json!({"paths": paths})).unwrap();
    let probes = || counted.0.load(Ordering::Relaxed);
    t.look();
    t.solid();
    let before = probes();
    assert!(t.s.undo());
    assert!(t.s.redo());
    assert_eq!(probes(), before, "undo and redo of an unrelated step");
    t.reopen();
    t.look();
    assert_eq!(probes(), before, "a project that opened is not read");
    t.solid();
    for i in 0..1000 {
        t.write(&format!("f{i}.png"), "128 96 0 ");
    }
    t.look();
    let read = probes();
    assert!(read >= before + 1000, "the premise: all were read");
    assert!(t.s.undo());
    assert_eq!(probes(), read, "undo past the read reads nothing");
}

fn link_read(t: &mut Scratch, path: &str) -> crate::footage_reload::LinkAnswer {
    let importer = t.s.importer.clone().unwrap();
    let paths = [path.to_string()];
    crate::footage_reload::link_reads(&t.s, &paths).pop().expect("a link item").read(importer.as_ref())
}

#[test]
fn a_link_answer_that_arrives_after_an_undo_goes_to_the_restored_item() {
    let mut t = Scratch::new();
    let path = t.write("cut.craftlink", "64 48 2");
    let id = t.import(&path);
    t.solid();
    t.write("cut.craftlink", "64 48 4 ");
    let answer = link_read(&mut t, &path);
    assert!(t.s.undo());
    crate::footage_reload::apply_link(&mut t.s, answer).unwrap();
    assert_eq!(t.says(id).2, secs(4.0));
}

#[test]
fn a_file_that_cannot_be_read_is_tried_once_for_each_version() {
    let (mut t, counted) = Scratch::counted();
    let path = t.write("a.mp4", "64 48 2");
    let id = t.import(&path);
    t.look();
    t.solid();
    t.write("a.mp4", "not media");
    let probes = counted.0.load(Ordering::Relaxed);
    t.s.drain_events();
    t.look();
    assert_eq!(counted.0.load(Ordering::Relaxed), probes + 1, "the premise");
    t.s.drain_events();
    t.look();
    assert!(t.s.undo());
    t.look();
    assert!(t.s.redo());
    t.look();
    assert_eq!(counted.0.load(Ordering::Relaxed), probes + 1, "one read of that version");
    let events = t.s.drain_events();
    assert!(!events.iter().any(|e| matches!(e, crate::Event::PurgeCaches | crate::Event::Toast { .. })), "{events:?}");
    t.write("a.mp4", "128 96 4 ");
    t.look();
    assert_eq!(t.says(id), (128, 96, secs(4.0)), "the next version is read");
}

#[test]
fn a_file_touched_with_the_same_content_leaves_the_project_saved_and_is_read_once() {
    let (mut t, counted) = Scratch::counted();
    let path = t.write("a.mp4", "64 48 2");
    t.import(&path);
    t.look();
    let touch = |t: &Scratch, secs: u64| {
        let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs);
        std::fs::File::options().write(true).open(t.path("a.mp4")).unwrap().set_modified(time).unwrap();
    };
    for batch in [false, true] {
        t.s.mark_saved();
        touch(&t, if batch { 2000 } else { 1000 });
        let probes = counted.0.load(Ordering::Relaxed);
        if batch {
            let steps = json!({"atomic": true, "steps": [{"command": "footage.reloadChanged"}, {"command": "no.such.command"}]});
            assert!(t.s.execute("engine.batch", steps).is_err());
        } else {
            t.look();
        }
        assert!(!t.s.is_dirty(), "batch {batch}");
        t.look();
        assert_eq!(counted.0.load(Ordering::Relaxed), probes + 1, "batch {batch}: read once");
        t.solid();
        assert!(t.s.undo());
        assert!(!t.s.is_dirty(), "batch {batch}: edit and undo");
    }
}

#[test]
fn the_stamps_are_not_saved_and_are_no_part_of_the_footage() {
    let mut t = Scratch::new();
    let path = t.write("a.mp4", "64 48 2");
    let id = t.import(&path);
    t.look();
    let before = format!("{:?}", t.footage(id));
    let project = t.s.project.clone();
    t.write("a.mp4", "64 48 2 ");
    t.look();
    assert_eq!(format!("{:?}", t.footage(id)), before);
    assert!(project.same_content(&t.s.project));
    let saved = t.s.project.to_file_json().unwrap();
    assert!(!saved.contains("file_reads") && !saved.contains("fileReads") && !saved.contains("refused"));
}
