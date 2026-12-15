//! Craft Link footage is named after the linked sequence, not after its `.craftlink` file: the
//! Project panel item and the layers made from it read "Fake", and the file name stays in the
//! item's path. Ordinary footage keeps its file name.

use std::path::Path;
use std::sync::Arc;

use craft_link::{App, LinkFile};
use effectcraft_project::{Footage, FootageKind, ItemId, ItemKind};
use effectcraft_time::{FrameRate, Tick};
use serde_json::json;

use crate::Session;

/// Takes every file as a short video, as the media layer takes a link file (no helper is started).
struct Probe;
impl crate::Importer for Probe {
    fn probe(&self, path: &str) -> Result<Footage, String> {
        Ok(Footage {
            path: path.into(),
            kind: FootageKind::Video,
            width: 64,
            height: 36,
            has_video: true,
            frame_rate: FrameRate::from_f64(25.0),
            duration: Tick::from_seconds_f64(2.0),
            ..Default::default()
        })
    }
}

fn session() -> Session {
    Session { importer: Some(Arc::new(Probe)), ..Default::default() }
}

/// Import `path`; the item made.
fn import(s: &mut Session, path: &Path) -> ItemId {
    let r = s.execute("file.import", json!({"paths": [path.to_string_lossy()]})).unwrap();
    ItemId(r["items"][0].as_u64().unwrap_or_else(|| panic!("nothing imported: {r}")))
}

fn item_name(s: &Session, id: ItemId) -> String {
    s.project.item(id).unwrap().name.clone()
}

#[test]
fn a_linked_sequence_and_its_layer_are_named_after_the_sequence() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("Edit.fcproj");
    let file = dir.path().join("Craft Link").join(craft_link::linkfile::file_name_for(&project, "Fake"));
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    LinkFile::new_for(App::Filmcraft, &project, &file, "1", "Fake").write(&file).unwrap();
    let file_name = file.file_name().unwrap().to_string_lossy().to_string();

    let mut s = session();
    let id = import(&mut s, &file);
    let name = item_name(&s, id);
    assert_eq!(name, "Fake", "the item shows the sequence's name, not {file_name}");
    // The file name is still there, in the item's path (what the info and File Path show).
    let ItemKind::Footage(f) = &s.project.item(id).unwrap().kind else { panic!("not footage") };
    assert!(f.path.ends_with(&file_name), "{}", f.path);

    s.execute("comp.new", json!({"name": "Holder", "width": 64, "height": 36, "frameRate": 25, "duration": 2})).unwrap();
    s.execute("layer.addItem", json!({"item": id.0})).unwrap();
    let layer = &s.active_comp().unwrap().layers[0];
    assert_eq!(layer.name, name, "the layer is named as its item");
}

#[test]
fn ordinary_footage_and_an_unreadable_link_keep_their_file_names() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = session();
    let clip = dir.path().join("clip.mov");
    std::fs::write(&clip, b"not read by the stand-in importer").unwrap();
    let id = import(&mut s, &clip);
    assert_eq!(item_name(&s, id), "clip.mov");
    // A link file that holds no link: named after the file, as any footage.
    let broken = dir.path().join("Broken.craftlink");
    std::fs::write(&broken, b"{}").unwrap();
    let id = import(&mut s, &broken);
    assert_eq!(item_name(&s, id), "Broken.craftlink");
}
