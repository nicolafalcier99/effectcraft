//! Settings ▸ 3D ▸ Navigation ▸ After Effects + Blender keys (DESIGN §6, §8): held keys and mouse
//! buttons move the view of the pane they press in. Option + drag on empty space orbits, Space and
//! the middle button pan, Z held before the press and Alt + right-drag dolly, Shift keeps a drag on
//! one direction. Navigation never moves the camera layer, a locked view ignores it, the toolbar's
//! camera tools still move the camera layer as in After Effects, and 2D comps are unchanged.

use effectcraft_engine::render::three_d::View3D;
use effectcraft_ui_egui::EffectcraftApp;
use effectcraft_ui_egui::state::Tool;
use egui::{Key, Modifiers, PointerButton};
use egui_kittest::Harness;
use serde_json::json;

use crate::ui_multiview::{centre, drag_with, empty_point, harness, pos3, settle, views};

fn eye(h: &Harness<'_, EffectcraftApp>, v: View3D) -> [f64; 3] {
    views(h).cam(v, 640.0, 360.0).eye
}

fn layer_count(h: &Harness<'_, EffectcraftApp>) -> usize {
    h.state().session.active_comp().unwrap().layers.len()
}

fn mask_count(h: &Harness<'_, EffectcraftApp>, layer: u64) -> usize {
    let comp = h.state().session.active_comp().unwrap();
    comp.layer(effectcraft_engine::project::LayerId(layer)).unwrap().masks().map_or(0, |m| m.groups().count())
}

#[test]
fn option_drag_on_empty_space_orbits_and_on_the_layer_duplicates() {
    let (mut h, solid) = harness(1, "aeBlender");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    settle(&mut h);
    let empty = empty_point(&h, 3);
    let e0 = eye(&h, View3D::Custom1);
    drag_with(&mut h, empty, empty + egui::vec2(60.0, 0.0), PointerButton::Primary, Modifiers::ALT, &[], &[]);
    assert_ne!(eye(&h, View3D::Custom1), e0, "orbited");
    let n = h.state().session.active_comp().unwrap().layers.len();
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    drag_with(&mut h, a + egui::vec2(20.0, 20.0), a + egui::vec2(60.0, 20.0), PointerButton::Primary, Modifiers::ALT, &[], &[]);
    assert_eq!(h.state().session.active_comp().unwrap().layers.len(), n + 1, "Option-drag on the layer duplicates it");
}

/// Held-key navigation turns the way the tool picked in the toolbar's Orbit slot does: about the
/// point under the press by default (the point of interest goes round too), about the point of
/// interest with Orbit Around Camera POI picked (it stays).
#[test]
fn option_drag_orbits_the_way_the_orbit_slot_s_tool_does() {
    let (mut h, _) = harness(1, "aeBlender");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    settle(&mut h);
    let empty = empty_point(&h, 3);
    let poi = |h: &Harness<'_, EffectcraftApp>| views(h).cam(View3D::Custom1, 640.0, 360.0).poi;
    let p0 = poi(&h);
    drag_with(&mut h, empty, empty + egui::vec2(60.0, 0.0), PointerButton::Primary, Modifiers::ALT, &[], &[]);
    assert_ne!(poi(&h), p0, "about the point under the press");
    let slot = Tool::SLOTS.iter().position(|s| s.contains(&Tool::OrbitTarget)).unwrap();
    h.state_mut().ui.slot_tools[slot] = Tool::OrbitTarget;
    let (p1, e1) = (poi(&h), eye(&h, View3D::Custom1));
    drag_with(&mut h, empty, empty + egui::vec2(60.0, 0.0), PointerButton::Primary, Modifiers::ALT, &[], &[]);
    assert_ne!(eye(&h, View3D::Custom1), e1, "orbited");
    assert_eq!(poi(&h), p1, "about the point of interest");
}

#[test]
fn space_z_and_middle_drags_move_the_view_camera() {
    let (mut h, _) = harness(1, "aeBlender");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    settle(&mut h);
    let c = empty_point(&h, 3);
    for (button, keys) in [(PointerButton::Primary, vec![Key::Space]), (PointerButton::Primary, vec![Key::Z]), (PointerButton::Middle, vec![])] {
        let e0 = eye(&h, View3D::Custom1);
        drag_with(&mut h, c, c + egui::vec2(0.0, 40.0), button, Modifiers::NONE, &keys, &[]);
        assert_ne!(eye(&h, View3D::Custom1), e0, "{button:?} {keys:?}");
    }
    assert_eq!(h.state().ui.viewer.pan, [0.0, 0.0], "the flat picture did not pan");
    assert_eq!(h.state().ui.tool, Tool::Selection, "Z held for a drag did not pick the Zoom tool");
}

#[test]
fn shift_keeps_an_orbit_level_and_alt_right_drag_dollies() {
    let (mut h, _) = harness(1, "aeBlender");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    settle(&mut h);
    let c = empty_point(&h, 3);
    let y0 = eye(&h, View3D::Custom1)[1];
    let e0 = eye(&h, View3D::Custom1);
    drag_with(&mut h, c, c + egui::vec2(60.0, 20.0), PointerButton::Primary, Modifiers::ALT | Modifiers::SHIFT, &[], &[]);
    assert_ne!(eye(&h, View3D::Custom1), e0, "orbited");
    assert!((eye(&h, View3D::Custom1)[1] - y0).abs() < 1e-6, "Shift kept the orbit horizontal: the eye's height is unchanged");
    // A dolly moves the eye along the view (the Dolly slot's tool says towards what); a pan or an
    // orbit would move it across.
    let c0 = views(&h).cam(View3D::Custom1, 640.0, 360.0);
    let forward: [f64; 3] = std::array::from_fn(|i| c0.poi[i] - c0.eye[i]);
    let len = forward.iter().map(|v| v * v).sum::<f64>().sqrt();
    drag_with(&mut h, c, c + egui::vec2(0.0, -40.0), PointerButton::Secondary, Modifiers::ALT, &[], &[]);
    let e1 = eye(&h, View3D::Custom1);
    let along = (0..3).map(|i| (e1[i] - c0.eye[i]) * forward[i] / len).sum::<f64>();
    assert!(along.abs() > 1.0, "Alt + right-drag dollied: the eye moved {along} along the view");
}

#[test]
fn a_locked_view_ignores_navigation_but_layers_still_drag() {
    let (mut h, solid) = harness(4, "aeBlender");
    // A floor layer, so the Top pane sees its face: seen edge-on, the box's handles fold onto the
    // anchor point and a drag there grabs a handle that can't scale, so nothing would move.
    h.state_mut().session.execute("prop.set", json!({"layer": solid, "path": "transform/rotationX", "value": 90.0})).unwrap();
    h.state_mut().session.execute("view.lock", json!({"position": 0, "value": true})).unwrap();
    settle(&mut h);
    let top0 = views(&h).cam(View3D::Top, 640.0, 360.0);
    let c = empty_point(&h, 0);
    drag_with(&mut h, c, c + egui::vec2(30.0, 0.0), PointerButton::Middle, Modifiers::NONE, &[], &[]);
    assert_eq!(views(&h).cam(View3D::Top, 640.0, 360.0), top0);
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    let p0 = pos3(&mut h, solid, "position");
    drag_with(&mut h, a, a + egui::vec2(30.0, 0.0), PointerButton::Primary, Modifiers::NONE, &[], &[]);
    assert_ne!(pos3(&mut h, solid, "position"), p0);
}

#[test]
fn navigating_the_active_camera_view_never_moves_the_camera_layer() {
    let (mut h, _) = harness(1, "aeBlender");
    assert_eq!(views(&h).current, View3D::ActiveCamera);
    let cam = h.state().session.active_comp().unwrap().layers.iter().find(|l| l.is_camera()).unwrap().id.0;
    let p0 = pos3(&mut h, cam, "position");
    let c = empty_point(&h, 3);
    drag_with(&mut h, c, c + egui::vec2(40.0, 0.0), PointerButton::Middle, Modifiers::NONE, &[], &[]);
    assert_eq!(h.state().ui.viewer.pan, [40.0, 0.0], "pan on Active Camera slides the picture");
    assert_eq!(views(&h).current, View3D::ActiveCamera, "still looking through the camera");
    drag_with(&mut h, c, c + egui::vec2(60.0, 0.0), PointerButton::Primary, Modifiers::ALT, &[], &[]);
    assert_eq!(views(&h).current, View3D::Scratch(3), "orbit made this pane's Custom view");
    assert_eq!(pos3(&mut h, cam, "position"), p0, "the camera layer never moved");
}

#[test]
fn the_toolbar_camera_tools_still_move_the_real_camera_unless_locked() {
    let (mut h, _) = harness(1, "aeBlender");
    let cam = h.state().session.active_comp().unwrap().layers.iter().find(|l| l.is_camera()).unwrap().id.0;
    let p0 = pos3(&mut h, cam, "position");
    h.state_mut().ui.tool = Tool::Orbit;
    let c = empty_point(&h, 3);
    drag_with(&mut h, c, c + egui::vec2(40.0, 0.0), PointerButton::Primary, Modifiers::NONE, &[], &[]);
    assert_ne!(pos3(&mut h, cam, "position"), p0, "the Orbit Camera tool moved the camera layer, as in AE");
    assert_eq!(views(&h).current, View3D::ActiveCamera);
    h.state_mut().session.execute("view.lock", json!({"view": "activeCamera", "value": true})).unwrap();
    let p1 = pos3(&mut h, cam, "position");
    drag_with(&mut h, c, c + egui::vec2(40.0, 0.0), PointerButton::Primary, Modifiers::NONE, &[], &[]);
    assert_eq!(pos3(&mut h, cam, "position"), p1, "a locked view blocks the camera tools");
    assert!(h.state().ui.status.contains("locked"), "{}", h.state().ui.status);
}

#[test]
fn orbiting_active_camera_without_a_camera_layer_starts_from_the_default_camera() {
    let (mut h, _) = harness(1, "aeBlender");
    let cam = h.state().session.active_comp().unwrap().layers.iter().find(|l| l.is_camera()).unwrap().id.0;
    h.state_mut().session.execute("edit.clear", json!({"layers": [cam]})).unwrap();
    settle(&mut h);
    let c = empty_point(&h, 3);
    drag_with(&mut h, c, c + egui::vec2(40.0, 0.0), PointerButton::Primary, Modifiers::ALT, &[], &[]);
    assert_eq!(views(&h).current, View3D::Scratch(3));
    assert!(h.state().ui.status.is_empty(), "no error: {}", h.state().ui.status);
    // The toolbar's Orbit Camera tool on Active Camera with no camera layer: today's one-line message.
    h.state_mut().session.execute("view.3d.activeCamera", json!({})).unwrap();
    h.state_mut().ui.tool = Tool::Orbit;
    drag_with(&mut h, c, c + egui::vec2(40.0, 0.0), PointerButton::Primary, Modifiers::NONE, &[], &[]);
    assert!(h.state().ui.status.contains("camera"), "{}", h.state().ui.status);
}

#[test]
fn two_d_comps_are_unchanged() {
    let (mut h, solid) = harness(1, "aeBlender");
    let cam = h.state().session.active_comp().unwrap().layers.iter().find(|l| l.is_camera()).unwrap().id.0;
    h.state_mut().session.execute("edit.clear", json!({"layers": [cam]})).unwrap();
    h.state_mut().session.execute("layer.setSwitch", json!({"layer": solid, "switch": "threeD", "value": false})).unwrap();
    settle(&mut h);
    let o = empty_point(&h, 3);
    drag_with(&mut h, o, o + egui::vec2(60.0, 0.0), PointerButton::Primary, Modifiers::ALT, &[], &[]);
    assert_eq!(views(&h).current, View3D::ActiveCamera, "no 3D: Option-drag on empty space does today's thing, no orbit");
    let c = empty_point(&h, 3);
    drag_with(&mut h, c, c + egui::vec2(30.0, 0.0), PointerButton::Middle, Modifiers::NONE, &[], &[]);
    assert_eq!(h.state().ui.viewer.pan, [30.0, 0.0], "middle-drag pans the picture, as today");
}

/// With the AE + Blender keys Option + right-drag is the dolly gesture wherever it starts: on a
/// locked view it does nothing, even when it starts on a layer (no copy, no move), and says the
/// view is locked.
#[test]
fn option_right_drag_on_a_locked_view_starting_on_a_layer_does_nothing() {
    let (mut h, solid) = harness(1, "aeBlender");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    h.state_mut().session.execute("view.lock", json!({"view": "custom1", "value": true})).unwrap();
    settle(&mut h);
    let n = layer_count(&h);
    let p0 = pos3(&mut h, solid, "position");
    let c0 = views(&h).cam(View3D::Custom1, 640.0, 360.0);
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    drag_with(&mut h, a + egui::vec2(20.0, 20.0), a + egui::vec2(60.0, 20.0), PointerButton::Secondary, Modifiers::ALT, &[], &[]);
    assert_eq!(layer_count(&h), n, "no copy");
    assert_eq!(pos3(&mut h, solid, "position"), p0, "no move");
    assert_eq!(views(&h).cam(View3D::Custom1, 640.0, 360.0), c0, "the view stayed");
    assert_eq!(h.state().ui.status, "This view is locked");
}

/// Turn the harness's comp 2D: no camera layer, the solid not 3D.
fn make_2d(h: &mut Harness<'_, EffectcraftApp>, solid: u64) {
    let cam = h.state().session.active_comp().unwrap().layers.iter().find(|l| l.is_camera()).unwrap().id.0;
    h.state_mut().session.execute("edit.clear", json!({"layers": [cam]})).unwrap();
    h.state_mut().session.execute("layer.setSwitch", json!({"layer": solid, "switch": "threeD", "value": false})).unwrap();
    h.state_mut().session.execute("layer.select", json!({"layers": [solid]})).unwrap();
    assert!(!h.state().session.active_comp().unwrap().has_3d());
    settle(h);
}

/// In a comp with no 3D layer, X, Y and Z pressed during a layer drag are what they are in the
/// official app, under either navigation setting: the drag stays free and each key's shortcut
/// runs (Y picks the Pan Behind tool, Z the Zoom tool).
#[test]
fn in_a_2d_comp_x_y_and_z_during_a_layer_drag_keep_their_shortcuts() {
    for nav in ["aeBlender", "effectcraft"] {
        let (mut h, solid) = harness(1, nav);
        make_2d(&mut h, solid);
        for (key, tool) in [(Key::X, Tool::Selection), (Key::Y, Tool::PanBehind), (Key::Z, Tool::Zoom)] {
            h.state_mut().ui.tool = Tool::Selection;
            h.run_steps(2);
            let a = centre(&h, &format!("viewer.anchor.{solid}"));
            let p0 = pos3(&mut h, solid, "position");
            drag_with(&mut h, a, a + egui::vec2(40.0, 30.0), PointerButton::Primary, Modifiers::NONE, &[], &[key]);
            let p1 = pos3(&mut h, solid, "position");
            assert!((p1[0] - p0[0]).abs() > 5.0 && (p1[1] - p0[1]).abs() > 5.0, "{nav} {key:?}: a free drag: {p0:?} -> {p1:?}");
            assert_eq!(h.state().ui.tool, tool, "{nav} {key:?}: the key's shortcut ran");
        }
    }
}

/// The active pane's accent border is drawn in a comp with 3D layers only: a 2D comp's 4-view
/// layout looks as in the official app.
#[test]
fn a_2d_comp_draws_no_active_pane_border() {
    let (mut h, solid) = harness(4, "aeBlender");
    let border = |h: &Harness<'_, EffectcraftApp>| {
        let [x, y, w, hh] = h.state().auto.find("viewer.pane.3").expect("the active pane").rect;
        let pane = egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, hh));
        let accent = h.state().tokens.accent;
        h.output().shapes.iter().any(|c| match &c.shape {
            egui::Shape::Rect(r) => r.rect.distance_to_pos(pane.min) < 0.5 && (r.rect.max - pane.max).length() < 0.5 && r.stroke.color == accent,
            _ => false,
        })
    };
    assert!(border(&h), "a 3D comp's active pane has its border");
    make_2d(&mut h, solid);
    assert!(!border(&h), "a 2D comp has none");
}

/// X held since before the press is no axis key (DESIGN §7: pressed after the drag starts): the
/// drag stays free. Let go and pressed again during the drag, it keeps the drag on X.
#[test]
fn x_held_before_the_press_leaves_the_drag_free_until_pressed_again() {
    for nav in ["aeBlender", "effectcraft"] {
        let (mut h, solid) = harness(1, nav);
        h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
        settle(&mut h);
        let a = centre(&h, &format!("viewer.anchor.{solid}"));
        let p0 = pos3(&mut h, solid, "position");
        drag_with(&mut h, a, a + egui::vec2(40.0, 25.0), PointerButton::Primary, Modifiers::NONE, &[Key::X], &[]);
        let p1 = pos3(&mut h, solid, "position");
        assert!((p1[0] - p0[0]).abs() > 1.0 && (p1[1] - p0[1]).abs() > 1.0, "{nav}: a free drag: {p0:?} -> {p1:?}");
        // Held from before the press, let go and pressed again mid-drag: on X from then on.
        settle(&mut h);
        let a = centre(&h, &format!("viewer.anchor.{solid}"));
        h.event(egui::Event::PointerMoved(a));
        h.step();
        h.key_down(Key::X);
        h.step();
        h.event(egui::Event::PointerButton { pos: a, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
        h.step();
        for (i, k) in [(1, None), (2, None), (3, Some(false)), (4, Some(true)), (5, None), (6, None)] {
            h.event(egui::Event::PointerMoved(a + egui::vec2(40.0, 25.0) * (i as f32 / 6.0)));
            match k {
                Some(true) => h.key_down(Key::X),
                Some(false) => h.key_up(Key::X),
                None => {}
            }
            h.step();
        }
        h.event(egui::Event::PointerButton { pos: a + egui::vec2(40.0, 25.0), button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
        h.key_up(Key::X);
        h.run_steps(3);
        let p2 = pos3(&mut h, solid, "position");
        assert!((p2[0] - p1[0]).abs() > 1.0 && p2[1..] == p1[1..], "{nav}: on X once pressed again: {p1:?} -> {p2:?}");
    }
}

// ---- beyond the brief: the controller's rulings for this task

/// On the Active Camera view a dolly (Z held for a drag, Alt + right-drag) magnifies the picture,
/// as a pan slides it: the view stays through the camera and the camera layer stays put.
#[test]
fn on_the_active_camera_view_a_dolly_magnifies_the_picture() {
    let (mut h, _) = harness(1, "aeBlender");
    let cam = h.state().session.active_comp().unwrap().layers.iter().find(|l| l.is_camera()).unwrap().id.0;
    let p0 = pos3(&mut h, cam, "position");
    let c = empty_point(&h, 3);
    for (button, mods, keys) in [(PointerButton::Primary, Modifiers::NONE, vec![Key::Z]), (PointerButton::Secondary, Modifiers::ALT, vec![])] {
        h.state_mut().ui.viewer.zoom = None;
        h.state_mut().ui.viewer.pan = [0.0, 0.0];
        h.run_steps(2);
        let fit = effectcraft_ui_egui::panels::viewer::last_fit(&h.ctx);
        drag_with(&mut h, c, c + egui::vec2(0.0, -40.0), button, mods, &keys, &[]);
        let zoom = h.state().ui.viewer.zoom.unwrap_or_else(|| panic!("{button:?}: the picture was magnified"));
        assert!(zoom > fit * 1.05, "{button:?}: dragging up magnifies ({fit} -> {zoom})");
        assert_eq!(views(&h).current, View3D::ActiveCamera, "{button:?}");
        assert_eq!(pos3(&mut h, cam, "position"), p0, "{button:?}: the camera layer never moved");
    }
    assert_eq!(h.state().ui.tool, Tool::Selection, "Z held for a drag did not pick the Zoom tool");
}

/// A locked view ignores every hold-key and mouse-button navigation (they do what they do
/// without the AE + Blender keys; Z held is the Zoom tool's drag, which does nothing).
#[test]
fn a_locked_view_ignores_every_navigation_drag() {
    let (mut h, _) = harness(1, "aeBlender");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    h.state_mut().session.execute("view.lock", json!({"view": "custom1", "value": true})).unwrap();
    settle(&mut h);
    let c0 = views(&h).cam(View3D::Custom1, 640.0, 360.0);
    let c = empty_point(&h, 3);
    for (button, mods, keys) in [
        (PointerButton::Primary, Modifiers::ALT, vec![]),
        (PointerButton::Primary, Modifiers::NONE, vec![Key::Space]),
        (PointerButton::Primary, Modifiers::NONE, vec![Key::Z]),
        (PointerButton::Middle, Modifiers::NONE, vec![]),
        (PointerButton::Middle, Modifiers::ALT, vec![]),
        (PointerButton::Secondary, Modifiers::ALT, vec![]),
    ] {
        drag_with(&mut h, c, c + egui::vec2(30.0, 30.0), button, mods, &keys, &[]);
        assert_eq!(views(&h).cam(View3D::Custom1, 640.0, 360.0), c0, "{button:?} {mods:?} {keys:?}");
        assert_eq!(views(&h).current, View3D::Custom1, "{button:?} {mods:?} {keys:?}");
    }
    assert_eq!(h.state().ui.tool, Tool::Selection, "Z held for a drag did not pick the Zoom tool");
}

/// Hold `button` (with `mods`, the `keys` down before the press) at `from`, move four steps of
/// `step`, run `mid` with the button still down, move four more and release. Returns what `read`
/// gave before the press, at `mid` and after the release.
fn drag_around<T>(
    h: &mut Harness<'_, EffectcraftApp>,
    (from, step): (egui::Pos2, egui::Vec2),
    (button, mods, keys): (PointerButton, Modifiers, &[Key]),
    read: impl Fn(&mut Harness<'_, EffectcraftApp>) -> T,
    mid: impl FnOnce(&mut Harness<'_, EffectcraftApp>),
) -> [T; 3] {
    let key = |h: &Harness<'_, EffectcraftApp>, key: Key, pressed: bool| {
        h.event(egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: mods })
    };
    let start = read(h);
    h.event(egui::Event::PointerMoved(from));
    h.step();
    h.event(egui::Event::ModifiersChanged(mods));
    for k in keys {
        key(h, *k, true);
    }
    h.event(egui::Event::PointerButton { pos: from, button, pressed: true, modifiers: mods });
    h.step();
    for i in 1..=4 {
        h.event(egui::Event::PointerMoved(from + step * i as f32));
        h.step();
    }
    let reached = read(h);
    mid(h);
    for i in 5..=8 {
        h.event(egui::Event::PointerMoved(from + step * i as f32));
        h.step();
    }
    h.event(egui::Event::PointerButton { pos: from + step * 8.0, button, pressed: false, modifiers: mods });
    for k in keys {
        key(h, *k, false);
    }
    h.event(egui::Event::ModifiersChanged(Modifiers::NONE));
    h.step();
    h.run_steps(3);
    [start, reached, read(h)]
}

/// A view locked while a navigation drag is under way (`view.lock` from a script, the button
/// still down) stops that drag: the view stays where the lock found it for the rest of the drag
/// and the status line says why. So for every drag that moves the view: Option + drag, Space, Z,
/// Alt + right-drag, the middle button, a toolbar camera tool, and Z on the Active Camera view,
/// which magnifies its picture.
#[test]
fn locking_a_view_stops_the_navigation_drag_under_way() {
    let step = egui::vec2(6.0, 5.0);
    let lock = |h: &mut Harness<'_, EffectcraftApp>| {
        h.state_mut().session.execute("view.lock", json!({"value": true})).unwrap();
        h.state_mut().ui.status.clear();
    };
    let mut faults = vec![];
    for (name, button, mods, keys, tool) in [
        ("Option + drag", PointerButton::Primary, Modifiers::ALT, vec![], Tool::Selection),
        ("Space + drag", PointerButton::Primary, Modifiers::NONE, vec![Key::Space], Tool::Selection),
        ("Z + drag", PointerButton::Primary, Modifiers::NONE, vec![Key::Z], Tool::Selection),
        ("Alt + right-drag", PointerButton::Secondary, Modifiers::ALT, vec![], Tool::Selection),
        ("middle-drag", PointerButton::Middle, Modifiers::NONE, vec![], Tool::Selection),
        ("the Orbit tool", PointerButton::Primary, Modifiers::NONE, vec![], Tool::Orbit),
    ] {
        let (mut h, _) = harness(1, "aeBlender");
        h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
        h.state_mut().ui.tool = tool;
        settle(&mut h);
        let at = empty_point(&h, 3);
        let cam = |h: &mut Harness<'_, EffectcraftApp>| views(h).cam(View3D::Custom1, 640.0, 360.0);
        let [start, reached, end] = drag_around(&mut h, (at, step), (button, mods, &keys), cam, lock);
        assert_ne!(reached, start, "{name}: unlocked, the drag moves the view");
        if end != reached {
            faults.push(format!("{name}: the view went on moving after the lock"));
        } else if button != PointerButton::Middle && !h.state().ui.status.contains("locked") {
            // (The middle button slides the picture on a locked view, as a press there does.)
            faults.push(format!("{name}: the status line does not say why: {:?}", h.state().ui.status));
        }
    }
    // Z on the Active Camera view magnifies the picture; the toolbar's tool moves the camera layer.
    for (name, keys, tool) in
        [("Z + drag on the Active Camera view", vec![Key::Z], Tool::Selection), ("the Orbit tool on the Active Camera view", vec![], Tool::Orbit)]
    {
        let (mut h, _) = harness(1, "aeBlender");
        h.state_mut().ui.tool = tool;
        h.run_steps(2);
        let camera = h.state().session.active_comp().unwrap().layers.iter().find(|l| l.is_camera()).unwrap().id.0;
        let at = empty_point(&h, 3);
        let seen = move |h: &mut Harness<'_, EffectcraftApp>| (h.state().ui.viewer.zoom, pos3(h, camera, "position"));
        let [start, reached, end] = drag_around(&mut h, (at, step), (PointerButton::Primary, Modifiers::NONE, &keys), seen, lock);
        assert_ne!(reached, start, "{name}: unlocked, the drag moves the view");
        if end != reached {
            faults.push(format!("{name}: the view went on moving after the lock"));
        } else if !h.state().ui.status.contains("locked") {
            faults.push(format!("{name}: the status line does not say why: {:?}", h.state().ui.status));
        }
    }
    assert!(faults.is_empty(), "{faults:#?}");
}

/// Z works like Spacebar with the AE + Blender keys: a tap (released with no drag) still picks the
/// Zoom tool, on its release. With the EffectCraft keys it picks it as it goes down, as before.
#[test]
fn a_z_tap_still_picks_the_zoom_tool() {
    let (mut h, _) = harness(1, "aeBlender");
    h.key_down(Key::Z);
    h.run_steps(2);
    assert_eq!(h.state().ui.tool, Tool::Selection, "held: not yet");
    h.key_up(Key::Z);
    h.run_steps(2);
    assert_eq!(h.state().ui.tool, Tool::Zoom, "tapped");
    let (mut h, _) = harness(1, "effectcraft");
    h.key_down(Key::Z);
    h.run_steps(2);
    assert_eq!(h.state().ui.tool, Tool::Zoom, "as it goes down");
    h.key_up(Key::Z);
    h.run_steps(2);
    assert_eq!(h.state().ui.tool, Tool::Zoom);
}

/// A right-click without movement still opens the viewer's menu; an Alt + right-drag dollies
/// without opening it (DESIGN §6).
#[test]
fn a_right_click_still_opens_the_menu() {
    let (mut h, _) = harness(1, "aeBlender");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    settle(&mut h);
    let c = empty_point(&h, 3);
    let e0 = eye(&h, View3D::Custom1);
    drag_with(&mut h, c, c + egui::vec2(0.0, -40.0), PointerButton::Secondary, Modifiers::ALT, &[], &[]);
    assert_ne!(eye(&h, View3D::Custom1), e0, "dollied");
    assert!(h.state().auto.find("viewer.context.settings").is_none(), "a drag opens no menu");
    let e1 = eye(&h, View3D::Custom1);
    // (Press and release one frame apart: a frame is a quarter second here, and a press held
    // longer than egui's click time is a drag.)
    for pressed in [true, false] {
        h.input_mut().events.push(egui::Event::PointerMoved(c));
        h.input_mut().events.push(egui::Event::PointerButton { pos: c, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE });
        h.step();
    }
    h.run_steps(3);
    assert!(h.state().auto.find("viewer.context.settings").is_some(), "a right-click opens the menu");
    assert_eq!(eye(&h, View3D::Custom1), e1, "and moves nothing");
}

/// The lock blocks the toolbar's camera tools with the EffectCraft keys too (DESIGN §8), once per
/// press.
#[test]
fn a_locked_view_blocks_the_camera_tools_with_the_effectcraft_keys_too() {
    let (mut h, _) = harness(1, "effectcraft");
    let cam = h.state().session.active_comp().unwrap().layers.iter().find(|l| l.is_camera()).unwrap().id.0;
    h.state_mut().session.execute("view.lock", json!({"view": "activeCamera", "value": true})).unwrap();
    let p0 = pos3(&mut h, cam, "position");
    h.state_mut().ui.tool = Tool::Dolly;
    let c = empty_point(&h, 3);
    drag_with(&mut h, c, c + egui::vec2(0.0, 40.0), PointerButton::Primary, Modifiers::NONE, &[], &[]);
    assert_eq!(pos3(&mut h, cam, "position"), p0);
    assert!(h.state().ui.status.contains("locked"), "{}", h.state().ui.status);
}

/// Z held for a drag is the Zoom tool held from the press on, as Spacebar is the Hand tool: with
/// the Type tool the press starts no text layer, and the drag dollies.
#[test]
fn z_held_with_the_type_tool_dollies_and_makes_no_text_layer() {
    let (mut h, _) = harness(1, "aeBlender");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    settle(&mut h);
    h.state_mut().ui.tool = Tool::Type;
    h.run_steps(2);
    let (n, e0) = (layer_count(&h), eye(&h, View3D::Custom1));
    let c = empty_point(&h, 3);
    drag_with(&mut h, c, c + egui::vec2(0.0, 40.0), PointerButton::Primary, Modifiers::NONE, &[Key::Z], &[]);
    assert_ne!(eye(&h, View3D::Custom1), e0, "dollied");
    assert_eq!(layer_count(&h), n, "no text layer");
    assert!(h.state().session.state.text_edit.is_none(), "no text editing");
}

/// … and with the Pen tool the press places no vertex: no mask, no shape path, nothing to undo.
#[test]
fn z_held_with_the_pen_tool_dollies_and_adds_no_mask() {
    let (mut h, solid) = harness(1, "aeBlender");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    settle(&mut h);
    h.state_mut().ui.tool = Tool::Pen;
    h.run_steps(2);
    let (n, masks, undo, e0) = (layer_count(&h), mask_count(&h, solid), h.state().session.history.undo.len(), eye(&h, View3D::Custom1));
    let c = empty_point(&h, 3);
    drag_with(&mut h, c, c + egui::vec2(0.0, 40.0), PointerButton::Primary, Modifiers::NONE, &[Key::Z], &[]);
    assert_ne!(eye(&h, View3D::Custom1), e0, "dollied");
    assert_eq!(layer_count(&h), n, "no shape layer");
    assert_eq!(mask_count(&h, solid), masks, "no mask on the selected layer");
    assert_eq!(h.state().session.history.undo.len(), undo, "nothing to undo");
}

/// A wheel notch (`unit` lines, source Wheel) or a trackpad swipe (`unit` points, source Trackpad)
/// at `at`, with `mods` held.
fn wheel(h: &mut Harness<'_, EffectcraftApp>, at: egui::Pos2, delta: egui::Vec2, unit: egui::MouseWheelUnit, source_trackpad: bool, mods: Modifiers) {
    h.event(egui::Event::PointerMoved(at));
    h.step();
    h.event(egui::Event::MouseWheel {
        unit,
        delta,
        modifiers: mods,
        // egui only takes a scroll's delta from a Move event.
        phase: egui::TouchPhase::Move,
        source: if source_trackpad { egui::MouseWheelSource::Trackpad } else { egui::MouseWheelSource::Wheel },
    });
    // egui spreads a scroll over the frames that follow it.
    h.run_steps(30);
}

fn dist(c: &effectcraft_render::three_d::ViewCam) -> f64 {
    (0..3).map(|i| (c.eye[i] - c.poi[i]).powi(2)).sum::<f64>().sqrt()
}

#[test]
fn wheel_dollies_and_swipe_orbits_the_pane_under_the_pointer() {
    let (mut h, _) = harness(4, "aeBlender");
    h.state_mut().session.execute("view.setPaneView", json!({"position": 1, "view": "custom1"})).unwrap();
    settle(&mut h);
    let over = centre(&h, "viewer.pane.1");
    let d0 = views(&h).cam(View3D::Custom1, 640.0, 360.0);
    wheel(&mut h, over, egui::vec2(0.0, 3.0), egui::MouseWheelUnit::Line, false, Modifiers::NONE);
    let d1 = views(&h).cam(View3D::Custom1, 640.0, 360.0);
    assert_ne!(d1.eye, d0.eye, "wheel dollied the side pane");
    assert_eq!(views(&h).active(), 3, "without activating it");
    wheel(&mut h, over, egui::vec2(40.0, 0.0), egui::MouseWheelUnit::Point, true, Modifiers::NONE);
    let d2 = views(&h).cam(View3D::Custom1, 640.0, 360.0);
    assert!((dist(&d2) - dist(&d1)).abs() < 1e-6 && d2.eye != d1.eye, "swipe orbits at the same distance");
}

#[test]
fn a_swipe_orbits_every_view_and_momentum_does_nothing() {
    let (mut h, _) = harness(4, "aeBlender");
    let over = centre(&h, "viewer.pane.0");
    let start = views(&h).cam(View3D::Top, 640.0, 360.0);
    wheel(&mut h, over, egui::vec2(0.0, 30.0), egui::MouseWheelUnit::Point, true, Modifiers::SHIFT);
    assert_eq!(views(&h).view_at(0), View3D::Top, "Shift + swipe pans: still Top");
    let top = views(&h).cam(View3D::Top, 640.0, 360.0);
    assert_ne!(top, start, "Shift + swipe panned Top");
    // The swipe was vertical: the pan is too (egui's own scroll turns it sideways under Shift).
    assert!((top.eye[0] - start.eye[0]).abs() < 1e-6 && (top.eye[2] - start.eye[2]).abs() > 1.0, "{start:?} -> {top:?}");
    wheel(&mut h, over, egui::vec2(40.0, 0.0), egui::MouseWheelUnit::Point, true, Modifiers::NONE);
    assert_eq!(views(&h).view_at(0), View3D::Scratch(0), "a swipe orbits Top into this pane's Custom view");
    assert_eq!(views(&h).cam(View3D::Top, 640.0, 360.0).eye, top.eye, "Top itself keeps its angle");
    // Let the swipe's own smoothing finish first.
    let c0 = views(&h).cam(View3D::Scratch(0), 640.0, 360.0);
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(40.0, 0.0),
        modifiers: Modifiers::NONE,
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Momentum,
    });
    h.run_steps(30);
    assert_eq!(views(&h).cam(View3D::Scratch(0), 640.0, 360.0), c0, "momentum after the fingers lift is ignored");
}

#[test]
fn on_the_active_camera_view_the_wheel_magnifies_and_a_swipe_makes_a_custom_view() {
    let (mut h, _) = harness(1, "aeBlender");
    let cam = h.state().session.active_comp().unwrap().layers.iter().find(|l| l.is_camera()).unwrap().id.0;
    let p0 = pos3(&mut h, cam, "position");
    let over = centre(&h, "viewer.pane.3");
    wheel(&mut h, over, egui::vec2(0.0, 3.0), egui::MouseWheelUnit::Line, false, Modifiers::NONE);
    assert!(h.state().ui.viewer.zoom.is_some(), "the wheel magnified the picture");
    assert_eq!(views(&h).current, View3D::ActiveCamera);
    wheel(&mut h, over, egui::vec2(40.0, 0.0), egui::MouseWheelUnit::Point, true, Modifiers::NONE);
    assert_eq!(views(&h).current, View3D::Scratch(3));
    assert_eq!(pos3(&mut h, cam, "position"), p0, "the camera layer never moved");
}

/// On the Active Camera view a pinch is the picture's, also in a frame where a swipe's momentum is
/// still arriving: the momentum moves nothing and the pinch magnifies the picture. Breaks if
/// `navigate::scroll_nav` using up the momentum also keeps the pinch from the picture.
#[test]
fn on_the_active_camera_view_a_pinch_during_a_swipe_s_momentum_magnifies_the_picture() {
    let (mut h, _) = harness(1, "aeBlender");
    let over = centre(&h, "viewer.pane.3");
    h.event(egui::Event::PointerMoved(over));
    h.step();
    let before = views(&h);
    h.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(40.0, 0.0),
        modifiers: Modifiers::NONE,
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Momentum,
    });
    h.input_mut().events.push(egui::Event::Zoom(1.25));
    h.run_steps(3);
    assert!(h.state().ui.viewer.zoom.is_some(), "the pinch magnified the picture");
    assert_eq!(views(&h), before, "the momentum moved no 3D view");
}

/// On the Active Camera view a Shift + swipe slides the picture and an Alt + swipe magnifies it.
/// Their momentum after the fingers lift, with the key still held, is no new gesture: it moves
/// the picture no further, as momentum moves nothing on the other views. Breaks if
/// `navigate::scroll_nav` leaves a tail's pan or zoom to the picture on the Active Camera view.
#[test]
fn on_the_active_camera_view_a_modified_swipe_s_momentum_moves_nothing() {
    let (mut h, _) = harness(1, "aeBlender");
    let over = centre(&h, "viewer.pane.3");
    h.event(egui::Event::PointerMoved(over));
    h.step();
    let scroll = |h: &mut Harness<'_, EffectcraftApp>, delta: egui::Vec2, source: egui::MouseWheelSource, mods: Modifiers| {
        h.input_mut().events.push(egui::Event::ModifiersChanged(mods));
        h.input_mut().events.push(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta, modifiers: mods, phase: egui::TouchPhase::Move, source });
        // egui spreads a scroll over the frames that follow it.
        h.run_steps(30);
    };
    scroll(&mut h, egui::vec2(40.0, 0.0), egui::MouseWheelSource::Trackpad, Modifiers::SHIFT);
    let pan = h.state().ui.viewer.pan;
    assert_ne!(pan, [0.0, 0.0], "Shift + swipe slid the picture");
    scroll(&mut h, egui::vec2(40.0, 0.0), egui::MouseWheelSource::Momentum, Modifiers::SHIFT);
    assert_eq!(h.state().ui.viewer.pan, pan, "its momentum with Shift held slid it no further");
    scroll(&mut h, egui::vec2(0.0, 40.0), egui::MouseWheelSource::Trackpad, Modifiers::ALT);
    let picture = (h.state().ui.viewer.zoom, h.state().ui.viewer.pan);
    assert!(picture.0.is_some(), "Alt + swipe magnified the picture");
    scroll(&mut h, egui::vec2(0.0, 40.0), egui::MouseWheelSource::Momentum, Modifiers::ALT);
    assert_eq!((h.state().ui.viewer.zoom, h.state().ui.viewer.pan), picture, "its momentum with Alt held magnified it no further");
    assert_eq!(views(&h).current, View3D::ActiveCamera, "still looking through the camera");
}

#[test]
fn a_locked_view_and_the_default_setting_keep_todays_scroll() {
    let (mut h, _) = harness(4, "aeBlender");
    h.state_mut().session.execute("view.setPaneView", json!({"position": 1, "view": "custom1"})).unwrap();
    h.state_mut().session.execute("view.lock", json!({"position": 1, "value": true})).unwrap();
    settle(&mut h);
    let over = centre(&h, "viewer.pane.1");
    let before = views(&h).cam(View3D::Custom1, 640.0, 360.0);
    wheel(&mut h, over, egui::vec2(0.0, 3.0), egui::MouseWheelUnit::Line, false, Modifiers::NONE);
    assert_eq!(views(&h).cam(View3D::Custom1, 640.0, 360.0), before, "a locked view ignores the wheel");
    let (mut h, _) = harness(4, "effectcraft");
    let over = centre(&h, "viewer.pane.1");
    let before = views(&h).cam(views(&h).view_at(1), 640.0, 360.0);
    wheel(&mut h, over, egui::vec2(0.0, 3.0), egui::MouseWheelUnit::Line, false, Modifiers::NONE);
    assert_eq!(views(&h).cam(views(&h).view_at(1), 640.0, 360.0), before, "the default setting leaves side panes alone");
    let active = centre(&h, "viewer.pane.3");
    wheel(&mut h, active, egui::vec2(0.0, 3.0), egui::MouseWheelUnit::Line, false, Modifiers::NONE);
    assert!(h.state().ui.viewer.zoom.is_some(), "and the active pane zooms its picture");
}

#[test]
fn holding_x_keeps_a_layer_drag_on_world_x() {
    for nav in ["aeBlender", "effectcraft"] {
        let (mut h, solid) = harness(1, nav);
        h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
        settle(&mut h);
        let a = centre(&h, &format!("viewer.anchor.{solid}"));
        let p0 = pos3(&mut h, solid, "position");
        drag_with(&mut h, a, a + egui::vec2(40.0, 25.0), PointerButton::Primary, Modifiers::NONE, &[], &[Key::X]);
        let p1 = pos3(&mut h, solid, "position");
        assert!((p1[0] - p0[0]).abs() > 5.0, "{nav}: moved along X: {p0:?} {p1:?}");
        assert_eq!(&p1[1..], &p0[1..], "{nav}: only X changed");
        assert_ne!(h.state().ui.tool, Tool::PanBehind, "{nav}: X ran no shortcut");
        // One merged undo step per drag.
        h.state_mut().session.execute("edit.undo", json!({})).unwrap();
        assert_eq!(pos3(&mut h, solid, "position"), p0, "{nav}: one undo step");
    }
}

#[test]
fn holding_z_moves_a_layer_in_depth_and_y_only_in_y() {
    let (mut h, solid) = harness(1, "aeBlender");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    settle(&mut h);
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    let p0 = pos3(&mut h, solid, "position");
    drag_with(&mut h, a, a + egui::vec2(30.0, 40.0), PointerButton::Primary, Modifiers::NONE, &[], &[Key::Z]);
    let p1 = pos3(&mut h, solid, "position");
    assert!((p1[2] - p0[2]).abs() > 1.0, "moved in depth: {p0:?} {p1:?}");
    assert_eq!((p1[0], p1[1]), (p0[0], p0[1]), "only Z changed");
    assert_eq!(h.state().ui.tool, Tool::Selection, "Z mid-drag is no Zoom tool");
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    drag_with(&mut h, a, a + egui::vec2(30.0, 40.0), PointerButton::Primary, Modifiers::NONE, &[], &[Key::Y]);
    let p2 = pos3(&mut h, solid, "position");
    assert!((p2[1] - p1[1]).abs() > 1.0, "moved in Y");
    assert_eq!((p2[0], p2[2]), (p1[0], p1[2]), "only Y changed");
}

/// The input of the frame a layer drag starts in can bring the pointer's move past the drag
/// distance and then an axis key. The key keeps that drag on its axis too and runs no shortcut (Y
/// would pick the Pan Behind tool, Z the Zoom tool). Breaks if the shortcuts look for a running
/// layer drag before the viewer has started it in that frame.
#[test]
fn an_axis_key_that_arrives_after_the_move_that_starts_the_drag_keeps_it_on_its_axis() {
    for nav in ["effectcraft", "aeBlender"] {
        let (mut h, solid) = harness(1, nav);
        h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
        settle(&mut h);
        for (key, moved) in [(Key::Y, 1), (Key::Z, 2)] {
            h.state_mut().ui.tool = Tool::Selection;
            settle(&mut h);
            // On the layer, away from the gizmo's arrows at its anchor point.
            let a = centre(&h, &format!("viewer.anchor.{solid}")) + egui::vec2(-50.0, -50.0);
            let (p0, a0) = (pos3(&mut h, solid, "position"), pos3(&mut h, solid, "anchor"));
            // The first of the eight moves (about 12 points) is past the drag distance: the drag
            // starts in its frame, whose input then has the key (pushed into one frame's input:
            // `Harness::event` gives each event a frame of its own).
            let to = a + egui::vec2(80.0, 50.0);
            let press =
                |pressed: bool, pos: egui::Pos2| egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            let key_event = |pressed: bool| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
            h.input_mut().events.push(egui::Event::PointerMoved(a));
            h.step();
            h.input_mut().events.push(press(true, a));
            h.step();
            for i in 1..=8 {
                h.input_mut().events.push(egui::Event::PointerMoved(a + (to - a) * (i as f32 / 8.0)));
                if i == 1 {
                    h.input_mut().events.push(key_event(true));
                }
                h.step();
            }
            h.input_mut().events.push(press(false, to));
            h.step();
            h.input_mut().events.push(key_event(false));
            h.run_steps(4);
            assert_eq!(h.state().ui.tool, Tool::Selection, "{nav} {key:?} ran no shortcut in the drag's first frame");
            assert_eq!(pos3(&mut h, solid, "anchor"), a0, "{nav} {key:?}: the anchor point stays");
            let p1 = pos3(&mut h, solid, "position");
            for i in 0..3 {
                if i == moved {
                    assert!((p1[i] - p0[i]).abs() > 1.0, "{nav} {key:?} moved the layer along world axis {i}: {p0:?} -> {p1:?}");
                } else {
                    assert!((p1[i] - p0[i]).abs() < 1e-6, "{nav} {key:?} left world axis {i} alone: {p0:?} -> {p1:?}");
                }
            }
        }
    }
}

/// Y pressed while the button is held still on a layer, so no drag starts, still picks its tool:
/// a key held back until the viewer has had its frame runs its shortcut then. Breaks if a key held
/// back that way is dropped.
#[test]
fn an_axis_key_with_the_button_held_still_runs_its_shortcut() {
    let (mut h, solid) = harness(1, "effectcraft");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    settle(&mut h);
    let a = centre(&h, &format!("viewer.anchor.{solid}")) + egui::vec2(-50.0, -50.0);
    h.event(egui::Event::PointerMoved(a));
    h.step();
    h.event(egui::Event::PointerButton { pos: a, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.step();
    h.event(egui::Event::Key { key: Key::Y, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
    h.step();
    assert_eq!(h.state().ui.tool, Tool::PanBehind, "Y picked its tool with the button held");
    h.event(egui::Event::Key { key: Key::Y, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::NONE });
    h.event(egui::Event::PointerButton { pos: a, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.step();
}

/// Keys that arrive in one frame run in the order they were pressed, though an axis key among them
/// waits for the viewer: with the button held still, Y then V ends on the Selection tool and V then
/// Y on Pan Behind. In the frame that starts a drag the axis key keeps that drag on its axis and
/// the key after it still runs. Breaks if only the axis key waits.
#[test]
fn a_key_pressed_after_a_waiting_axis_key_runs_after_it() {
    let (mut h, solid) = harness(1, "effectcraft");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    let key = |key: Key, pressed: bool| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
    let button = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    let (y, v) = (Key::Y, Key::V);
    for (move_by, keys, start, end) in [
        (0.0, [y, v], Tool::Hand, Tool::Selection),
        (0.0, [v, y], Tool::Hand, Tool::PanBehind),
        (40.0, [y, v], Tool::Selection, Tool::Selection),
        (40.0, [y, Key::H], Tool::Selection, Tool::Hand),
    ] {
        h.state_mut().ui.tool = Tool::Selection;
        settle(&mut h);
        let at = centre(&h, &format!("viewer.anchor.{solid}")) + egui::vec2(-50.0, -50.0);
        let p0 = pos3(&mut h, solid, "position");
        h.event(egui::Event::PointerMoved(at));
        h.step();
        h.event(button(at, true));
        h.step();
        h.state_mut().ui.tool = start;
        let to = at + egui::vec2(move_by, move_by);
        h.input_mut().events.extend([egui::Event::PointerMoved(to), key(keys[0], true), key(keys[1], true)]);
        h.step();
        assert_eq!(h.state().ui.tool, end, "moved {move_by}: {keys:?}");
        h.event(button(to, false));
        h.step();
        h.input_mut().events.extend(keys.map(|k| key(k, false)));
        h.run_steps(3);
        let p1 = pos3(&mut h, solid, "position");
        assert!((p1[0] - p0[0]).abs() < 1e-6, "moved {move_by}, {keys:?}: no drag, or one kept on Y: {p0:?} -> {p1:?}");
        assert_eq!((p1[1] - p0[1]).abs() > 1.0, move_by > 0.0, "moved {move_by}, {keys:?}: {p0:?} -> {p1:?}");
    }
}

#[test]
fn z_tap_still_picks_the_zoom_tool_and_f_frames_the_pane_under_the_pointer() {
    let (mut h, _) = harness(4, "aeBlender");
    h.event(egui::Event::PointerMoved(centre(&h, "viewer.pane.1")));
    h.key_press(Key::Z);
    h.run_steps(2);
    assert_eq!(h.state().ui.tool, Tool::Zoom);
    h.state_mut().ui.tool = Tool::Selection;
    let f0 = views(&h).cam(View3D::Front, 640.0, 360.0);
    h.key_press(Key::F);
    h.run_steps(2);
    assert_ne!(views(&h).cam(View3D::Front, 640.0, 360.0), f0, "F framed the Front pane under the pointer");
}

#[test]
fn f_on_the_active_camera_view_frames_in_a_custom_view_and_a_locked_view_says_so() {
    let (mut h, solid) = harness(1, "aeBlender");
    settle(&mut h);
    let cam = h.state().session.active_comp().unwrap().layers.iter().find(|l| l.is_camera()).unwrap().id.0;
    let c0 = pos3(&mut h, cam, "position");
    h.event(egui::Event::PointerMoved(centre(&h, &format!("viewer.anchor.{solid}"))));
    h.key_press(Key::F);
    h.run_steps(2);
    assert_eq!(pos3(&mut h, cam, "position"), c0, "the camera layer stayed");
    assert!(!matches!(views(&h).current, View3D::ActiveCamera), "framed in the pane's Custom view");
    h.state_mut().session.execute("view.3d.front", json!({})).unwrap();
    h.state_mut().session.execute("view.lock", json!({"value": true})).unwrap();
    settle(&mut h);
    let f0 = views(&h).cam(View3D::Front, 640.0, 360.0);
    h.event(egui::Event::PointerMoved(centre(&h, &format!("viewer.anchor.{solid}"))));
    h.key_press(Key::F);
    h.run_steps(2);
    assert_eq!(views(&h).cam(View3D::Front, 640.0, 360.0), f0, "locked: not framed");
    assert_eq!(h.state().ui.status, "This view is locked");
}

#[test]
fn f_keeps_today_s_meaning_with_the_effectcraft_keys() {
    let (mut h, _) = harness(4, "effectcraft");
    h.event(egui::Event::PointerMoved(centre(&h, "viewer.pane.1")));
    let f0 = views(&h).cam(View3D::Front, 640.0, 360.0);
    h.key_press(Key::F);
    h.run_steps(2);
    assert_eq!(views(&h).cam(View3D::Front, 640.0, 360.0), f0);
}

#[test]
fn typing_never_navigates() {
    let (mut h, _) = harness(1, "aeBlender");
    h.state_mut().session.execute("layer.newText", json!({"text": "Hi"})).unwrap();
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    settle(&mut h);
    let l = h.state().session.state.selected_layers[0].0;
    h.state_mut().session.execute("text.edit", json!({"layer": l})).unwrap();
    h.run_steps(2);
    let at = centre(&h, &format!("viewer.anchor.{}", h.state().session.state.selected_layers[0].0));
    h.event(egui::Event::PointerMoved(at));
    let c0 = views(&h).cam(View3D::Custom1, 640.0, 360.0);
    for k in [Key::Z, Key::F, Key::X] {
        h.key_press(k);
    }
    h.run_steps(2);
    assert_eq!(views(&h).cam(View3D::Custom1, 640.0, 360.0), c0);
    assert_ne!(h.state().ui.tool, Tool::Zoom);
}

/// A Z release lost to a window-focus change, or a Cmd+Z, must not leave the tap armed.
#[test]
fn a_stale_z_tap_never_picks_the_zoom_tool_later() {
    let cmd_z = |h: &mut Harness<'_, EffectcraftApp>| {
        h.event(egui::Event::ModifiersChanged(Modifiers::COMMAND));
        h.event(egui::Event::Key { key: Key::Z, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND });
        h.step();
        h.event(egui::Event::ModifiersChanged(Modifiers::NONE));
        h.event(egui::Event::Key { key: Key::Z, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::NONE });
        h.run_steps(2);
    };
    let (mut h, _) = harness(1, "aeBlender");
    h.key_down(Key::Z);
    h.run_steps(2);
    h.event(egui::Event::WindowFocused(false));
    h.run_steps(2);
    cmd_z(&mut h);
    assert_eq!(h.state().ui.tool, Tool::Selection, "focus lost");
    // A menu opens while Z is down and swallows its release.
    let (mut h, _) = harness(1, "aeBlender");
    h.key_down(Key::Z);
    h.run_steps(2);
    crate::ui_multiview::click_id(&mut h, "menu.Edit");
    h.key_up(Key::Z);
    h.run_steps(2);
    h.key_press(Key::Escape);
    h.run_steps(2);
    cmd_z(&mut h);
    assert_eq!(h.state().ui.tool, Tool::Selection, "menu open");
}

fn front_cam(h: &Harness<'_, EffectcraftApp>) -> effectcraft_render::three_d::ViewCam {
    views(h).cam(View3D::Front, 640.0, 360.0)
}

/// F over another panel is that panel's (After Effects: Reveal Mask Feather), not the viewer's.
#[test]
fn f_over_another_panel_does_not_frame() {
    let (mut h, _) = harness(4, "aeBlender");
    let f0 = front_cam(&h);
    let other = h.state().auto.query("timeline.").into_iter().next().map(|e| egui::pos2(e.rect[0] + 2.0, e.rect[1] + 2.0));
    let at = other.unwrap_or(egui::pos2(2.0, 990.0));
    h.event(egui::Event::PointerMoved(at));
    h.key_press(Key::F);
    h.run_steps(2);
    assert_eq!(front_cam(&h), f0);
}

/// Once the viewer is no longer drawn its old rectangles frame nothing.
#[test]
fn f_over_the_old_viewer_rectangle_does_not_frame_once_it_is_closed() {
    let (mut h, _) = harness(4, "aeBlender");
    let at = centre(&h, "viewer.pane.1");
    let f0 = front_cam(&h);
    let ctx = egui::Context::default();
    effectcraft_ui_egui::menus::invoke(h.state_mut(), &ctx, "window.panel.close", json!({"panel": "Composition"})).unwrap();
    h.run_steps(6);
    h.event(egui::Event::PointerMoved(at));
    h.key_press(Key::F);
    h.run_steps(2);
    assert_eq!(front_cam(&h), f0);
}

/// A trackpad swipe of `delta` points at `at` with `mods` held: the fingers' own events, or
/// (`momentum`) the tail the system sends after they lift.
fn swipe(h: &mut Harness<'_, EffectcraftApp>, at: egui::Pos2, delta: egui::Vec2, momentum: bool, mods: Modifiers) {
    h.event(egui::Event::PointerMoved(at));
    h.step();
    h.event(egui::Event::ModifiersChanged(mods));
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta,
        modifiers: mods,
        // egui only takes a scroll's delta from a Move event.
        phase: egui::TouchPhase::Move,
        source: if momentum { egui::MouseWheelSource::Momentum } else { egui::MouseWheelSource::Trackpad },
    });
    // egui spreads a scroll over the frames that follow it.
    h.run_steps(30);
    h.event(egui::Event::ModifiersChanged(Modifiers::NONE));
    h.step();
}

/// Alt turns a trackpad swipe into a dolly. Its momentum after the fingers lift is the swipe's
/// tail, not a new gesture: it moves neither the view nor the picture. A pinch after it is a new
/// gesture and still dollies. Breaks if `navigate::scroll_nav` checks momentum only for the pan
/// part of a scroll, or drops every zoom once a swipe has ended in momentum.
#[test]
fn alt_swipe_momentum_moves_nothing_and_a_later_pinch_still_dollies() {
    let (mut h, _) = harness(1, "aeBlender");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    settle(&mut h);
    let over = centre(&h, "viewer.pane.3");
    let cam = |h: &Harness<'_, EffectcraftApp>| views(h).cam(View3D::Custom1, 640.0, 360.0);
    let c0 = cam(&h);
    swipe(&mut h, over, egui::vec2(0.0, 40.0), false, Modifiers::ALT);
    let c1 = cam(&h);
    assert_ne!(dist(&c1), dist(&c0), "Alt + swipe dollies");
    swipe(&mut h, over, egui::vec2(0.0, 40.0), true, Modifiers::ALT);
    assert_eq!(cam(&h), c1, "its momentum moves nothing");
    assert_eq!((h.state().ui.viewer.zoom, h.state().ui.viewer.pan), (None, [0.0, 0.0]), "the flat picture stayed");
    h.event(egui::Event::Zoom(1.25));
    h.run_steps(3);
    assert!(dist(&cam(&h)) < dist(&c1), "a pinch after the momentum dollies in");
}

/// Z held is the Zoom tool held for a click as for a drag: the click magnifies the picture and the
/// selected tool's click does not run, as with the default setting (where Z picks the Zoom tool as
/// it goes down). Breaks if the viewer's click runs the selected tool while Z is held from before
/// the press.
#[test]
fn a_click_with_z_held_is_the_zoom_tool_s_click() {
    for nav in ["aeBlender", "effectcraft"] {
        let (mut h, _) = harness(1, nav);
        h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
        h.state_mut().ui.viewer.zoom = Some(0.5);
        settle(&mut h);
        let at = centre(&h, "viewer.comp");
        // A press and its release in the next frame, with `keys` held from before the press.
        let click = |h: &mut Harness<'_, EffectcraftApp>, keys: &[Key]| {
            let key = |key, pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
            let button = |pressed| egui::Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            h.state_mut().session.execute("layer.select", json!({"layers": []})).unwrap();
            h.state_mut().ui.tool = Tool::Selection;
            h.run_steps(2);
            h.event(egui::Event::PointerMoved(at));
            h.step();
            for k in keys {
                h.event(key(*k, true));
            }
            h.event(button(true));
            h.step();
            h.event(button(false));
            h.step();
            for k in keys {
                h.event(key(*k, false));
            }
            h.run_steps(3);
        };
        click(&mut h, &[]);
        assert!(!h.state().session.state.selected_layers.is_empty(), "{nav}: a plain click there is the Selection tool's and picks the layer");
        assert_eq!(h.state().ui.viewer.zoom, Some(0.5), "{nav}: and magnifies nothing");
        click(&mut h, &[Key::Z]);
        assert!(h.state().session.state.selected_layers.is_empty(), "{nav}: with Z held the click is not the Selection tool's");
        assert!(h.state().ui.viewer.zoom.is_some_and(|z| z > 0.5), "{nav}: it magnifies the picture: {:?}", h.state().ui.viewer.zoom);
    }
}

/// Z held with Cmd (an Undo chord not yet let go) is no Zoom tool held: the press is the selected
/// tool's and so is its drag, which must not turn into a dolly once it starts moving. Breaks if
/// the press-time Z latch (`navigate::note_press`) stops excluding Cmd / Ctrl while
/// `zoom_key_held` still does.
#[test]
fn z_held_with_cmd_leaves_the_press_and_its_drag_to_the_tool() {
    let (mut h, solid) = harness(1, "aeBlender");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    settle(&mut h);
    h.state_mut().ui.tool = Tool::Pen;
    let z = |pressed, modifiers| egui::Event::Key { key: Key::Z, physical_key: None, pressed, repeat: false, modifiers };
    h.event(egui::Event::ModifiersChanged(Modifiers::COMMAND));
    h.event(z(true, Modifiers::COMMAND));
    h.run_steps(2);
    // Whatever the chord itself did (Undo), the view is still a 3D comp's Custom View 1.
    assert!(h.state().session.active_comp().unwrap().has_3d() && views(&h).current == View3D::Custom1, "still navigable");
    // The Pen's press starts a path: a mask on the selected layer, or a new shape layer.
    let (made, e0) = (layer_count(&h) + mask_count(&h, solid), eye(&h, View3D::Custom1));
    let c = empty_point(&h, 3);
    drag_with(&mut h, c, c + egui::vec2(0.0, 40.0), PointerButton::Primary, Modifiers::COMMAND, &[], &[]);
    h.event(z(false, Modifiers::NONE));
    h.run_steps(2);
    assert!(layer_count(&h) + mask_count(&h, solid) > made, "the press was the Pen's");
    assert_eq!(eye(&h, View3D::Custom1), e0, "the Pen's drag did not dolly the view");
}

/// A Z tap completed on its release still knows which key it was, so a shortcut bound to the
/// key's position (`Physical+Z`, with none bound to its name) runs on the tap as it ran on the
/// press before. Breaks if the release that completes the tap reaches the shortcuts without its
/// physical key.
#[test]
fn a_z_tap_runs_a_shortcut_bound_to_the_key_s_position() {
    let z = |pressed| egui::Event::Key { key: Key::Z, physical_key: Some(Key::Z), pressed, repeat: false, modifiers: Modifiers::NONE };
    for nav in ["effectcraft", "aeBlender"] {
        let (mut h, _) = harness(1, nav);
        h.state_mut().session.execute("shortcuts.set", json!({"command": "tool.zoom", "keys": "Physical+Z"})).unwrap();
        h.run_steps(2);
        h.event(z(true));
        h.run_steps(2);
        // The default setting runs it as the key goes down: the binding itself works.
        assert_eq!(h.state().ui.tool == Tool::Zoom, nav == "effectcraft", "{nav}: down");
        h.event(z(false));
        h.run_steps(2);
        assert_eq!(h.state().ui.tool, Tool::Zoom, "{nav}: tapped");
    }
}

/// A tap's release that never reached the shortcuts (here: it came with the Escape that closed a
/// dialog) must not stay armed through a later plain Z press that is no tap: that press's shortcut
/// would run again on its release.
#[test]
fn a_z_release_lost_to_a_dialog_never_runs_a_later_shortcut_twice() {
    let (mut h, _) = harness(1, "aeBlender");
    let z = |pressed| egui::Event::Key { key: Key::Z, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
    h.event(z(true));
    h.run_steps(2);
    let ctx = h.ctx.clone();
    effectcraft_ui_egui::menus::invoke(h.state_mut(), &ctx, "layer.newCamera", json!({})).unwrap();
    // Escape and the release in one frame (`event` would give each its own): the shortcuts stop at
    // the Escape, so the release is lost.
    let escape = egui::Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
    h.input_mut().events.extend([escape, z(false)]);
    h.run_steps(3);
    assert!(h.state().dialog.is_none(), "Escape closed the dialog");
    h.state_mut().session.execute("prefs.set", json!({"key": "threeD.navigation", "value": "effectcraft"})).unwrap();
    // Duplicate makes one more layer each time it runs.
    h.state_mut().session.execute("shortcuts.set", json!({"command": "edit.duplicate", "keys": "Z"})).unwrap();
    h.run_steps(2);
    let n = layer_count(&h);
    h.event(z(true));
    h.run_steps(2);
    assert_eq!(layer_count(&h), n + 1, "the press runs the shortcut");
    h.event(z(false));
    h.run_steps(2);
    assert_eq!(layer_count(&h), n + 1, "the release runs nothing more");
}

/// Fast typing presses the next key before Z is up: the Z tap runs first, so Z then V ends on the
/// Selection tool, in one frame or over several. A tap whose release was lost runs nothing when a
/// later key is pressed. Breaks if the tap waits for its release whatever is typed meanwhile.
#[test]
fn a_key_typed_before_z_is_up_runs_after_the_z_tap() {
    let key = |key, pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
    let (mut h, _) = harness(1, "aeBlender");
    let typed = [key(Key::Z, true), key(Key::V, true), key(Key::Z, false), key(Key::V, false)];
    h.state_mut().ui.tool = Tool::Hand;
    h.input_mut().events.extend(typed.clone());
    h.run_steps(3);
    assert_eq!(h.state().ui.tool, Tool::Selection, "in one frame");
    h.state_mut().ui.tool = Tool::Hand;
    for e in typed {
        h.event(e);
        h.run_steps(2);
    }
    assert_eq!(h.state().ui.tool, Tool::Selection, "over several frames");

    // The release comes with the Escape that closes a dialog, so the shortcuts never see it.
    h.event(key(Key::Z, true));
    h.run_steps(2);
    let ctx = h.ctx.clone();
    effectcraft_ui_egui::menus::invoke(h.state_mut(), &ctx, "layer.newCamera", json!({})).unwrap();
    h.input_mut().events.extend([key(Key::Escape, true), key(Key::Z, false)]);
    h.run_steps(3);
    assert!(h.state().dialog.is_none(), "Escape closed the dialog");
    h.key_press(Key::PageDown);
    h.run_steps(2);
    assert_eq!(h.state().ui.tool, Tool::Selection, "the lost tap stayed unrun");
}

/// A modifier arrives as a key press of its own, and Space held is the Hand tool: neither types
/// anything, so pressed after Z and before the drag they leave the tap armed for the drag to
/// cancel. Breaks if such a press runs the tap, leaving the Zoom tool selected.
#[test]
fn a_modifier_or_space_pressed_while_z_is_held_picks_no_tool() {
    let key = |key, pressed, modifiers| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
    for (held, mods) in [(Key::ShiftLeft, Modifiers::SHIFT), (Key::AltLeft, Modifiers::ALT), (Key::Space, Modifiers::NONE)] {
        let (mut h, _) = harness(1, "aeBlender");
        h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
        settle(&mut h);
        let c = empty_point(&h, 3);
        let e0 = eye(&h, View3D::Custom1);
        h.event(key(Key::Z, true, Modifiers::NONE));
        h.event(egui::Event::ModifiersChanged(mods));
        h.event(key(held, true, mods));
        h.run_steps(2);
        assert_eq!(h.state().ui.tool, Tool::Selection, "{held:?}: down");
        drag_with(&mut h, c, c + egui::vec2(0.0, 40.0), PointerButton::Primary, mods, &[], &[]);
        h.event(key(held, false, Modifiers::NONE));
        h.event(key(Key::Z, false, Modifiers::NONE));
        h.run_steps(2);
        assert_ne!(eye(&h, View3D::Custom1), e0, "{held:?}: the drag moved the view");
        assert_eq!(h.state().ui.tool, Tool::Selection, "{held:?}: a Z drag is no tap");
    }
}

/// Space tapped before Z is up is typed after Z: the Z tap runs as the Space tap completes, before
/// its shortcut. Breaks if the Z tap waits for its own release.
#[test]
fn a_space_tapped_before_z_is_up_runs_after_the_z_tap() {
    let key = |key, pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
    let (mut h, _) = harness(1, "aeBlender");
    h.event(key(Key::Z, true));
    h.event(key(Key::Space, true));
    h.run_steps(2);
    assert_eq!(h.state().ui.tool, Tool::Selection, "Space held: not yet");
    h.event(key(Key::Space, false));
    h.run_steps(2);
    assert_eq!(h.state().ui.tool, Tool::Zoom, "with the Space tap");
    let pb = &h.state().playback;
    assert!(pb.playing || pb.caching || pb.plan.is_some(), "Space previews");
    h.event(key(Key::Z, false));
    h.run_steps(2);
    assert_eq!(h.state().ui.tool, Tool::Zoom);
}

/// The viewer as the focused widget still leaves Z and X to navigation and the layer drag.
#[test]
fn z_and_the_axis_keys_work_with_the_viewer_focused() {
    use craft_ui::runtime::focus::{FocusTarget, request};
    let (mut h, solid) = harness(1, "aeBlender");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    settle(&mut h);
    let viewer = egui::Id::unique("viewer-interact");
    request(&h.ctx, FocusTarget::Id(viewer));
    h.run_steps(2);
    assert_eq!(h.ctx.memory(|m| m.focused()), Some(viewer));
    let c = empty_point(&h, 3);
    let e0 = eye(&h, View3D::Custom1);
    drag_with(&mut h, c, c + egui::vec2(0.0, 40.0), PointerButton::Primary, Modifiers::NONE, &[Key::Z], &[]);
    assert_ne!(eye(&h, View3D::Custom1), e0, "Z + drag dollied");
    assert_eq!(h.state().ui.tool, Tool::Selection, "a Z drag is no tap");
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    let p0 = pos3(&mut h, solid, "position");
    drag_with(&mut h, a, a + egui::vec2(40.0, 30.0), PointerButton::Primary, Modifiers::NONE, &[], &[Key::X]);
    let p1 = pos3(&mut h, solid, "position");
    assert!((p1[0] - p0[0]).abs() > 1.0 && (p1[1] - p0[1]).abs() < 1e-6, "X held the drag to X: {p0:?} -> {p1:?}");
    request(&h.ctx, FocusTarget::Id(viewer));
    h.run_steps(2);
    h.key_press(Key::Z);
    h.run_steps(3);
    assert_eq!(h.state().ui.tool, Tool::Zoom, "a Z tap picks the Zoom tool");
}

/// With Composition in a window of its own only the keys reach the main window: Z dolly, Y in a
/// layer drag and F still read that window's pointer.
#[test]
fn held_keys_work_with_composition_in_its_own_window() {
    use crate::native_menu_text_keys::{Host, native_windows, to_window};
    use egui::Event;
    let (mut h, solid) = harness(1, "aeBlender");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    let ctx = h.ctx.clone();
    effectcraft_ui_egui::menus::invoke(h.state_mut(), &ctx, "window.panelWindow", json!({"panel": "Composition", "window": true})).unwrap();
    let host = native_windows(&mut h);
    settle(&mut h);
    let send = |h: &mut Harness<'_, EffectcraftApp>, host: &Host, e: Event| {
        to_window(host, e);
        h.run_steps(2);
    };
    let key = |key: Key, pressed: bool| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
    let button = |pos: egui::Pos2, pressed: bool| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };

    let c = empty_point(&h, 3);
    let e0 = eye(&h, View3D::Custom1);
    send(&mut h, &host, Event::PointerMoved(c));
    send(&mut h, &host, key(Key::Z, true));
    send(&mut h, &host, button(c, true));
    for i in 1..=4 {
        send(&mut h, &host, Event::PointerMoved(c + egui::vec2(0.0, 10.0 * i as f32)));
    }
    send(&mut h, &host, button(c + egui::vec2(0.0, 40.0), false));
    send(&mut h, &host, key(Key::Z, false));
    assert_ne!(eye(&h, View3D::Custom1), e0, "Z + drag dollied");
    assert_eq!(h.state().ui.tool, Tool::Selection, "the dolly did not end as a Z tap");

    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    send(&mut h, &host, Event::PointerMoved(a));
    send(&mut h, &host, button(a, true));
    send(&mut h, &host, Event::PointerMoved(a + egui::vec2(20.0, 15.0)));
    send(&mut h, &host, key(Key::Y, true));
    send(&mut h, &host, Event::PointerMoved(a + egui::vec2(40.0, 30.0)));
    send(&mut h, &host, button(a + egui::vec2(40.0, 30.0), false));
    send(&mut h, &host, key(Key::Y, false));
    assert_eq!(h.state().ui.tool, Tool::Selection, "Y was the drag's axis key, not the Anchor Point tool's");

    let e1 = eye(&h, View3D::Custom1);
    let c = empty_point(&h, 3);
    send(&mut h, &host, Event::PointerMoved(c));
    send(&mut h, &host, key(Key::F, true));
    send(&mut h, &host, key(Key::F, false));
    assert_ne!(eye(&h, View3D::Custom1), e1, "F framed the layer");
}

/// Navigation from the Active Camera view starts the pane's Custom view from the camera: a
/// locked Custom view is left as it is, while the picture still pans.
#[test]
fn a_locked_custom_view_is_not_written_over() {
    let (mut h, _) = harness(1, "aeBlender");
    let c = empty_point(&h, 3);
    drag_with(&mut h, c, c + egui::vec2(60.0, 0.0), PointerButton::Primary, Modifiers::ALT, &[], &[]);
    assert_eq!(views(&h).current, View3D::Scratch(3));
    h.state_mut().session.execute("view.lock", json!({"value": true})).unwrap();
    let locked = views(&h).cam(View3D::Scratch(3), 640.0, 360.0);
    h.state_mut().session.execute("view.set3DView", json!({"view": "activeCamera"})).unwrap();
    settle(&mut h);
    let c = empty_point(&h, 3);
    let check = |h: &mut Harness<'_, EffectcraftApp>, what: &str| {
        assert_eq!(views(h).current, View3D::ActiveCamera, "{what}");
        assert_eq!(views(h).cam(View3D::Scratch(3), 640.0, 360.0), locked, "{what}");
        assert_eq!(h.state().ui.status, "This pane's Custom view is locked", "{what}");
        h.state_mut().ui.status.clear();
    };
    drag_with(&mut h, c, c + egui::vec2(60.0, 0.0), PointerButton::Primary, Modifiers::ALT, &[], &[]);
    check(&mut h, "orbit");
    wheel(&mut h, c, egui::vec2(40.0, 0.0), egui::MouseWheelUnit::Point, true, Modifiers::NONE);
    check(&mut h, "swipe");
    h.event(egui::Event::PointerMoved(c));
    h.key_press(Key::F);
    h.run_steps(2);
    check(&mut h, "F");
    drag_with(&mut h, c, c + egui::vec2(40.0, 0.0), PointerButton::Middle, Modifiers::NONE, &[], &[]);
    assert_eq!(h.state().ui.viewer.pan, [40.0, 0.0], "the picture still pans");

    // A preset saved from a flat view is orbited into the Custom view too.
    let s = &mut h.state_mut().session;
    s.execute("view.set3DView", json!({"view": "front"})).unwrap();
    let id = s.execute("view.savePreset", json!({"name": "Flat"})).unwrap()["id"].as_u64().unwrap() as u32;
    s.execute("view.applyPreset", json!({"id": id})).unwrap();
    settle(&mut h);
    let custom = |h: &Harness<'_, EffectcraftApp>| {
        let views = views(h);
        (views.cams.get(&View3D::Scratch(3)).copied(), views.bases.get(&View3D::Scratch(3)).copied())
    };
    let kept = custom(&h);
    let check = |h: &mut Harness<'_, EffectcraftApp>, what: &str| {
        assert_eq!(views(h).current, View3D::Preset(id), "{what}");
        assert_eq!(custom(h), kept, "{what}");
        assert_eq!(h.state().ui.status, "This pane's Custom view is locked", "{what}");
        h.state_mut().ui.status.clear();
    };
    h.state_mut().ui.status.clear();
    let c = empty_point(&h, 3);
    drag_with(&mut h, c, c + egui::vec2(60.0, 0.0), PointerButton::Primary, Modifiers::ALT, &[], &[]);
    check(&mut h, "orbit of the preset");
    wheel(&mut h, c, egui::vec2(40.0, 0.0), egui::MouseWheelUnit::Point, true, Modifiers::NONE);
    check(&mut h, "swipe over the preset");
}

/// Z held is the Zoom tool: a double-click over a text layer starts no text editing.
#[test]
fn a_double_click_with_z_held_edits_no_text() {
    let z = |pressed| egui::Event::Key { key: Key::Z, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
    for held in [true, false] {
        let (mut h, _) = harness(1, "aeBlender");
        h.state_mut().session.execute("layer.newText", json!({"text": "HHHHHHHH", "size": 80, "position": [200, 200], "justify": "left"})).unwrap();
        h.state_mut().session.execute("edit.deselectAll", json!({})).unwrap();
        settle(&mut h);
        let at = effectcraft_ui_egui::panels::viewer::comp_to_screen(&h.ctx, [220.0, 180.0]).unwrap();
        h.event(egui::Event::PointerMoved(at));
        h.step();
        if held {
            h.event(z(true));
            h.step();
        }
        for _ in 0..2 {
            for pressed in [true, false] {
                h.input_mut().events.push(egui::Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
            }
            h.step();
        }
        h.run_steps(5);
        assert_eq!(h.state().session.state.text_edit.is_some(), !held, "Z held {held}: a zoom edits no text");
    }
}

/// Shift and Alt belong to the whole swipe: let go before the fingers lift, the rest of a pan or
/// a dolly does not turn into an orbit.
#[test]
fn letting_go_of_shift_or_alt_during_a_swipe_never_orbits() {
    for mods in [Modifiers::SHIFT, Modifiers::ALT] {
        for (command, view) in [("view.3d.activeCamera", View3D::ActiveCamera), ("view.3d.top", View3D::Top)] {
            let (mut h, _) = harness(1, "aeBlender");
            h.state_mut().session.execute(command, json!({})).unwrap();
            settle(&mut h);
            let at = centre(&h, "viewer.pane.3");
            let state = |h: &Harness<'_, EffectcraftApp>| (views(h).cam(View3D::Top, 640.0, 360.0), h.state().ui.viewer.pan, h.state().ui.viewer.zoom);
            let before = state(&h);
            let event = |phase, delta, modifiers| egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta,
                modifiers,
                phase,
                source: egui::MouseWheelSource::Trackpad,
            };
            h.event(egui::Event::PointerMoved(at));
            h.step();
            h.event(egui::Event::ModifiersChanged(mods));
            h.event(event(egui::TouchPhase::Start, egui::Vec2::ZERO, mods));
            h.event(event(egui::TouchPhase::Move, egui::vec2(0.0, 40.0), mods));
            h.run_steps(3);
            h.event(egui::Event::ModifiersChanged(Modifiers::NONE));
            h.event(event(egui::TouchPhase::Move, egui::vec2(0.0, 40.0), Modifiers::NONE));
            h.run_steps(3);
            h.event(event(egui::TouchPhase::End, egui::Vec2::ZERO, Modifiers::NONE));
            h.run_steps(30);
            assert_eq!(views(&h).current, view, "{mods:?}: the view keeps its name");
            assert_ne!(state(&h), before, "{mods:?} on {view:?}: it moved the view or the picture");
        }
    }
}
