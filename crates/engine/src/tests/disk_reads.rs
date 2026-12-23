//! What was read from disk on its own stays through Undo, Redo, history jumps and rollbacks, and
//! only for the file it was read from.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use effectcraft_project::{Footage, FootageKind, ItemId, ItemKind};
use effectcraft_psd::Rect;
use effectcraft_psd::write::{WDoc, WLayer, write};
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
fn undo_past_replace_footage_gives_each_file_its_own_facts() {
    for ext in ["png", "mp4"] {
        let mut t = Scratch::new();
        let (a, b) = (format!("a.{ext}"), format!("b.{ext}"));
        let path = t.write(&a, "200 120 2");
        let id = t.import(&path);
        t.look();
        t.solid();
        t.write(&a, "200 100 3 ");
        t.look();
        let own = t.says(id);
        let other = t.write(&b, "50 50 5");
        t.s.execute("file.replaceFootage", json!({"items": [id.0], "path": other})).unwrap();
        t.look();
        t.write(&b, "60 60 7  ");
        t.look();
        assert!(t.s.undo());
        assert_eq!(t.says(id), own, "{ext}: undo of Replace Footage");
        assert!(t.s.undo());
        assert_eq!(t.says(id), own, "{ext}: and the step before it");
    }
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

#[test]
fn undo_of_interpret_footage_keeps_the_new_file_and_the_old_interpretation() {
    let mut t = Scratch::new();
    let path = t.write("a.mp4", "64 48 2");
    let id = t.import(&path);
    t.look();
    t.s.execute("file.interpretFootage", json!({"items": [id.0], "frameRate": 30})).unwrap();
    t.write("a.mp4", "128 96 4 ");
    t.look();
    assert!(t.s.undo());
    let f = t.footage(id);
    assert_eq!((f.width, f.height, f.duration), (128, 96, secs(4.0)));
    assert_eq!((f.frame_rate, f.native_rate), (FrameRate::new(24, 1), None));
}

#[test]
fn an_interpretation_is_not_carried_into_a_state_that_never_had_it() {
    let mut t = Scratch::new();
    let path = t.write("a.mp4", "64 48 2");
    let id = t.import(&path);
    t.look();
    t.solid();
    t.write("a.mp4", "64 48 4 ");
    t.look();
    t.s.execute("file.interpretFootage", json!({"items": [id.0], "frameRate": 48})).unwrap();
    t.write("a.mp4", "64 48 6  ");
    t.look();
    assert!(t.s.undo());
    assert!(t.s.undo());
    let f = t.footage(id);
    assert_eq!((f.frame_rate, f.native_rate, f.duration), (FrameRate::new(24, 1), None, secs(6.0)));
}

#[test]
fn undo_to_a_state_marked_missing_keeps_what_was_read_since() {
    let mut t = Scratch::new();
    let path = t.write("a.mp4", "64 48 2");
    let id = t.import(&path);
    t.look();
    std::fs::remove_file(&path).unwrap();
    t.s.execute("footage.check", json!({"wait": true})).unwrap();
    assert!(t.footage(id).missing, "the premise");
    t.solid();
    t.write("a.mp4", "128 96 4 ");
    t.look();
    assert!(t.s.undo());
    let f = t.footage(id);
    assert_eq!((f.width, f.height, f.duration, f.missing), (128, 96, secs(4.0), false));
}

#[test]
fn undo_keeps_the_new_place_of_a_photoshop_layer() {
    let psd = |names: &[&str]| {
        let mut d = WDoc::new(8, 8);
        d.layers = names.iter().map(|n| WLayer::solid(n, Rect::new(0, 0, 8, 8), [0.5, 0.5, 0.5, 1.0])).collect();
        write(&d)
    };
    let mut t = Scratch::new();
    let path = t.write("a.psd", psd(&["Blue", "Red"]));
    let id = ItemId(t.s.execute("file.import", json!({"paths": [path], "layer": "Red"})).unwrap()["items"][0].as_u64().unwrap());
    let index = |t: &Scratch| t.footage(id).layer.map(|l| l.index);
    assert_eq!(index(&t), Some(1), "the premise");
    t.look();
    t.solid();
    t.write("a.psd", psd(&["Green", "Blue", "Red"]));
    t.look();
    assert_eq!(index(&t), Some(2));
    assert!(t.s.undo());
    assert_eq!(index(&t), Some(2), "the picture is chosen by index");
}

#[test]
fn a_data_file_changed_while_its_item_was_gone_is_read_when_it_returns() {
    // deleted, then brought back by Undo; imported, undone, then brought back by Redo
    for redo in [false, true] {
        let mut t = Scratch::new();
        let path = t.write("a.csv", "n\n1\n");
        let id = t.import(&path);
        t.look();
        if redo {
            assert!(t.s.undo());
        } else {
            t.s.execute("project.delete", json!({"items": [id.0]})).unwrap();
        }
        t.look();
        t.write("a.csv", "n\n200\n");
        t.look();
        t.s.mark_saved();
        assert!(if redo { t.s.redo() } else { t.s.undo() });
        t.look();
        assert_eq!(t.footage(id).data.as_deref(), Some("n\n200\n"), "redo {redo}");
        assert!(t.s.is_dirty(), "redo {redo}");
    }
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

    fn data(&self, id: ItemId) -> String {
        self.footage(id).data.unwrap_or_default()
    }

    fn delete(&mut self, id: ItemId) {
        self.s.execute("project.delete", json!({"items": [id.0]})).unwrap();
    }

    fn replace(&mut self, id: ItemId, path: &str) {
        self.s.execute("file.replaceFootage", json!({"items": [id.0], "path": path})).unwrap();
    }

    fn relink(&mut self, id: ItemId, path: &str) {
        self.s.execute("footage.relink", json!({"item": id.0, "path": path})).unwrap();
    }

    fn reopen(&mut self) {
        let project = self.path("p.ecproj");
        self.s.execute("file.save", json!({"path": project})).unwrap();
        self.s.execute("file.open", json!({"path": project})).unwrap();
    }

    fn layer(&mut self, path: &str, layer: &str) -> ItemId {
        ItemId(self.s.execute("file.import", json!({"paths": [path], "layer": layer})).unwrap()["items"][0].as_u64().unwrap())
    }

    fn index(&self, id: ItemId) -> u32 {
        self.footage(id).layer.expect("layer").index
    }

    fn automatic(&mut self, setting: &str) {
        self.s.prefs.import.auto_reload_footage = setting.into();
    }
}

fn psd(names: &[&str]) -> Vec<u8> {
    let mut d = WDoc::new(8, 8);
    d.layers = names.iter().map(|n| WLayer::solid(n, Rect::new(0, 0, 8, 8), [0.5, 0.5, 0.5, 1.0])).collect();
    write(&d)
}

#[test]
fn a_file_replaced_away_and_back_is_current_in_every_older_state() {
    for ext in ["png", "mp4"] {
        let mut t = Scratch::new();
        let path = t.write(&format!("a.{ext}"), "200 120 2");
        let id = t.import(&path);
        t.look();
        t.solid();
        t.write(&format!("a.{ext}"), "200 100 3 ");
        t.look();
        let now = t.says(id);
        let other = t.write(&format!("b.{ext}"), "50 50 5");
        t.replace(id, &other);
        t.replace(id, &path);
        for _ in 0..3 {
            assert!(t.s.undo());
        }
        assert_eq!(t.says(id), now, "{ext}");
    }
}

#[test]
fn a_data_file_relinked_away_and_back_is_current_in_every_older_state() {
    let mut t = Scratch::new();
    let path = t.write("a.csv", "n\n1\n");
    let id = t.import(&path);
    t.look();
    t.solid();
    t.write("a.csv", "n\n200\n");
    t.look();
    let other = t.write("b.csv", "n\n5\n");
    t.relink(id, &other);
    t.relink(id, &path);
    for _ in 0..3 {
        assert!(t.s.undo());
    }
    assert_eq!(t.data(id), "n\n200\n");
}

#[test]
fn a_file_imported_again_under_the_same_id_is_current_in_the_first_states() {
    let mut t = Scratch::new();
    let path = t.write("a.csv", "n\n1\n");
    let before = t.s.current_state_id();
    let id = t.import(&path);
    let imported = t.s.current_state_id();
    t.solid();
    t.write("a.csv", "n\n200\n");
    t.look();
    assert!(t.s.goto_history(&before));
    assert_eq!(t.import(&path), id, "the premise: the same id");
    assert!(t.s.goto_history(&imported));
    assert_eq!(t.data(id), "n\n200\n");
}

#[test]
fn a_photoshop_layer_item_brought_back_finds_its_layer_though_another_item_read_the_file() {
    for replace in [false, true] {
        let mut t = Scratch::new();
        let path = t.write("a.psd", psd(&["Blue", "Red"]));
        let red = t.layer(&path, "Red");
        let _blue = t.layer(&path, "Blue");
        t.look();
        if replace {
            let other = t.write("o.psd", psd(&["X"]));
            t.replace(red, &other);
        } else {
            t.delete(red);
        }
        t.write("a.psd", psd(&["Green", "Blue", "Red"]));
        t.look();
        assert!(t.s.undo());
        t.look();
        assert_eq!(t.index(red), 2, "replace {replace}");
    }
}

#[test]
fn an_item_brought_back_is_read_though_another_item_of_the_file_was_read() {
    let mut t = Scratch::new();
    let path = t.write("a.csv", "n\n1\n");
    let one = t.import(&path);
    let two = t.import(&path);
    t.look();
    t.delete(one);
    t.write("a.csv", "n\n200\n");
    t.look();
    t.s.mark_saved();
    assert!(t.s.undo());
    t.look();
    assert_eq!((t.data(one), t.data(two)), ("n\n200\n".into(), "n\n200\n".into()));
    assert!(t.s.is_dirty());
}

#[test]
fn an_item_brought_back_is_read_though_its_file_was_imported_again() {
    let mut t = Scratch::new();
    let path = t.write("a.csv", "n\n1\n");
    let first = t.import(&path);
    t.look();
    t.delete(first);
    t.look();
    t.write("a.csv", "n\n200\n");
    t.import(&path);
    assert!(t.s.undo());
    assert!(t.s.undo());
    t.look();
    assert_eq!(t.data(first), "n\n200\n");
}

#[test]
fn in_an_opened_project_a_data_file_changed_while_its_item_was_gone_is_read() {
    let mut t = Scratch::new();
    let path = t.write("a.csv", "n\n1\n");
    let id = t.import(&path);
    t.reopen();
    t.look();
    t.delete(id);
    t.look();
    t.write("a.csv", "n\n200\n");
    t.look();
    assert!(t.s.undo());
    t.look();
    assert_eq!(t.data(id), "n\n200\n");
    assert!(t.s.is_dirty());
}

#[test]
fn in_an_opened_project_a_movie_changed_while_replaced_is_read() {
    let mut t = Scratch::new();
    let path = t.write("a.mp4", "64 48 2");
    let id = t.import(&path);
    t.reopen();
    t.look();
    let other = t.write("b.mp4", "50 50 9");
    t.replace(id, &other);
    t.look();
    t.write("a.mp4", "128 96 4 ");
    t.look();
    assert!(t.s.undo());
    t.look();
    assert_eq!(t.says(id), (128, 96, secs(4.0)));
}

#[test]
fn undo_while_the_photoshop_file_is_away_keeps_the_new_place_of_the_layer() {
    let mut t = Scratch::new();
    let path = t.write("a.psd", psd(&["Blue", "Red"]));
    let id = t.layer(&path, "Red");
    t.look();
    t.solid();
    t.write("a.psd", psd(&["Green", "Blue", "Red"]));
    t.look();
    let away = t.path("away.psd");
    std::fs::rename(&path, &away).unwrap();
    t.look();
    assert!(t.s.undo());
    assert_eq!(t.index(id), 2, "right after the undo");
    t.look();
    std::fs::rename(&away, &path).unwrap();
    t.look();
    assert_eq!(t.index(id), 2, "with the file back");
}

#[test]
fn an_item_brought_back_while_its_file_is_away_is_read_when_it_returns() {
    let mut t = Scratch::new();
    let path = t.write("a.csv", "n\n1\n");
    let one = t.import(&path);
    let _two = t.import(&path);
    t.look();
    t.delete(one);
    t.write("a.csv", "n\n200\n");
    t.look();
    let away = t.path("away.csv");
    std::fs::rename(&path, &away).unwrap();
    assert!(t.s.undo());
    std::fs::rename(&away, &path).unwrap();
    t.look();
    assert_eq!(t.data(one), "n\n200\n");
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
    assert_eq!(probes(), read, "undo past the read takes the values from the state it left");
}

fn link_read(t: &mut Scratch, path: &str) -> crate::footage_reload::LinkAnswer {
    let importer = t.s.importer.clone().unwrap();
    let paths = [path.to_string()];
    crate::footage_reload::link_reads(&t.s, &paths).pop().expect("a link item").read(importer.as_ref())
}

#[test]
fn a_link_item_brought_back_is_left_to_the_windows_worker() {
    let (mut t, counted) = Scratch::counted();
    let path = t.write("cut.craftlink", "64 48 2");
    let id = t.import(&path);
    t.s.link_read_queue = Some(Default::default());
    let queued = |t: &mut Scratch| std::mem::take(t.s.link_read_queue.as_mut().unwrap());
    t.solid();
    t.write("cut.craftlink", "64 48 4 ");
    let answer = link_read(&mut t, &path);
    crate::footage_reload::apply_link(&mut t.s, answer).unwrap();
    let probes = counted.0.load(Ordering::Relaxed);
    assert!(t.s.undo(), "past the read");
    assert!(queued(&mut t).contains(&path), "undo past a link read");
    assert!(t.s.redo());
    queued(&mut t);
    t.solid();
    assert!(t.s.undo());
    assert!(queued(&mut t).is_empty(), "an unrelated undo");
    t.delete(id);
    assert!(t.s.undo());
    assert!(queued(&mut t).contains(&path), "undo of a delete");
    assert_eq!(counted.0.load(Ordering::Relaxed), probes, "nothing read on this thread");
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
fn with_automatic_reload_off_an_undo_gives_old_values_until_the_next_look() {
    let mut t = Scratch::new();
    t.automatic("off");
    let path = t.write("a.mp4", "64 48 2");
    let id = t.import(&path);
    t.look();
    t.solid();
    t.write("a.mp4", "128 96 4 ");
    t.look();
    assert!(t.s.undo());
    assert_eq!(t.says(id), (64, 48, secs(2.0)), "after the undo");
    t.look();
    assert_eq!(t.says(id), (128, 96, secs(4.0)), "after the look");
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
fn a_changed_frame_of_a_sequence_whose_item_was_gone_is_forgotten_at_the_next_look() {
    let mut t = Scratch::new();
    t.automatic("all");
    let frames: Vec<String> = (1..=3).map(|n| t.write(&format!("s_000{n}.png"), "64 48 0")).collect();
    let id = ItemId(t.s.execute("file.import", json!({"paths": frames, "sequence": true})).unwrap()["items"][0].as_u64().unwrap());
    let kept = |t: &Scratch| (t.footage(id).sequence, t.footage(id).duration);
    let was = kept(&t);
    assert_eq!(was.0.len(), 3, "the premise");
    t.look();
    t.delete(id);
    t.look();
    t.write("s_0002.png", "64 48 0   ");
    assert!(t.s.undo());
    t.s.take_reloaded_paths();
    t.look();
    assert!(t.s.take_reloaded_paths().contains(&frames[1]));
    assert_eq!(kept(&t), was);
}

#[test]
fn an_undone_reload_footage_is_read_again_only_with_automatic_reload_on() {
    for (setting, width) in [("footage", 128), ("off", 64)] {
        let mut t = Scratch::new();
        t.automatic(setting);
        let path = t.write("a.mp4", "64 48 2");
        let id = t.import(&path);
        t.look();
        t.write("a.mp4", "128 96 4 ");
        t.s.execute("file.reloadFootage", json!({"items": [id.0]})).unwrap();
        t.look();
        assert!(t.s.undo());
        // with automatic reload on the next look puts the disk's values back
        if setting != "off" {
            t.look();
        }
        assert_eq!(t.says(id).0, width, "{setting}");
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
