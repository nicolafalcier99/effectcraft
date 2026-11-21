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
fn preset_ids_are_max_plus_one_and_replace_keeps_the_id() {
    let mut s = session(640, 360);
    s.execute("view.savePreset", json!({"name": "A"})).unwrap();
    s.execute("view.savePreset", json!({"name": "B"})).unwrap();
    s.execute("view.deletePreset", json!({"id": 1})).unwrap();
    assert_eq!(s.execute("view.savePreset", json!({"name": "C"})).unwrap()["id"], json!(3));
    assert_eq!(s.execute("view.savePreset", json!({"name": "B", "replace": true})).unwrap()["id"], json!(2));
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
