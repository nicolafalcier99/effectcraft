//! Every pane of a 2- or 4-view layout takes the press: a press in an inactive pane makes it the
//! active pane, and the same press selects or drags there, through that pane's view (as in After
//! Effects). The helpers here are shared by the other 3D viewer test modules.

use effectcraft_engine::Session;
use effectcraft_engine::render::three_d::{View3D, Views3D};
use effectcraft_ui_egui::EffectcraftApp;
use egui::{Event, Key, Modifiers, PointerButton, Pos2};
use egui_kittest::Harness;
use serde_json::json;

/// A `layout`-view (1, 2 or 4) viewer over a 640×360 comp with one selected 200×200 3D solid at
/// the centre and a camera at `[320, 180, -300]` looking at it, with Settings ▸ 3D ▸ Navigation
/// set to `nav` (`"effectcraft"` or `"aeBlender"`). Returns the harness and the solid's id.
pub(crate) fn harness(layout: u8, nav: &str) -> (Harness<'static, EffectcraftApp>, u64) {
    let mut s = Session::default();
    s.execute("comp.new", json!({"name": "C", "width": 640, "height": 360, "duration": 2})).unwrap();
    let solid = s.execute("layer.newSolid", json!({"color": "#ff0000", "width": 200, "height": 200})).unwrap()["layer"].as_u64().unwrap();
    s.execute("layer.setSwitch", json!({"layer": solid, "switch": "threeD", "value": true})).unwrap();
    s.execute("layer.newCamera", json!({"position": [320, 180, -300], "poi": [320, 180, 0]})).unwrap();
    s.execute("layer.select", json!({"layers": [solid]})).unwrap();
    s.execute("view.layout", json!({"views": layout})).unwrap();
    s.execute("prefs.set", json!({"key": "threeD.navigation", "value": nav})).unwrap();
    let mut h = Harness::builder().with_size(egui::vec2(1600.0, 1000.0)).build_eframe(|_| EffectcraftApp::new(s));
    settle(&mut h);
    (h, solid)
}

/// Step the UI until background frame renders have landed.
pub(crate) fn settle(h: &mut Harness<'_, EffectcraftApp>) {
    for _ in 0..600 {
        h.step();
        if h.state().frames.inflight() == 0 && h.state().frames.last_ms.lock().map(|v| *v > 0.0).unwrap_or(false) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    for _ in 0..4 {
        h.step();
    }
}

/// The centre of the automation element `id`.
pub(crate) fn centre(h: &Harness<'_, EffectcraftApp>, id: &str) -> Pos2 {
    let [x, y, w, hh] = h.state().auto.find(id).unwrap_or_else(|| panic!("{id} is registered")).rect;
    egui::pos2(x + w / 2.0, y + hh / 2.0)
}

/// Click the centre of the automation element `id`.
pub(crate) fn click_id(h: &mut Harness<'_, EffectcraftApp>, id: &str) {
    let p = centre(h, id);
    h.input_mut().events.push(Event::PointerMoved(p));
    h.input_mut().events.push(Event::PointerButton { pos: p, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.step();
    h.input_mut().events.push(Event::PointerButton { pos: p, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(3);
}

/// The active comp's 3D views (positions, active position, view cameras).
pub(crate) fn views(h: &Harness<'_, EffectcraftApp>) -> Views3D {
    let s = &h.state().session;
    s.active_comp_id().and_then(|c| s.state.views3d.get(&c).cloned()).unwrap_or_default()
}

/// The value of `transform/{prop}` of `layer`.
pub(crate) fn pos3(h: &mut Harness<'_, EffectcraftApp>, layer: u64, prop: &str) -> Vec<f64> {
    let v = h.state_mut().session.execute("prop.get", json!({"layer": layer, "path": format!("transform/{prop}")})).unwrap()["value"].clone();
    serde_json::from_value(v).unwrap()
}

/// A point of pane `pos` on its pasteboard: below the pane's corner controls and never on a layer.
pub(crate) fn empty_point(h: &Harness<'_, EffectcraftApp>, pos: usize) -> Pos2 {
    let id = format!("viewer.pane.{pos}");
    let [x, y, ..] = h.state().auto.find(&id).unwrap_or_else(|| panic!("{id} is registered")).rect;
    egui::pos2(x + 30.0, y + 40.0)
}

fn key(h: &Harness<'_, EffectcraftApp>, key: Key, pressed: bool, modifiers: Modifiers) {
    h.event(Event::Key { key, physical_key: None, pressed, repeat: false, modifiers });
}

/// Drag `button` from `from` to `to` in 8 steps with `mods` held. The `before` keys go down
/// before the press, the `during` keys after the first step of movement; all of them go up after
/// the release. Each event is a frame of its own.
pub(crate) fn drag_with(h: &mut Harness<'_, EffectcraftApp>, from: Pos2, to: Pos2, button: PointerButton, mods: Modifiers, before: &[Key], during: &[Key]) {
    h.event(Event::PointerMoved(from));
    h.step();
    h.event(Event::ModifiersChanged(mods));
    for k in before {
        key(h, *k, true, mods);
    }
    h.event(Event::PointerButton { pos: from, button, pressed: true, modifiers: mods });
    h.step();
    for i in 1..=8 {
        h.event(Event::PointerMoved(from + (to - from) * (i as f32 / 8.0)));
        if i == 1 {
            for k in during {
                key(h, *k, true, mods);
            }
        }
        h.step();
    }
    h.event(Event::PointerButton { pos: to, button, pressed: false, modifiers: mods });
    for k in before.iter().chain(during) {
        key(h, *k, false, mods);
    }
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    h.step();
    h.run_steps(3);
}

#[test]
fn a_press_in_a_side_pane_activates_it_and_drags_in_the_same_press() {
    let (mut h, solid) = harness(4, "effectcraft");
    // A floor layer, so the Top pane sees its face, not its edge.
    h.state_mut().session.execute("prop.set", json!({"layer": solid, "path": "transform/rotationX", "value": 90.0})).unwrap();
    settle(&mut h);
    let a = centre(&h, &format!("viewer.pane.0.anchor.{solid}"));
    let p0 = pos3(&mut h, solid, "position");
    drag_with(&mut h, a, a + egui::vec2(40.0, 30.0), PointerButton::Primary, Modifiers::NONE, &[], &[]);
    assert_eq!(views(&h).active(), 0, "the Top pane became active");
    let p1 = pos3(&mut h, solid, "position");
    assert!((p1[0] - p0[0]).abs() > 5.0 && (p1[2] - p0[2]).abs() > 5.0, "moved in X and Z: {p0:?} -> {p1:?}");
    assert!((p1[1] - p0[1]).abs() < 1e-9, "Y unchanged");
    h.state_mut().session.execute("edit.undo", json!({})).unwrap();
    assert_eq!(pos3(&mut h, solid, "position"), p0, "one undo step");
}

#[test]
fn activating_keeps_views_in_place_and_middle_click_keeps_the_selection() {
    let (mut h, solid) = harness(4, "effectcraft");
    let before = [0, 1, 2, 3].map(|p| views(&h).view_at(p));
    let empty = empty_point(&h, 1);
    drag_with(&mut h, empty, empty, PointerButton::Middle, Modifiers::NONE, &[], &[]);
    assert_eq!(views(&h).active(), 1);
    assert_eq!([0, 1, 2, 3].map(|p| views(&h).view_at(p)), before);
    assert_eq!(h.state().session.state.selected_layers, vec![effectcraft_engine::project::LayerId(solid)]);
    h.state_mut().session.execute("view.3d.custom2", json!({})).unwrap();
    assert_eq!(views(&h).view_at(1), View3D::Custom2, "the View menu acts on the active pane");
}

#[test]
fn each_position_keeps_its_own_picture_zoom() {
    let (mut h, _) = harness(4, "effectcraft");
    h.state_mut().ui.viewer.zoom = Some(0.8);
    h.run_steps(2);
    let c = empty_point(&h, 0);
    drag_with(&mut h, c, c, PointerButton::Middle, Modifiers::NONE, &[], &[]);
    assert_eq!(h.state().ui.viewer.zoom, None, "position 0 starts fitted");
    let c = empty_point(&h, 3);
    drag_with(&mut h, c, c, PointerButton::Middle, Modifiers::NONE, &[], &[]);
    assert_eq!(h.state().ui.viewer.zoom, Some(0.8), "position 3 got its zoom back");
    // Another comp, then back: each position's framing survives the round trip.
    let first = h.state().session.active_comp_id().unwrap();
    h.state_mut().session.execute("comp.new", json!({"name": "B", "width": 640, "height": 360, "duration": 2})).unwrap();
    h.run_steps(3);
    h.state_mut().session.execute("comp.open", json!({"comp": first.0})).unwrap();
    h.run_steps(3);
    assert_eq!(h.state().ui.viewer.zoom, Some(0.8));
}

#[test]
fn the_locked_viewer_never_activates_a_pane() {
    let (mut h, _) = harness(4, "effectcraft");
    h.state_mut().session.execute("view.splitLockedViewer", json!({})).unwrap();
    settle(&mut h);
    let locked = h.state().auto.find("viewer.locked").map(|e| e.rect).unwrap_or_else(|| panic!("the locked viewer registers viewer.locked"));
    let inside = egui::pos2(locked[0] + 20.0, locked[1] + locked[3] / 2.0);
    drag_with(&mut h, inside, inside, PointerButton::Primary, Modifiers::NONE, &[], &[]);
    assert_eq!(views(&h).active(), 3);
    for p in 0..4 {
        let r = h.state().auto.find(&format!("viewer.pane.{p}")).unwrap().rect;
        assert!(r[0] >= locked[0] + locked[2], "pane {p} sits right of the locked viewer");
    }
}

/// A side pane's view selector (in its corner) and the selector's popup (over the pane) choose the
/// pane's view and leave the active pane alone.
#[test]
fn the_view_selector_of_a_side_pane_does_not_activate_it() {
    let (mut h, _) = harness(4, "effectcraft");
    click_id(&mut h, "viewer.pane.0.view");
    click_id(&mut h, "viewer.pane.0.menu.flat");
    click_id(&mut h, "viewer.pane.0.menu.item.left");
    settle(&mut h);
    assert_eq!(views(&h).active(), 3, "still the bottom-right pane");
    assert_eq!(views(&h).view_at(0), View3D::Left);
}

/// A second button pressed while a drag holds the first one belongs to that drag: it does not
/// switch the pane under the drag.
#[test]
fn a_second_button_during_a_drag_does_not_activate_another_pane() {
    let (mut h, _) = harness(4, "effectcraft");
    let (from, to) = (empty_point(&h, 3), empty_point(&h, 0));
    h.event(Event::PointerMoved(from));
    h.event(Event::PointerButton { pos: from, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    for i in 1..=8 {
        h.event(Event::PointerMoved(from + (to - from) * (i as f32 / 8.0)));
    }
    h.event(Event::PointerButton { pos: to, button: PointerButton::Middle, pressed: true, modifiers: Modifiers::NONE });
    h.step();
    assert_eq!(views(&h).active(), 3, "the dragging pane stays active");
    h.event(Event::PointerButton { pos: to, button: PointerButton::Middle, pressed: false, modifiers: Modifiers::NONE });
    h.event(Event::PointerButton { pos: to, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(3);
    assert_eq!(views(&h).active(), 3);
}

/// An active position the layout does not show (editor state set directly, which the layout
/// commands never leave) shows that pane alone instead of panes stacked under it.
#[test]
fn an_active_position_the_layout_hides_shows_alone() {
    let (mut h, _) = harness(4, "effectcraft");
    h.state_mut().session.execute("view.activatePane", json!({"position": 1})).unwrap();
    h.state_mut().session.state.view_layout = 2;
    settle(&mut h);
    assert!(h.state().auto.find("viewer.pane.1").is_some(), "the active pane is shown");
    for p in [0, 3] {
        assert!(h.state().auto.find(&format!("viewer.pane.{p}")).is_none(), "pane {p} is not drawn under it");
    }
}

/// In a comp with no 3D layer the side panes stay pictures, as in the official app (DESIGN §4: 2D
/// work is unchanged): a press there activates nothing and does nothing, and there are no layer
/// controls to aim at.
#[test]
fn in_a_2d_comp_the_side_panes_stay_passive() {
    let (mut h, solid) = harness(4, "effectcraft");
    let cam = h.state().session.active_comp().unwrap().layers.iter().find(|l| l.is_camera()).unwrap().id.0;
    h.state_mut().session.execute("edit.clear", json!({"layers": [cam]})).unwrap();
    h.state_mut().session.execute("layer.setSwitch", json!({"layer": solid, "switch": "threeD", "value": false})).unwrap();
    // (Clearing the camera cleared the selection.)
    h.state_mut().session.execute("layer.select", json!({"layers": [solid]})).unwrap();
    settle(&mut h);
    assert!(!h.state().session.active_comp().unwrap().has_3d());
    let selected = vec![effectcraft_engine::project::LayerId(solid)];
    assert_eq!(h.state().session.state.selected_layers, selected);
    assert!(h.state().auto.find(&format!("viewer.anchor.{solid}")).is_some(), "the active pane shows the layer's controls");
    let empty = empty_point(&h, 0);
    drag_with(&mut h, empty, empty, PointerButton::Primary, Modifiers::NONE, &[], &[]);
    assert_eq!(views(&h).active(), 3, "the bottom-right pane stays the one that takes input");
    assert_eq!(h.state().session.state.selected_layers, selected, "the press did nothing (a click there would deselect)");
    assert!(h.state().auto.find(&format!("viewer.pane.0.anchor.{solid}")).is_none(), "no layer controls in a passive pane");
}

/// With View ▸ Show Rulers on, a side pane is framed on the same area the rulers leave the active
/// pane, so the axis arrow aimed at in a side pane is the arrow the same press grabs (DESIGN §7).
#[test]
fn with_rulers_on_the_arrow_aimed_at_in_a_side_pane_is_grabbed() {
    let (mut h, solid) = harness(4, "effectcraft");
    let ctx = h.ctx.clone();
    effectcraft_ui_egui::menus::invoke(h.state_mut(), &ctx, "view.rulers", json!({"value": true})).unwrap();
    // A floor layer, so the Top pane sees its face.
    h.state_mut().session.execute("prop.set", json!({"layer": solid, "path": "transform/rotationX", "value": 90.0})).unwrap();
    settle(&mut h);
    assert!(h.state().ui.viewer.rulers);
    let x = centre(&h, &format!("viewer.pane.0.gizmo.{solid}.x"));
    let p0 = pos3(&mut h, solid, "position");
    // Along the arrow and a little across it: the arrow keeps the move on X, a free drag would not.
    drag_with(&mut h, x, x + egui::vec2(40.0, 12.0), PointerButton::Primary, Modifiers::NONE, &[], &[]);
    assert_eq!(views(&h).active(), 0, "the Top pane became active");
    let p1 = pos3(&mut h, solid, "position");
    assert!((p1[0] - p0[0]).abs() > 5.0, "moved along X: {p0:?} -> {p1:?}");
    assert!((p1[1] - p0[1]).abs() < 1e-9 && (p1[2] - p0[2]).abs() < 1e-9, "only X changed: {p0:?} -> {p1:?}");
}

#[test]
fn side_panes_draw_frames_from_the_cache() {
    let (mut h, _) = harness(4, "effectcraft");
    settle(&mut h);
    for p in [0, 1, 2] {
        let k = effectcraft_ui_egui::panels::viewer::shown_frame_key(&h.ctx, p).unwrap_or_else(|| panic!("pane {p} drew a cached frame"));
        assert!(h.state().frames.is_cached(&k), "pane {p}");
    }
    let old = effectcraft_ui_egui::panels::viewer::shown_frame_key(&h.ctx, 0).unwrap();
    h.state_mut().session.execute("view.setPaneView", json!({"position": 0, "view": "left"})).unwrap();
    h.step();
    // The pane still draws its last picture: the new view was queued, not rendered on the UI thread
    // (a worker may already have finished it, so the queue's length is not a steady signal).
    assert_eq!(effectcraft_ui_egui::panels::viewer::shown_frame_key(&h.ctx, 0), Some(old));
    settle(&mut h);
    let new = effectcraft_ui_egui::panels::viewer::shown_frame_key(&h.ctx, 0).unwrap();
    assert_ne!(new, old, "the pane moved on to the new view's frame once it landed");
    assert!(h.state().frames.is_cached(&new));
}

#[test]
#[ignore = "speed check, run by hand in Task 13"]
fn four_view_frame_time() {
    let mut s = effectcraft_engine::Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    s.execute("comp.open", json!({"comp": "3D Showcase"})).unwrap();
    s.execute("view.layout", json!({"views": 4})).unwrap();
    let mut h = Harness::builder().with_size(egui::vec2(1600.0, 1000.0)).build_eframe(|_| EffectcraftApp::new(s));
    settle(&mut h);
    let mut ms = vec![];
    for f in 0..60 {
        h.state_mut().session.execute("time.set", json!({"time": f as f64 / 24.0})).unwrap();
        let t = std::time::Instant::now();
        h.step();
        ms.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    ms.sort_by(f64::total_cmp);
    println!("4-view step median {:.1} ms, p90 {:.1} ms", ms[30], ms[54]);
}

/// The interface-thread step with 20 selected 3D layers on one anchor point and every pane of the
/// 4-view layout in a perspective view, so each pane draws and registers 20 gizmos one over the
/// other ("stacked": the same angle; "fanned": each turned 9° more about Y).
#[test]
#[ignore = "speed check, run by hand"]
fn four_view_frame_time_with_stacked_gizmos() {
    for (name, step) in [("stacked", 0.0), ("fanned", 9.0)] {
        let mut s = Session::default();
        s.execute("comp.new", json!({"name": "C", "width": 1920, "height": 1080, "duration": 2})).unwrap();
        let mut ids = vec![];
        for i in 0..20 {
            let id = s.execute("layer.newSolid", json!({"color": "#ff0000", "width": 400, "height": 400})).unwrap()["layer"].as_u64().unwrap();
            s.execute("layer.setSwitch", json!({"layer": id, "switch": "threeD", "value": true})).unwrap();
            s.execute("prop.set", json!({"layer": id, "path": "transform/rotationY", "value": i as f64 * step})).unwrap();
            ids.push(id);
        }
        s.execute("layer.select", json!({"layers": ids})).unwrap();
        s.execute("view.layout", json!({"views": 4})).unwrap();
        for (pos, v) in [(0, "custom1"), (1, "custom2"), (2, "custom3"), (3, "default")] {
            s.execute("view.setPaneView", json!({"position": pos, "view": v})).unwrap();
        }
        let mut h = Harness::builder().with_size(egui::vec2(1600.0, 1000.0)).build_eframe(|_| EffectcraftApp::new(s));
        settle(&mut h);
        let a = &h.state().auto;
        let rings =
            a.previous.iter().chain(&a.elements).filter(|e| e.id.contains(".ring.")).map(|e| e.id.clone()).collect::<std::collections::HashSet<_>>().len();
        let mut ms = vec![];
        for _ in 0..60 {
            let t = std::time::Instant::now();
            h.step();
            ms.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        ms.sort_by(f64::total_cmp);
        println!("{name}: 4-view step median {:.2} ms, p90 {:.2} ms ({rings} ring ids)", ms[30], ms[54]);
    }
}
