use crate::Session;
use effectcraft_render::three_d::View3D;
use serde_json::json;

fn session(w: u32, h: u32) -> Session {
    let mut s = Session::default();
    s.execute("comp.new", json!({"name": "C", "width": w, "height": h, "duration": 2})).unwrap();
    s.execute("view.layout", json!({"views": 4})).unwrap();
    s
}
fn vs(s: &Session) -> effectcraft_render::three_d::Views3D {
    s.state.views3d.get(&s.active_comp_id().unwrap()).cloned().unwrap_or_default()
}

#[test]
fn lock_toggles_per_view_and_active_camera_starts_locked() {
    let mut s = session(640, 360);
    assert_eq!(
        s.execute("view.lock", json!({})).unwrap()["locked"],
        json!(true),
        "toggling the active pane (Active Camera, unlocked like every view) locks it"
    );
    assert_eq!(s.execute("view.lock", json!({"position": 0, "value": true})).unwrap()["view"], json!("top"));
    assert!(vs(&s).is_locked(View3D::Top));
    s.execute("view.setPaneView", json!({"position": 1, "view": "top"})).unwrap();
    assert!(vs(&s).is_locked(vs(&s).view_at(1)), "the lock belongs to the view");
    let top0 = vs(&s).cam(View3D::Top, 640.0, 360.0);
    s.execute("camera.pan", json!({"dx": 20.0, "dy": 0.0, "position": 0})).unwrap();
    assert_ne!(vs(&s).cam(View3D::Top, 640.0, 360.0), top0, "scripts and menus still move a locked view (the lock is a viewer-input check)");
}

#[test]
fn save_apply_update_rename_delete_a_preset() {
    let mut s = session(1920, 1080);
    s.execute("camera.orbit", json!({"yaw": 30.0, "position": 1})).unwrap();
    let id = s.execute("view.savePreset", json!({"name": " Hero ", "position": 1})).unwrap()["id"].as_u64().unwrap() as u32;
    assert_eq!(id, 1);
    assert_eq!(vs(&s).view_at(1), View3D::Preset(1));
    assert!(s.execute("view.savePreset", json!({"name": "Hero", "position": 1})).is_err());
    assert!(s.execute("view.savePreset", json!({"name": "  "})).is_err());
    assert_eq!(s.execute("view.presets", json!({})).unwrap(), json!([{"id": 1, "name": "Hero"}]));
    s.execute("camera.orbit", json!({"yaw": 10.0, "position": 1})).unwrap();
    assert!(vs(&s).is_changed(View3D::Preset(1)));
    s.execute("view.applyPreset", json!({"id": 1, "position": 1})).unwrap();
    assert!(!vs(&s).is_changed(View3D::Preset(1)), "picking a preset goes back to its saved angle");
    s.execute("camera.orbit", json!({"yaw": 10.0, "position": 1})).unwrap();
    s.execute("view.updatePreset", json!({"position": 1})).unwrap();
    assert!(!vs(&s).is_changed(View3D::Preset(1)));
    s.execute("view.renamePreset", json!({"id": 1, "name": "Hero 2"})).unwrap();
    assert_eq!(s.execute("view.presets", json!({})).unwrap(), json!([{"id": 1, "name": "Hero 2"}]));
    s.execute("view.deletePreset", json!({"id": 1})).unwrap();
    assert_eq!(vs(&s).view_at(1), View3D::Default);
    assert!(s.execute("view.applyPreset", json!({"id": 1})).is_err());
}

/// Saving a pane's view as a preset shows the preset in that pane only when the pane showed a
/// Custom view (the "Save as Preset…" flow) or that preset itself (replaced): saved from the Active
/// Camera, a flat view or a Custom View 1-3 the pane keeps its view, so an Active Camera pane keeps
/// following the camera.
#[test]
fn saving_a_preset_switches_the_pane_only_from_a_custom_view_or_the_preset_itself() {
    let mut s = session(640, 360);
    s.execute("layer.newCamera", json!({"position": [100.0, 50.0, -600.0], "poi": [320.0, 180.0, 0.0]})).unwrap();
    assert_eq!(vs(&s).view_at(3), View3D::ActiveCamera);
    s.execute("view.savePreset", json!({"name": "Cam", "position": 3})).unwrap();
    assert_eq!(vs(&s).view_at(3), View3D::ActiveCamera, "the Active Camera pane keeps following the camera");
    s.execute("view.savePreset", json!({"name": "Flat", "position": 0})).unwrap();
    assert_eq!(vs(&s).view_at(0), View3D::Top);
    s.execute("view.setPaneView", json!({"position": 2, "view": "custom2"})).unwrap();
    s.execute("view.savePreset", json!({"name": "C2", "position": 2})).unwrap();
    assert_eq!(vs(&s).view_at(2), View3D::Custom2);
    s.execute("camera.orbit", json!({"yaw": 20.0, "position": 1})).unwrap();
    assert_eq!(vs(&s).view_at(1), View3D::Scratch(1));
    let hero = s.execute("view.savePreset", json!({"name": "Hero", "position": 1})).unwrap()["id"].as_u64().unwrap() as u32;
    assert_eq!(vs(&s).view_at(1), View3D::Preset(hero), "the pane's Custom view became the preset");
    s.execute("camera.orbit", json!({"yaw": 10.0, "position": 1})).unwrap();
    assert!(vs(&s).is_changed(View3D::Preset(hero)));
    s.execute("view.savePreset", json!({"name": "Hero", "position": 1, "replace": true})).unwrap();
    assert_eq!(vs(&s).view_at(1), View3D::Preset(hero), "a preset saved over itself stays shown");
    assert!(!vs(&s).is_changed(View3D::Preset(hero)));
    // Replaced from another view: that pane keeps its view, and the preset's pane shows the new angle.
    s.execute("view.savePreset", json!({"name": "Hero", "position": 3, "replace": true})).unwrap();
    assert_eq!(vs(&s).view_at(3), View3D::ActiveCamera);
    let c = vs(&s).cam(View3D::Preset(hero), 640.0, 360.0);
    assert!((c.eye[0] - 100.0).abs() < 1e-6 && (c.eye[2] + 600.0).abs() < 1e-6, "eye {:?}", c.eye);
}

#[test]
fn a_deleted_presets_id_is_never_given_again_and_replace_keeps_the_id() {
    let mut s = session(640, 360);
    s.execute("view.savePreset", json!({"name": "A"})).unwrap();
    s.execute("view.savePreset", json!({"name": "B"})).unwrap();
    s.execute("view.deletePreset", json!({"id": 1})).unwrap();
    assert_eq!(s.execute("view.savePreset", json!({"name": "C"})).unwrap()["id"], json!(3));
    assert_eq!(s.execute("view.savePreset", json!({"name": "B", "replace": true})).unwrap()["id"], json!(2));
    // Deleting the preset with the highest id does not free it, also once the settings are read
    // again; a settings file from before the counter gets one past its highest id.
    s.execute("view.deletePreset", json!({"id": 3})).unwrap();
    assert_eq!(s.execute("view.savePreset", json!({"name": "D"})).unwrap()["id"], json!(4));
    s.execute("view.deletePreset", json!({"id": 4})).unwrap();
    s.prefs = crate::prefs::Prefs::from_json(&s.prefs.to_json());
    assert_eq!(s.execute("view.savePreset", json!({"name": "E"})).unwrap()["id"], json!(5));
    let mut old = serde_json::to_value(&s.prefs).unwrap();
    old["threeD"].as_object_mut().unwrap().remove("viewPresetNextId");
    let loaded = crate::prefs::Prefs::from_json(&old.to_string());
    assert_eq!(loaded.three_d.view_presets, s.prefs.three_d.view_presets);
    assert_eq!(loaded.three_d.view_preset_next_id, 6);
}

/// A bad entry in the settings costs only itself, and both kinds of reset keep the presets and the
/// next id.
#[test]
fn bad_preset_entries_are_dropped_alone_and_a_reset_keeps_the_presets() {
    let mut s = session(640, 360);
    s.execute("view.savePreset", json!({"name": "A"})).unwrap();
    s.execute("view.savePreset", json!({"name": "B"})).unwrap();
    let good = s.prefs.three_d.view_presets.clone();
    let mut v = serde_json::to_value(&s.prefs).unwrap();
    let list = v["threeD"]["viewPresets"].as_array_mut().unwrap();
    let mut long = list[0].clone();
    long["id"] = json!(7);
    long["name"] = json!("x".repeat(500));
    let mut flat = list[0].clone();
    flat["id"] = json!(8);
    flat["poi"] = flat["eye"].clone();
    let twice = list[0].clone();
    list.extend([long, flat, twice, json!({"id": "nine"}), json!(5)]);
    let loaded = crate::prefs::Prefs::from_json(&v.to_string());
    assert_eq!(loaded.three_d.view_presets, good);
    assert!(loaded.three_d.view_preset_next_id > 8, "past the ids of dropped entries too");

    let next = s.prefs.three_d.view_preset_next_id;
    for page in [None, Some("3d")] {
        s.prefs.reset(page).unwrap();
        assert_eq!(s.prefs.three_d.view_presets, good, "reset {page:?}");
        assert_eq!(s.prefs.three_d.view_preset_next_id, next, "reset {page:?}");
    }
}

#[test]
fn a_too_long_preset_name_is_refused_and_changes_nothing() {
    let mut s = session(640, 360);
    s.execute("view.savePreset", json!({"name": "A"})).unwrap();
    let before = (s.prefs.three_d.view_presets.clone(), s.prefs.three_d.view_preset_next_id);
    let long = "x".repeat(500);
    for (cmd, p) in [("view.savePreset", json!({"name": long})), ("view.renamePreset", json!({"id": 1, "name": long}))] {
        assert!(s.execute(cmd, p).is_err(), "{cmd}");
    }
    assert!(s.execute("prefs.set", json!({"key": "threeD.viewPresets.0.name", "value": long})).is_err());
    assert_eq!((s.prefs.three_d.view_presets.clone(), s.prefs.three_d.view_preset_next_id), before);
}

/// Replacing or updating a preset shows its new angle at once in every comp that has it, each at
/// its own size; a view moved in another comp stays moved.
#[test]
fn a_replaced_preset_reaches_every_comp_that_has_it_unless_its_view_was_moved() {
    let mut s = session(640, 360);
    s.execute("view.3d.default", json!({})).unwrap();
    s.execute("camera.orbit", json!({"yaw": 20.0})).unwrap();
    let id = s.execute("view.savePreset", json!({"name": "Hero"})).unwrap()["id"].as_u64().unwrap() as u32;
    let v = View3D::Preset(id);
    let add = |s: &mut Session, name: &str, w: u32, h: u32| {
        s.execute("comp.new", json!({"name": name, "width": w, "height": h, "duration": 2})).unwrap();
        s.execute("view.applyPreset", json!({"id": id})).unwrap();
        s.active_comp_id().unwrap()
    };
    let other = add(&mut s, "Reel", 1080, 1920);
    let moved_in = add(&mut s, "Moved", 1280, 720);
    s.execute("camera.orbit", json!({"yaw": 5.0})).unwrap();
    let moved = s.state.views3d[&moved_in].cam(v, 1280.0, 720.0);
    for (cmd, yaw) in [("view.savePreset", 15.0), ("view.updatePreset", -40.0)] {
        s.execute("comp.open", json!({"comp": "C"})).unwrap();
        s.execute("view.applyPreset", json!({"id": id})).unwrap();
        s.execute("camera.orbit", json!({"yaw": yaw})).unwrap();
        let old = s.state.views3d[&other].cam(v, 1080.0, 1920.0);
        s.execute(cmd, json!({"name": "Hero", "replace": true})).unwrap();
        let shown = s.state.views3d[&other].cam(v, 1080.0, 1920.0);
        assert!(!same_cam(&shown, &old), "{cmd}: the other comp takes the new angle");
        let want = crate::cmd::view_presets::preset_cam(&s.prefs.three_d.view_presets[0], 1080.0, 1920.0);
        assert!(same_cam(&shown, &want), "{cmd}: at its own size");
        assert!(!s.state.views3d[&other].is_changed(v), "{cmd}");
        assert!(same_cam(&s.state.views3d[&moved_in].cam(v, 1280.0, 720.0), &moved), "{cmd}: a moved view stays moved");
        assert!(s.state.views3d[&moved_in].is_changed(v), "{cmd}");
    }
}

#[test]
fn a_preset_keeps_its_angle_on_another_comp_size() {
    let mut s = session(1920, 1080);
    s.execute("view.activatePane", json!({"position": 1})).unwrap();
    s.execute("view.3d.frontLeft", json!({})).unwrap();
    let id = s.execute("view.savePreset", json!({"name": "FL"})).unwrap()["id"].as_u64().unwrap();
    s.execute("comp.new", json!({"name": "Reel", "width": 1080, "height": 1920, "duration": 2})).unwrap();
    s.execute("view.applyPreset", json!({"id": id})).unwrap();
    let c = vs(&s).cam(View3D::Preset(id as u32), 1080.0, 1920.0);
    let fl = effectcraft_render::three_d::camera::default_view_cam(View3D::FrontLeft, 1080.0, 1920.0);
    for i in 0..3 {
        assert!((c.eye[i] - fl.eye[i]).abs() < 1e-6 && (c.poi[i] - fl.poi[i]).abs() < 1e-6);
    }
}

#[test]
fn navigation_setting_defaults_to_effectcraft() {
    let mut s = Session::default();
    assert_eq!(s.execute("prefs.get", json!({"key": "threeD.navigation"})).unwrap(), json!("effectcraft"));
    s.execute("prefs.set", json!({"key": "threeD.navigation", "value": "aeBlender"})).unwrap();
    assert_eq!(s.prefs.three_d.navigation, "aeBlender");
}

#[test]
fn saving_the_active_camera_view_stores_what_the_camera_sees() {
    let mut s = session(640, 360);
    s.execute("layer.newCamera", json!({"position": [100.0, 50.0, -600.0], "poi": [320.0, 180.0, 0.0]})).unwrap();
    s.execute("view.activatePane", json!({"position": 3})).unwrap();
    assert_eq!(vs(&s).view_at(3), View3D::ActiveCamera);
    let id = s.execute("view.savePreset", json!({"name": "Cam"})).unwrap()["id"].as_u64().unwrap() as u32;
    s.execute("view.applyPreset", json!({"id": id, "position": 0})).unwrap();
    let c = vs(&s).cam(View3D::Preset(id), 640.0, 360.0);
    assert!((c.eye[0] - 100.0).abs() < 1e-6 && (c.eye[1] - 50.0).abs() < 1e-6 && (c.eye[2] + 600.0).abs() < 1e-6, "eye {:?}", c.eye);
    let want: [f64; 3] = [220.0, 130.0, 600.0];
    let n = (want[0] * want[0] + want[1] * want[1] + want[2] * want[2]).sqrt();
    let got = [c.poi[0] - c.eye[0], c.poi[1] - c.eye[1], c.poi[2] - c.eye[2]];
    let gn = (got[0] * got[0] + got[1] * got[1] + got[2] * got[2]).sqrt();
    for i in 0..3 {
        assert!((got[i] / gn - want[i] / n).abs() < 1e-6, "forward {got:?}");
    }
}

#[test]
fn axis_space_defaults_to_world_and_switches() {
    let mut s = Session::default();
    assert_eq!(s.execute("prefs.get", json!({"key": "threeD.axisSpace"})).unwrap(), json!("world"));
    assert_eq!(s.execute("view.axisSpace", json!({})).unwrap()["axisSpace"], json!("object"));
    assert_eq!(s.execute("view.axisSpace", json!({"value": "world"})).unwrap()["axisSpace"], json!("world"));
    let e = s.execute("view.axisSpace", json!({"value": "sideways"})).unwrap_err().to_string();
    assert!(e.contains("world") && e.contains("object"), "{e}");
    assert_eq!(s.prefs.three_d.axis_space, "world", "a bad value changes nothing");
}

#[test]
fn the_gizmo_mode_defaults_to_move_and_switches() {
    let mut s = Session::default();
    assert_eq!(s.execute("prefs.get", json!({"key": "threeD.gizmoMode"})).unwrap(), json!("move"));
    let next = |s: &mut Session| s.execute("view.gizmoMode", json!({})).unwrap()["gizmoMode"].clone();
    assert_eq!(
        [next(&mut s), next(&mut s), next(&mut s), next(&mut s)],
        [json!("rotate"), json!("scale"), json!("move"), json!("rotate")],
        "round: move, rotate, scale"
    );
    assert_eq!(s.execute("view.gizmoMode", json!({"value": "scale"})).unwrap()["gizmoMode"], json!("scale"));
    assert_eq!(s.execute("view.gizmoMode", json!({"value": "all"})).unwrap()["gizmoMode"], json!("all"));
    assert_eq!(next(&mut s), json!("move"), "from `all` the round starts again");
    let e = s.execute("view.gizmoMode", json!({"value": "shear"})).unwrap_err().to_string();
    assert!(e.contains("move") && e.contains("rotate") && e.contains("scale"), "{e}");
    assert_eq!(s.prefs.three_d.gizmo_mode, "move", "a bad value changes nothing");
}

/// A `value` of `view.gizmoMode` that is not text (a number, a flag, a list, an object) is refused
/// as an unknown mode is and leaves the saved mode alone; only a missing or `null` value steps on.
#[test]
fn a_gizmo_mode_value_that_is_not_text_is_refused_and_changes_nothing() {
    let mut s = Session::default();
    let before = s.prefs.three_d.gizmo_mode.clone();
    for value in [json!(42), json!(true), json!(["rotate"]), json!({"mode": "rotate"})] {
        let r = s.execute("view.gizmoMode", json!({"value": value}));
        assert!(r.is_err(), "`{value}` was taken: {r:?}");
        assert_eq!(s.prefs.three_d.gizmo_mode, before, "`{value}` changed the mode");
    }
    let stepped = s.execute("view.gizmoMode", json!({"value": null})).unwrap();
    assert_eq!(stepped["gizmoMode"], json!(s.prefs.three_d.gizmo_mode), "null is no value");
    assert_ne!(s.prefs.three_d.gizmo_mode, before, "null is no value: the next mode");
}

fn same_cam(a: &effectcraft_render::three_d::camera::ViewCam, b: &effectcraft_render::three_d::camera::ViewCam) -> bool {
    let near = |x: [f64; 3], y: [f64; 3]| (0..3).all(|i| (x[i] - y[i]).abs() < 1e-6);
    near(a.eye, b.eye) && near(a.poi, b.poi) && near(a.down, b.down) && (a.zoom - b.zoom).abs() < 1e-6 && a.ortho == b.ortho
}

/// A session whose comp of `w` x `h` holds one solid and shows the new preset "Hero" (an orbited
/// and panned view) in the active pane. Returns it with the preset's id.
fn hero(w: u32, h: u32) -> (Session, u32) {
    let mut s = session(w, h);
    s.execute("layer.newSolid", json!({"color": "#ff0000", "width": 50, "height": 50})).unwrap();
    s.execute("view.3d.default", json!({})).unwrap();
    s.execute("camera.orbit", json!({"yaw": 30.0, "pitch": -15.0})).unwrap();
    s.execute("camera.pan", json!({"dx": 40.0, "dy": -25.0})).unwrap();
    let id = s.execute("view.savePreset", json!({"name": "Hero"})).unwrap()["id"].as_u64().unwrap() as u32;
    s.execute("view.applyPreset", json!({"id": id})).unwrap();
    (s, id)
}

/// A preset whose view was not moved keeps its picture when its comp changes size, as a built-in
/// view does: it shows what picking it again shows there, however the size changed (Composition
/// Settings, Scale Composition, a crop, undoing one). A moved preset's view stays where it was put.
#[test]
fn a_preset_follows_its_comp_to_another_size_unless_it_was_moved() {
    let (mut s, id) = hero(640, 360);
    let cid = s.active_comp_id().unwrap();
    let layer = s.project.comp(cid).unwrap().layers.iter().next().unwrap().id.0;
    let size = |s: &Session| s.project.comp(cid).map(|c| (c.width as f64, c.height as f64)).unwrap();
    let v = View3D::Preset(id);
    let resizes = [
        ("comp.settings", json!({"width": 1280, "height": 720})),
        ("comp.scale", json!({"factor": 0.5})),
        ("comp.cropToLayerBounds", json!({"layers": [layer]})),
        ("edit.undo", json!({})),
    ];
    let mut left_behind = vec![];
    for (cmd, p) in resizes {
        let before = size(&s);
        s.execute(cmd, p).unwrap();
        let (w, h) = size(&s);
        assert_ne!((w, h), before, "{cmd} changes the comp's size");
        let followed = vs(&s).cam(v, w, h);
        assert!(!vs(&s).is_changed(v), "{cmd}: the preset was not moved");
        s.execute("view.applyPreset", json!({"id": id})).unwrap();
        let picked = vs(&s).cam(v, w, h);
        if !same_cam(&followed, &picked) {
            left_behind.push(format!("{cmd}, now {w}x{h}: looks at {:?}, picked again at {:?}", followed.poi, picked.poi));
        }
    }
    assert!(left_behind.is_empty(), "the preset stays framed for the old size after {left_behind:#?}");
    s.execute("camera.orbit", json!({"yaw": 10.0})).unwrap();
    let (w, h) = size(&s);
    let moved = vs(&s).cam(v, w, h);
    s.execute("comp.settings", json!({"width": 1280, "height": 720})).unwrap();
    assert!(vs(&s).is_changed(v), "a moved preset is still marked as moved");
    assert!(same_cam(&vs(&s).cam(v, 1280.0, 720.0), &moved), "and its view stays where it was put");
}

/// A camera written for a preset's view that equals the preset's angle is no move:
/// `view.set3DViewCamera` naming only the view writes one. The view is not marked as moved, and it
/// still follows its comp to another size. Breaks if the refit (`fit_bases_to_comps`) replaces
/// the preset's angle and leaves in place a view camera equal to the old one.
#[test]
fn a_preset_whose_view_camera_was_set_without_a_move_still_follows_its_comp() {
    let (mut s, id) = hero(640, 360);
    let v = View3D::Preset(id);
    s.execute("view.set3DViewCamera", json!({"view": format!("preset{id}")})).unwrap();
    assert!(!vs(&s).is_changed(v), "naming the view moves nothing");
    s.execute("comp.settings", json!({"width": 1280, "height": 720})).unwrap();
    let followed = vs(&s).cam(v, 1280.0, 720.0);
    assert!(!vs(&s).is_changed(v), "the preset was not moved, so the resize does not mark it as moved");
    s.execute("view.applyPreset", json!({"id": id})).unwrap();
    let picked = vs(&s).cam(v, 1280.0, 720.0);
    assert!(same_cam(&followed, &picked), "it looks at {:?}, picked again at {:?}", followed.poi, picked.poi);
}

/// Picking a preset by command shows its saved angle, as its menu row does, also after its view
/// was moved: `view.set3DView` and `view.setPaneView` (the active position or another) drop the
/// move. Going back with Switch to Last 3D View is no pick: it shows the view as it was left.
#[test]
fn picking_a_moved_preset_by_command_shows_its_saved_angle() {
    let (mut s, id) = hero(1280, 720);
    let v = View3D::Preset(id);
    let saved = vs(&s).cam(v, 1280.0, 720.0);
    let active = vs(&s).active();
    let picks = [
        ("view.set3DView", json!({"view": v.id()})),
        ("view.setPaneView", json!({"pane": 0, "view": v.id()})),
        ("view.setPaneView", json!({"position": active, "view": v.id()})),
        ("view.setPaneView", json!({"position": (active + 1) % 4, "view": v.id()})),
    ];
    let mut kept_the_move = vec![];
    for (cmd, p) in picks {
        s.execute("view.applyPreset", json!({"id": id})).unwrap();
        s.execute("camera.orbit", json!({"yaw": 20.0})).unwrap();
        let moved = vs(&s).cam(v, 1280.0, 720.0);
        assert!(!same_cam(&moved, &saved), "the orbit moves the preset's view");
        s.execute("view.3d.front", json!({})).unwrap();
        s.execute("view.3d.last", json!({})).unwrap();
        assert!(same_cam(&vs(&s).cam(v, 1280.0, 720.0), &moved), "Last 3D View shows it as it was left");
        s.execute("view.3d.front", json!({})).unwrap();
        s.execute(cmd, p.clone()).unwrap();
        if vs(&s).is_changed(v) || !same_cam(&vs(&s).cam(v, 1280.0, 720.0), &saved) {
            kept_the_move.push(format!("{cmd} {p}"));
        }
    }
    assert!(kept_the_move.is_empty(), "a pick shows the saved angle; these kept the move: {kept_the_move:?}");
}

/// Opening a project is no pick: a preset's view that was moved and then saved with the project
/// (or remembered for its file) comes back as it was left, still marked as moved, and Reset 3D
/// View still has the saved angle to go back to.
#[test]
fn a_moved_preset_reopens_as_it_was_left() {
    use crate::config::MemoryConfig;
    let dir = std::env::temp_dir().join(format!("ec-test-preset-reopen-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("p.ecproj").to_string_lossy().to_string();
    let (mut s, id) = hero(1280, 720);
    let cid = s.active_comp_id().unwrap();
    let v = View3D::Preset(id);
    let saved = vs(&s).cam(v, 1280.0, 720.0);
    s.execute("camera.orbit", json!({"yaw": 20.0})).unwrap();
    let moved = vs(&s).cam(v, 1280.0, 720.0);
    assert!(!same_cam(&moved, &saved), "the orbit moves the preset's view");
    s.execute("file.saveAs", json!({"path": path})).unwrap();
    // Moved once more after the Save: the per-file memory has this one.
    let store = std::sync::Arc::new(MemoryConfig::default());
    s.config = Some(store.clone());
    s.execute("camera.orbit", json!({"yaw": 5.0})).unwrap();
    let moved_later = vs(&s).cam(v, 1280.0, 720.0);
    s.sync_view_setup(1.0, true);

    for (what, config, left) in [("the project file", None, moved), ("the per-file memory", Some(store), moved_later)] {
        let mut s2 = Session { config: config.map(|c| c as std::sync::Arc<dyn crate::config::ConfigStore>), ..Default::default() };
        s2.prefs.three_d.view_presets = s.prefs.three_d.view_presets.clone();
        s2.execute("file.open", json!({"path": path})).unwrap();
        let back = s2.state.views3d.get(&cid).cloned().unwrap_or_default();
        assert_eq!(back.current, v, "{what}: the preset is shown");
        assert!(same_cam(&back.cam(v, 1280.0, 720.0), &left), "{what}: at the angle it was left at");
        assert!(back.is_changed(v), "{what}: still marked as moved");
        // An edit of the project (it runs the work done on every project change) leaves it there.
        s2.execute("layer.newSolid", json!({"color": "#00ff00"})).unwrap();
        let after = s2.state.views3d.get(&cid).cloned().unwrap_or_default();
        assert!(same_cam(&after.cam(v, 1280.0, 720.0), &left), "{what}: an edit leaves the moved view alone");
        s2.execute("view.reset3DView", json!({})).unwrap();
        let reset = s2.state.views3d.get(&cid).cloned().unwrap_or_default();
        assert!(same_cam(&reset.cam(v, 1280.0, 720.0), &saved), "{what}: Reset 3D View goes back to the saved angle");
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// Saving a preset writes only the presets into the settings file: a setting changed in an open
/// Settings dialog and not confirmed is not stored with them, so Cancel keeps it undone after a
/// restart. With no settings file yet (a fresh settings folder) the other settings are written as
/// the defaults a start without the file loads; with one, as the file has them.
#[test]
fn a_preset_save_writes_no_unconfirmed_setting() {
    use crate::config::{ConfigStore, MemoryConfig};
    use crate::prefs::{PREFS_FILE, Prefs};
    let store = std::sync::Arc::new(MemoryConfig::default());
    let mut s = Session { config: Some(store.clone()), ..Default::default() };
    s.load_settings();
    assert!(store.read(PREFS_FILE).is_none(), "no settings file yet");
    s.execute("comp.new", json!({"name": "C", "width": 640, "height": 360, "duration": 2})).unwrap();
    // The Settings dialog applies a change live; OK would save it, Cancel takes it back.
    let committed = s.prefs.three_d.show_reference_axes;
    s.prefs.three_d.show_reference_axes = !committed;
    for (name, what) in [("Hero", "no settings file"), ("Plan", "a settings file")] {
        s.execute("view.savePreset", json!({"name": name})).unwrap();
        let file = Prefs::from_json(&store.read(PREFS_FILE).expect("the preset is saved"));
        assert_eq!(file.three_d.view_presets, s.prefs.three_d.view_presets, "{what}: the presets are stored");
        assert_eq!(file.three_d.show_reference_axes, committed, "{what}: the unconfirmed change is not");
    }
}

/// The Axes and Gizmo switches are stored in the settings file as they are used, without the
/// changes an open Settings dialog has not confirmed.
#[test]
fn the_axes_and_gizmo_switches_reach_the_settings_file() {
    use crate::config::{ConfigStore, MemoryConfig};
    use crate::prefs::{PREFS_FILE, Prefs};
    let store = std::sync::Arc::new(MemoryConfig::default());
    let mut s = Session { config: Some(store.clone()), ..Default::default() };
    s.load_settings();
    let committed = s.prefs.three_d.show_reference_axes;
    s.prefs.three_d.show_reference_axes = !committed;
    s.execute("view.axisSpace", json!({"value": "object"})).unwrap();
    s.execute("view.gizmoMode", json!({"value": "scale"})).unwrap();
    let file = Prefs::from_json(&store.read(PREFS_FILE).expect("the switches are saved"));
    assert_eq!(file.three_d.axis_space, s.prefs.three_d.axis_space);
    assert_eq!(file.three_d.gizmo_mode, s.prefs.three_d.gizmo_mode);
    assert_eq!(file.three_d.show_reference_axes, committed, "the unconfirmed change is not stored");
}

fn temp_project(name: &str) -> (std::path::PathBuf, String) {
    let dir = std::env::temp_dir().join(format!("ec-test-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("p.ecproj").to_string_lossy().to_string();
    (dir, path)
}

/// The setup remembered for a path belongs to the file it was remembered with: another project
/// put at that path opens with its own views. Revert and the reload after an external edit keep
/// the views on screen, though the file is another by then.
#[test]
fn a_remembered_setup_is_not_put_on_another_file_at_the_same_path() {
    use crate::config::{ConfigStore, MemoryConfig};
    let (dir, path) = temp_project("view-stamp");
    let store = std::sync::Arc::new(MemoryConfig::default());
    let open = |path: &str| {
        let mut s = Session { config: Some(store.clone()), ..Default::default() };
        s.execute("file.open", json!({"path": path})).unwrap();
        s
    };
    let mut s = session(640, 360);
    s.config = Some(store.clone());
    s.execute("file.saveAs", json!({"path": path})).unwrap();
    s.execute("view.layout", json!({"views": 2})).unwrap();
    s.sync_view_setup(1.0, true);
    assert_eq!(open(&path).state.view_layout, 2, "the same file: the latest setup");
    // Changed on disk by another program, then reloaded.
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, format!("{text}\n")).unwrap();
    s.execute("file.revert", json!({})).unwrap();
    assert_eq!(s.state.view_layout, 2, "the reload keeps the views on screen");
    // Another project (4 views) is put at the path.
    session(1920, 1080).execute("file.saveAs", json!({"path": path})).unwrap();
    assert_eq!(open(&path).state.view_layout, 4, "another file opens with its own views");
    // An entry from before stamps were kept: only for a file without views of its own.
    let entry = json!({"projects": [{"path": path, "setup": {"viewLayout": 2, "views3d": {}}}]});
    store.write("view-setups.json", &entry.to_string()).unwrap();
    assert_eq!(open(&path).state.view_layout, 4, "the file has views");
    let mut plain = Session::default();
    plain.execute("comp.new", json!({"name": "C"})).unwrap();
    plain.execute("file.saveAs", json!({"path": path})).unwrap();
    assert_eq!(open(&path).state.view_layout, 2, "the file has none");
    let _ = std::fs::remove_dir_all(dir);
}

/// A store that can't be read is left as it is, and a full one makes room by dropping the oldest
/// projects.
#[test]
fn remembering_a_setup_never_loses_the_others_to_the_size_limit() {
    use crate::config::{ConfigStore, MemoryConfig};
    let (dir, path) = temp_project("view-size");
    let store = std::sync::Arc::new(MemoryConfig::default());
    let mut s = session(640, 360);
    s.config = Some(store.clone());
    s.execute("file.saveAs", json!({"path": path})).unwrap();
    let limit = 4 << 20;
    let entry = |name: &str, len: usize| json!({"path": name, "setup": {"pad": "a".repeat(len)}});
    let too_big = json!({"projects": [entry("/old", limit)]}).to_string();
    store.write("view-setups.json", &too_big).unwrap();
    s.sync_view_setup(1.0, true);
    assert_eq!(store.read("view-setups.json"), Some(too_big), "not written over");

    let nearly_full = json!({"projects": [entry("/new", 10), entry("/old", limit - 200)]}).to_string();
    assert!(nearly_full.len() <= limit);
    store.write("view-setups.json", &nearly_full).unwrap();
    s.execute("view.layout", json!({"views": 2})).unwrap();
    s.sync_view_setup(3.0, true);
    let text = store.read("view-setups.json").unwrap();
    assert!(text.len() <= limit);
    assert!(text.contains("p.ecproj") && text.contains("/new") && !text.contains("/old"), "the oldest goes");
    let _ = std::fs::remove_dir_all(dir);
}

/// A pane on a preset shows, right after opening, the angle the preset has now; a preset deleted
/// meanwhile leaves the pane on Default.
#[test]
fn an_opened_project_shows_presets_as_the_settings_have_them() {
    let (dir, path) = temp_project("preset-open");
    let (mut s, id) = hero(640, 360);
    let v = View3D::Preset(id);
    s.execute("file.saveAs", json!({"path": path})).unwrap();

    let mut changed = s.prefs.three_d.view_presets.clone();
    changed[0].eye[0] += 1.0;
    let mut s2 = Session::default();
    s2.prefs.three_d.view_presets = changed.clone();
    s2.execute("file.open", json!({"path": path})).unwrap();
    let want = crate::cmd::view_presets::preset_cam(&changed[0], 640.0, 360.0);
    assert!(same_cam(&vs(&s2).cam(v, 640.0, 360.0), &want), "before any edit");

    // With a settings store the session knows the preset is gone.
    let store = std::sync::Arc::new(crate::config::MemoryConfig::default());
    let mut s3 = Session { config: Some(store), ..Default::default() };
    s3.execute("file.open", json!({"path": path})).unwrap();
    let back = vs(&s3);
    assert_eq!(back.current, View3D::Default);
    assert!(!back.bases.contains_key(&v) && !back.cams.contains_key(&v));
    let _ = std::fs::remove_dir_all(dir);
}

/// A restored camera pick whose layer is gone is let go of, so a new camera given that id does
/// not take over the pane.
#[test]
fn restoring_views_lets_go_of_a_camera_that_is_gone() {
    let mut s = session(640, 360);
    let cid = s.active_comp_id().unwrap();
    let mut views = vs(&s);
    views.pick_camera(3, Some(effectcraft_project::LayerId(999)));
    let view = effectcraft_project::SavedView { views3d: [(cid, serde_json::to_value(&views).unwrap())].into(), ..Default::default() };
    s.restore_view(&view);
    assert!(vs(&s).cameras.is_empty());
}

/// A preset saved from a flat view can be orbited: the pane turns into a Custom view and the
/// preset stays as it was saved.
#[test]
fn orbiting_a_flat_preset_turns_the_pane_into_a_custom_view() {
    let mut s = session(640, 360);
    s.execute("view.3d.front", json!({})).unwrap();
    let id = s.execute("view.savePreset", json!({"name": "Flat"})).unwrap()["id"].as_u64().unwrap() as u32;
    s.execute("view.applyPreset", json!({"id": id})).unwrap();
    let saved = s.prefs.three_d.view_presets.clone();
    s.execute("camera.orbit", json!({"yaw": 30.0})).unwrap();
    let views = vs(&s);
    assert!(matches!(views.current, View3D::Scratch(_)));
    let cam = views.cam(views.current, 640.0, 360.0);
    assert!(!cam.ortho && (cam.eye[0] - cam.poi[0]).abs() > 1.0, "it turned: {cam:?}");
    assert_eq!(s.prefs.three_d.view_presets, saved);
}

/// Switch to Last 3D View never puts one Custom view on two panes: they would move together.
#[test]
fn last_view_copies_another_panes_custom_view() {
    let mut s = session(640, 360);
    s.execute("view.activatePane", json!({"position": 0})).unwrap();
    s.execute("camera.orbit", json!({"yaw": 30.0})).unwrap();
    let first = vs(&s).current;
    let cam = vs(&s).cam(first, 640.0, 360.0);
    s.execute("view.3d.front", json!({})).unwrap();
    s.execute("view.activatePane", json!({"position": 3})).unwrap();
    s.execute("view.3d.last", json!({})).unwrap();
    let views = vs(&s);
    assert!(matches!(views.current, View3D::Scratch(_)));
    assert_ne!(views.current, first);
    assert!(same_cam(&views.cam(views.current, 640.0, 360.0), &cam));
}

/// A session without a settings store (the command line, an agent) holds no presets. Opening and
/// saving a project there keeps the preset pane, its moved angle and its lock, so they are there
/// again where the presets are.
#[test]
fn a_save_without_a_settings_store_keeps_the_preset_panes() {
    use crate::config::MemoryConfig;
    let (dir, path) = temp_project("preset-no-store");
    let (mut s, id) = hero(640, 360);
    let v = View3D::Preset(id);
    s.execute("camera.orbit", json!({"yaw": 20.0})).unwrap();
    s.execute("view.lock", json!({"value": true})).unwrap();
    s.execute("file.saveAs", json!({"path": path})).unwrap();
    let left = vs(&s);

    let mut agent = Session::default();
    agent.execute("file.open", json!({"path": path})).unwrap();
    // A preset the agent saves takes no id the project's views name: that would put its angle
    // on their view and drop the move.
    let own = agent.execute("view.savePreset", json!({"name": "Agent"})).unwrap()["id"].as_u64().unwrap() as u32;
    assert_ne!(own, id);
    agent.execute("file.saveAs", json!({"path": path})).unwrap();

    let mut back = Session { config: Some(std::sync::Arc::new(MemoryConfig::default())), ..Default::default() };
    back.prefs.three_d.view_presets = s.prefs.three_d.view_presets.clone();
    back.execute("file.open", json!({"path": path})).unwrap();
    let views = vs(&back);
    assert_eq!(views.current, v, "the pane is on the preset");
    assert!(views.is_locked(v) && views.is_changed(v), "locked and moved as it was left");
    assert!(same_cam(&views.cam(v, 640.0, 360.0), &left.cam(v, 640.0, 360.0)));
    let _ = std::fs::remove_dir_all(dir);
}

/// Switch to Last 3D View does not copy another pane's Custom view over this pane's own locked one.
#[test]
fn last_view_leaves_a_locked_custom_view_as_it_is() {
    let mut s = session(640, 360);
    s.execute("view.activatePane", json!({"position": 3})).unwrap();
    s.execute("view.3d.default", json!({})).unwrap();
    s.execute("camera.orbit", json!({"yaw": -40.0})).unwrap();
    s.execute("view.lock", json!({"value": true})).unwrap();
    s.execute("view.3d.front", json!({})).unwrap();
    s.execute("view.activatePane", json!({"position": 0})).unwrap();
    s.execute("camera.orbit", json!({"yaw": 30.0})).unwrap();
    s.execute("view.3d.front", json!({})).unwrap();
    s.execute("view.activatePane", json!({"position": 3})).unwrap();
    let before = vs(&s);
    let error = s.execute("view.3d.last", json!({})).unwrap_err().to_string();
    assert!(error.contains("locked"), "{error}");
    assert_eq!(vs(&s), before, "the cameras and the current view stay");
}

/// Two running copies of the app share one settings file: each preset command works on what the
/// other saved, and a project opened in the copy that started earlier keeps its preset panes.
#[test]
fn two_running_copies_keep_each_others_presets() {
    use crate::config::{ConfigStore, MemoryConfig};
    use crate::prefs::PREFS_FILE;
    let (dir, path) = temp_project("preset-two-copies");
    let store = std::sync::Arc::new(MemoryConfig::default());
    let copy = || {
        let mut s = session(640, 360);
        s.config = Some(store.clone());
        s
    };
    let names = |s: &mut Session| {
        let list = s.execute("view.presets", json!({})).unwrap();
        list.as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap().to_string()).collect::<Vec<_>>()
    };
    let save = |s: &mut Session, name: &str| s.execute("view.savePreset", json!({"name": name})).unwrap()["id"].as_u64().unwrap() as u32;
    let (mut a, mut b) = (copy(), copy());

    b.execute("layer.newSolid", json!({"color": "#ff0000", "width": 50, "height": 50})).unwrap();
    b.execute("view.3d.default", json!({})).unwrap();
    b.execute("camera.orbit", json!({"yaw": 30.0})).unwrap();
    let hero = save(&mut b, "Hero");
    let v = View3D::Preset(hero);
    b.execute("view.applyPreset", json!({"id": hero})).unwrap();
    b.execute("camera.orbit", json!({"yaw": 20.0})).unwrap();
    b.execute("view.lock", json!({"value": true})).unwrap();
    b.execute("file.saveAs", json!({"path": path})).unwrap();
    let left = vs(&b);

    a.execute("view.3d.front", json!({})).unwrap();
    let side = save(&mut a, "Side");
    assert_ne!(side, hero);
    assert_eq!(names(&mut a), ["Hero", "Side"]);
    a.execute("file.open", json!({"path": path})).unwrap();
    let views = vs(&a);
    assert_eq!(views.current, v, "the pane is on the preset");
    assert!(views.is_locked(v) && views.is_changed(v), "locked and moved as it was left");
    assert!(same_cam(&views.cam(v, 640.0, 360.0), &left.cam(v, 640.0, 360.0)));

    let plan = save(&mut b, "Plan");
    // Panes of B on a preset A is about to delete, and on one A is about to replace.
    b.execute("view.applyPreset", json!({"id": side, "position": 1})).unwrap();
    b.execute("view.applyPreset", json!({"id": plan, "position": 2})).unwrap();
    let old = vs(&b).cam(View3D::Preset(plan), 640.0, 360.0);
    a.execute("view.deletePreset", json!({"id": side})).unwrap();
    a.execute("view.3d.top", json!({})).unwrap();
    a.execute("view.savePreset", json!({"name": "Plan", "replace": true})).unwrap();
    assert_eq!(names(&mut b), ["Hero", "Plan"], "the delete leaves the other copy's new preset");
    let views = vs(&b);
    assert_eq!(views.view_at(1), View3D::Default, "the pane of the deleted preset");
    assert!(!views.bases.contains_key(&View3D::Preset(side)));
    assert_eq!(views.view_at(2), View3D::Preset(plan));
    let new = views.cam(View3D::Preset(plan), 640.0, 360.0);
    let saved = b.prefs.three_d.view_presets.iter().find(|p| p.id == plan).unwrap();
    assert!(!same_cam(&new, &old), "the angle A saved, without a project edit");
    assert!(same_cam(&new, &crate::cmd::view_presets::preset_cam(saved, 640.0, 360.0)));

    // Any other save of the settings leaves what the other copy saved since.
    save(&mut b, "Top");
    a.execute("file.saveAs", json!({"path": path})).unwrap();
    assert_eq!(names(&mut b), ["Hero", "Plan", "Top"]);
    // A preset list set by name is the new list.
    a.execute("prefs.set", json!({"key": "threeD.viewPresets", "value": []})).unwrap();
    assert!(names(&mut b).is_empty());
    save(&mut b, "Hero");
    save(&mut b, "Plan");

    // A damaged settings file empties nothing.
    assert_eq!(names(&mut a), ["Hero", "Plan"]);
    store.write(PREFS_FILE, "{").unwrap();
    assert_eq!(names(&mut a), ["Hero", "Plan"]);
    let _ = std::fs::remove_dir_all(dir);
}

/// Two copies on one settings file. Copy B shows the preset "Hero" in its active pane and has
/// moved that view; copy A, which also saved "Side", then deletes "Hero". Returns both, Hero's id
/// and B's moved camera.
fn moved_then_deleted_elsewhere() -> (Session, Session, u32, effectcraft_render::three_d::camera::ViewCam) {
    let store = std::sync::Arc::new(crate::config::MemoryConfig::default());
    let (mut a, mut b) = (session(640, 360), session(640, 360));
    a.config = Some(store.clone());
    b.config = Some(store);
    b.execute("view.3d.default", json!({})).unwrap();
    b.execute("camera.orbit", json!({"yaw": 30.0})).unwrap();
    let hero = b.execute("view.savePreset", json!({"name": "Hero"})).unwrap()["id"].as_u64().unwrap() as u32;
    b.execute("view.applyPreset", json!({"id": hero})).unwrap();
    b.execute("camera.orbit", json!({"yaw": 20.0})).unwrap();
    assert!(vs(&b).is_changed(View3D::Preset(hero)));
    let moved = vs(&b).cam(View3D::Preset(hero), 640.0, 360.0);
    a.execute("view.savePreset", json!({"name": "Side"})).unwrap();
    a.execute("view.deletePreset", json!({"id": hero})).unwrap();
    (a, b, hero, moved)
}

/// What the active pane shows.
fn shown_cam(s: &Session) -> effectcraft_render::three_d::camera::ViewCam {
    vs(s).cam(vs(s).current, 640.0, 360.0)
}

/// Save on a moved preset that another running copy deleted is refused, and the angle stays on
/// screen in the pane's Custom view, where it can be saved as a preset.
#[test]
fn updating_a_preset_deleted_by_another_copy_keeps_the_moved_angle_on_screen() {
    let (mut a, mut b, hero, moved) = moved_then_deleted_elsewhere();
    assert!(b.execute("view.updatePreset", json!({})).is_err());
    let views = vs(&b);
    assert!(matches!(views.current, View3D::Scratch(_)), "{:?}", views.current);
    assert!(same_cam(&shown_cam(&b), &moved));
    assert!(!views.cams.contains_key(&View3D::Preset(hero)) && !views.bases.contains_key(&View3D::Preset(hero)));
    let list = a.execute("view.presets", json!({})).unwrap();
    assert_eq!(list.as_array().unwrap().len(), 1, "the deleted preset is not made again: {list}");
}

/// A Save as Preset that is refused (the other copy has the name) does not lose the moved angle of
/// a preset deleted elsewhere: the Replace that follows stores it.
#[test]
fn replacing_after_a_refused_save_stores_the_moved_angle_of_a_deleted_preset() {
    let (_a, mut b, _, moved) = moved_then_deleted_elsewhere();
    assert!(b.execute("view.savePreset", json!({"name": "Side"})).is_err());
    let id = b.execute("view.savePreset", json!({"name": "Side", "replace": true})).unwrap()["id"].as_u64().unwrap() as u32;
    let stored = b.prefs.three_d.view_presets.iter().find(|p| p.id == id).unwrap();
    assert!(same_cam(&crate::cmd::view_presets::preset_cam(stored, 640.0, 360.0), &moved));
    assert_eq!(vs(&b).current, View3D::Preset(id));
}

/// A refused save takes nothing off the screen, also a view that was not moved or whose pane has a
/// locked Custom view: the Replace that follows stores the angle that was shown.
#[test]
fn a_refused_save_leaves_the_angle_to_replace_with() {
    for (unmoved, lock_own) in [(true, false), (false, true), (true, true)] {
        let case = format!("unmoved {unmoved}, locked {lock_own}");
        let (_a, mut b, hero, _) = moved_then_deleted_elsewhere();
        if unmoved {
            let v = View3D::Preset(hero);
            let vs = b.state.views3d.values_mut().next().unwrap();
            vs.cams.remove(&v);
            assert!(!vs.is_changed(v));
        }
        if lock_own {
            let own = View3D::Scratch(vs(&b).active() as u8);
            b.execute("view.lock", json!({"view": own.id(), "value": true})).unwrap();
        }
        let shown = shown_cam(&b);
        assert!(b.execute("view.savePreset", json!({"name": "Side"})).is_err(), "{case}");
        assert!(same_cam(&shown_cam(&b), &shown), "{case}: still on screen");
        // (the dialog reads this list to offer Replace)
        assert!(b.prefs.three_d.view_presets.iter().any(|p| p.name == "Side"), "{case}");
        let id = b.execute("view.savePreset", json!({"name": "Side", "replace": true})).unwrap()["id"].as_u64().unwrap() as u32;
        let stored = b.prefs.three_d.view_presets.iter().find(|p| p.id == id).unwrap();
        assert!(same_cam(&crate::cmd::view_presets::preset_cam(stored, 640.0, 360.0), &shown), "{case}");
        assert_eq!(vs(&b).current, View3D::Preset(id), "{case}");
        assert!(b.prefs.three_d.view_presets.iter().all(|p| p.id != hero), "{case}: the deleted preset is not made again");
    }
}

/// Save as Preset on a preset deleted elsewhere shows the new preset in the pane, also when the
/// pane's own Custom view is locked and so can't take the moved angle over.
#[test]
fn saving_a_preset_deleted_by_another_copy_shows_the_new_one() {
    for lock_own in [false, true] {
        let (_a, mut b, _, moved) = moved_then_deleted_elsewhere();
        let own = View3D::Scratch(vs(&b).active() as u8);
        if lock_own {
            b.execute("view.lock", json!({"view": own.id(), "value": true})).unwrap();
        }
        let before = vs(&b).cam(own, 640.0, 360.0);
        let id = b.execute("view.savePreset", json!({"name": "New"})).unwrap()["id"].as_u64().unwrap() as u32;
        assert_eq!(vs(&b).current, View3D::Preset(id), "locked: {lock_own}");
        assert!(same_cam(&shown_cam(&b), &moved), "locked: {lock_own}");
        if lock_own {
            assert!(same_cam(&vs(&b).cam(own, 640.0, 360.0), &before), "a locked view is not written over");
        }
    }
}
