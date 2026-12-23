//! What was read from disk on its own stays through Undo, Redo, history jumps and rollbacks, and
//! only for the file it was read from.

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
        let movie = path.ends_with(".mp4");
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
