//! The 3D gizmo's rotation rings and scale handles (DESIGN §7), in every pane: a ring turns the
//! layer's X, Y or Z Rotation about its anchor point, a scale handle scales one axis (Shift: all
//! three), each drag one undo step. A press takes the arrows first, then the scale handles, then
//! the rings, then the box handles and the layer itself.

use effectcraft_engine::Session;
use effectcraft_engine::render::three_d::View3D;
use effectcraft_ui_egui::EffectcraftApp;
use effectcraft_ui_egui::state::Tool;
use egui::{Modifiers, PointerButton, Pos2, Vec2};
use egui_kittest::Harness;
use serde_json::json;

use crate::ui_multiview::{centre, click_id, drag_with, pos3, settle, views};

/// The multi-view harness with the gizmo showing its arrows, rings and scale handles together
/// (`all`: these tests drag one against the other); the modes have their own tests below.
fn harness(layout: u8, nav: &str) -> (Harness<'static, EffectcraftApp>, u64) {
    let (mut h, solid) = crate::ui_multiview::harness(layout, nav);
    h.state_mut().session.execute("view.gizmoMode", json!({"value": "all"})).unwrap();
    settle(&mut h);
    (h, solid)
}

/// The value of the scalar property `transform/{prop}` of `layer`.
fn rot(h: &mut Harness<'_, EffectcraftApp>, layer: u64, prop: &str) -> f64 {
    h.state_mut().session.execute("prop.get", json!({"layer": layer, "path": format!("transform/{prop}")})).unwrap()["value"].as_f64().unwrap()
}

fn layer_count(h: &Harness<'_, EffectcraftApp>) -> usize {
    h.state().session.active_comp().unwrap().layers.len()
}

/// `v` turned a quarter turn clockwise on screen (y points down).
fn clockwise(v: Vec2) -> Vec2 {
    egui::vec2(-v.y, v.x)
}

/// The screen angle of `v` in degrees (clockwise from the right, y pointing down).
fn angle(v: Vec2) -> f64 {
    (v.y as f64).atan2(v.x as f64).to_degrees()
}

fn has(h: &Harness<'_, EffectcraftApp>, id: &str) -> bool {
    h.state().auto.find(id).is_some()
}

#[test]
fn the_z_ring_turns_rotation_only_in_one_undo_step() {
    let (mut h, solid) = harness(1, "effectcraft");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    settle(&mut h);
    let ring = centre(&h, &format!("viewer.gizmo.{solid}.ring.z"));
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    let around = a + (ring - a).rot90();
    let p0 = pos3(&mut h, solid, "position");
    drag_with(&mut h, ring, around, egui::PointerButton::Primary, egui::Modifiers::NONE, &[], &[]);
    let r = h.state_mut().session.execute("prop.get", json!({"layer": solid, "path": "transform/rotation"})).unwrap()["value"].as_f64().unwrap();
    assert!(r.abs() > 20.0, "turned {r}");
    assert_eq!(pos3(&mut h, solid, "position"), p0, "did not move");
    h.state_mut().session.execute("edit.undo", json!({})).unwrap();
    assert_eq!(h.state_mut().session.execute("prop.get", json!({"layer": solid, "path": "transform/rotation"})).unwrap()["value"].as_f64().unwrap(), 0.0);
}

#[test]
fn a_scale_handle_scales_one_axis_and_shift_scales_all() {
    let (mut h, solid) = harness(1, "effectcraft");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    settle(&mut h);
    let x = centre(&h, &format!("viewer.gizmo.{solid}.scale.x"));
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    let out = x + (x - a).normalized() * 36.0;
    drag_with(&mut h, x, out, egui::PointerButton::Primary, egui::Modifiers::NONE, &[], &[]);
    let s = pos3(&mut h, solid, "scale");
    assert!(s[0] > 130.0 && s[1] == 100.0 && s[2] == 100.0, "{s:?}");
    settle(&mut h);
    let x = centre(&h, &format!("viewer.gizmo.{solid}.scale.x"));
    drag_with(&mut h, x, x + (x - a).normalized() * 36.0, egui::PointerButton::Primary, egui::Modifiers::SHIFT, &[], &[]);
    let s2 = pos3(&mut h, solid, "scale");
    assert!(s2[1] > 100.0 && s2[2] > 100.0, "{s2:?}");
}

#[test]
fn arrows_still_win_over_rings() {
    let (mut h, solid) = harness(1, "effectcraft");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    settle(&mut h);
    let x = centre(&h, &format!("viewer.gizmo.{solid}.x"));
    let p0 = pos3(&mut h, solid, "position");
    drag_with(&mut h, x, x + egui::vec2(30.0, 0.0), egui::PointerButton::Primary, egui::Modifiers::NONE, &[], &[]);
    assert_ne!(pos3(&mut h, solid, "position")[0], p0[0]);
    assert_eq!(h.state_mut().session.execute("prop.get", json!({"layer": solid, "path": "transform/rotationX"})).unwrap()["value"].as_f64().unwrap(), 0.0);
}

// ---- beyond the brief

/// The Y and Z rings cross the X axis 45 points out, on the X arrow (60 points): a press there
/// takes the arrow. Mirrored through the anchor point, where there is no arrow, the same press
/// takes a ring.
#[test]
fn where_a_ring_crosses_an_arrow_the_arrow_wins() {
    let (mut h, solid) = harness(1, "effectcraft");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    settle(&mut h);
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    let along = (centre(&h, &format!("viewer.gizmo.{solid}.x")) - a) * 0.75;
    let p0 = pos3(&mut h, solid, "position");
    drag_with(&mut h, a + along, a + along * 1.75, PointerButton::Primary, Modifiers::NONE, &[], &[]);
    let p1 = pos3(&mut h, solid, "position");
    assert!(p1[0] - p0[0] > 5.0 && p1[1] == p0[1] && p1[2] == p0[2], "moved along X: {p0:?} -> {p1:?}");
    for r in ["rotationX", "rotationY", "rotation"] {
        assert_eq!(rot(&mut h, solid, r), 0.0, "{r}");
    }
    h.state_mut().session.execute("edit.undo", json!({})).unwrap();
    settle(&mut h);
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    drag_with(&mut h, a - along, a + clockwise(-along), PointerButton::Primary, Modifiers::NONE, &[], &[]);
    assert_eq!(pos3(&mut h, solid, "position"), p0, "the ring turns, it does not move");
    let turned = rot(&mut h, solid, "rotationY").abs() + rot(&mut h, solid, "rotation").abs();
    assert!(turned > 20.0, "a ring took the mirrored press: {turned}");
}

/// A ring and a scale handle come before the box handles under them. At 100% in the Default view
/// a 200 px layer at 45% has its top edge's handle on the rings (45 points out), and at 30% its
/// right edge's handle on the X scale handle (the arrow is then 18 points, the handle 12 beyond).
#[test]
fn rings_and_scale_handles_win_over_the_box_handles_under_them() {
    let (mut h, solid) = harness(1, "effectcraft");
    h.state_mut().session.execute("view.3d.default", json!({})).unwrap();
    h.state_mut().session.execute("prop.set", json!({"layer": solid, "path": "transform/scale", "value": [45.0, 45.0, 100.0]})).unwrap();
    h.state_mut().ui.viewer.zoom = Some(1.0);
    settle(&mut h);
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    let top = centre(&h, &format!("viewer.handle.{solid}.4"));
    assert!((top.distance(a) - 45.0).abs() < 1.0, "the top edge's handle is 45 points up: {}", top.distance(a));
    drag_with(&mut h, top, a + clockwise(top - a), PointerButton::Primary, Modifiers::NONE, &[], &[]);
    assert_eq!(pos3(&mut h, solid, "scale"), vec![45.0, 45.0, 100.0], "not scaled by the box handle");
    let turned = rot(&mut h, solid, "rotationX").abs() + rot(&mut h, solid, "rotation").abs();
    assert!(turned > 20.0, "a ring turned it: {turned}");
    h.state_mut().session.execute("edit.undo", json!({})).unwrap();
    h.state_mut().session.execute("prop.set", json!({"layer": solid, "path": "transform/scale", "value": [30.0, 30.0, 100.0]})).unwrap();
    settle(&mut h);
    let right = centre(&h, &format!("viewer.handle.{solid}.5"));
    let x = centre(&h, &format!("viewer.gizmo.{solid}.scale.x"));
    assert!(right.distance(x) < 1.5, "the right edge's handle is under the X scale handle: {right:?} {x:?}");
    // Shift: the gizmo's handle scales every axis, the box's edge handle only X.
    drag_with(&mut h, x, x + (x - a).normalized() * 36.0, PointerButton::Primary, Modifiers::SHIFT, &[], &[]);
    let s = pos3(&mut h, solid, "scale");
    assert!(s[0] > 40.0 && s[1] > 40.0 && s[2] > 130.0, "the gizmo's handle scaled all three: {s:?}");
}

/// The layer turns the way the pointer goes round its anchor point: seen from the front, and seen
/// from the back, where the Z axis points at the camera and Rotation runs the other way on screen.
/// The hover over a ring shows the turning pointer.
#[test]
fn a_ring_turns_the_layer_with_the_pointer_from_the_front_and_the_back() {
    for view in ["view.3d.default", "view.3d.back"] {
        let (mut h, solid) = harness(1, "effectcraft");
        h.state_mut().session.execute(view, json!({})).unwrap();
        settle(&mut h);
        let a = centre(&h, &format!("viewer.anchor.{solid}"));
        let corner = centre(&h, &format!("viewer.handle.{solid}.1"));
        let ring = centre(&h, &format!("viewer.gizmo.{solid}.ring.z"));
        h.event(egui::Event::PointerMoved(ring));
        h.run_steps(2);
        assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::Alias, "{view}: the ring's pointer");
        drag_with(&mut h, ring, a + clockwise(ring - a), PointerButton::Primary, Modifiers::NONE, &[], &[]);
        settle(&mut h);
        let after = centre(&h, &format!("viewer.handle.{solid}.1"));
        let turn = (angle(after - a) - angle(corner - a) + 540.0).rem_euclid(360.0) - 180.0;
        assert!((turn - 90.0).abs() < 10.0, "{view}: the pointer went a quarter turn clockwise, the layer {turn}°");
    }
}

/// On a ring seen at a slant the layer keeps up with the pointer: with X Rotation 60° the Z ring
/// is an ellipse half as tall as wide in the Front and Back views, and dragging along it from its
/// 15° point to its 45° point turns Rotation by those 30°, not by the 19° the pointer's angle round
/// the anchor point on screen goes.
#[test]
fn a_ring_seen_at_a_slant_turns_the_layer_as_far_as_the_pointer_goes_along_it() {
    for view in ["view.3d.front", "view.3d.back"] {
        // (Rotate: rings only, so no arrow is nearer the press than the ring)
        let (mut h, solid) = crate::ui_multiview::harness(1, "effectcraft");
        h.state_mut().session.execute("view.gizmoMode", json!({"value": "rotate"})).unwrap();
        h.state_mut().session.execute("prop.set", json!({"layer": solid, "path": "transform/rotationX", "value": 60.0})).unwrap();
        h.state_mut().session.execute(view, json!({})).unwrap();
        settle(&mut h);
        // The layer's own X and Y on screen (to its right and bottom edges' middles) give the ring's
        // two radii; the ring's registered point gives its size.
        let a = centre(&h, &format!("viewer.anchor.{solid}"));
        let (ex, ey) = (centre(&h, &format!("viewer.handle.{solid}.5")) - a, centre(&h, &format!("viewer.handle.{solid}.6")) - a);
        let q = centre(&h, &format!("viewer.gizmo.{solid}.ring.z")) - a;
        let det = ex.x * ey.y - ex.y * ey.x;
        let k = egui::vec2((q.x * ey.y - q.y * ey.x) / det, (ex.x * q.y - ex.y * q.x) / det).length();
        assert!(ey.length() < ex.length() * 0.6, "{view}: the ring is seen at a slant: {ex:?} {ey:?}");
        let at = |deg: f32| {
            let (s, c) = deg.to_radians().sin_cos();
            a + (ex * c + ey * s) * k
        };
        drag_with(&mut h, at(15.0), at(45.0), PointerButton::Primary, Modifiers::NONE, &[], &[]);
        let (x, y, z) = (rot(&mut h, solid, "rotationX"), rot(&mut h, solid, "rotationY"), rot(&mut h, solid, "rotation"));
        assert!(x == 60.0 && y == 0.0, "{view}: the Z ring took the press: {x} {y} {z}");
        assert!((z - 30.0).abs() < 2.0, "{view}: the pointer went 30° along the ring, the layer {z}°");
    }
}

/// On a ring seen nearly edge-on the drag along it passes close to the anchor point on screen,
/// but not through the ring's middle: with X Rotation 80° a drag along the Z ring from its 40° to
/// its 140° point turns Rotation by all of those 100°.
#[test]
fn a_steeply_slanted_ring_keeps_up_where_it_runs_close_to_the_anchor_point() {
    for view in ["view.3d.front", "view.3d.back"] {
        let (mut h, solid) = crate::ui_multiview::harness(1, "effectcraft");
        h.state_mut().session.execute("view.gizmoMode", json!({"value": "rotate"})).unwrap();
        h.state_mut().session.execute("prop.set", json!({"layer": solid, "path": "transform/rotationX", "value": 80.0})).unwrap();
        h.state_mut().session.execute(view, json!({})).unwrap();
        settle(&mut h);
        let a = centre(&h, &format!("viewer.anchor.{solid}"));
        let (ex, ey) = (centre(&h, &format!("viewer.handle.{solid}.5")) - a, centre(&h, &format!("viewer.handle.{solid}.6")) - a);
        let q = centre(&h, &format!("viewer.gizmo.{solid}.ring.z")) - a;
        let det = ex.x * ey.y - ex.y * ey.x;
        let k = egui::vec2((q.x * ey.y - q.y * ey.x) / det, (ex.x * q.y - ex.y * q.x) / det).length();
        let along: Vec<Pos2> = (0..=10u8)
            .map(|i| {
                let (s, c) = (40.0 + 10.0 * f32::from(i)).to_radians().sin_cos();
                a + (ex * c + ey * s) * k
            })
            .collect();
        h.event(egui::Event::PointerMoved(along[0]));
        h.step();
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        h.event(button(along[0], true));
        for p in &along {
            h.event(egui::Event::PointerMoved(*p));
            h.step();
        }
        h.event(button(along[10], false));
        settle(&mut h);
        let (x, y, z) = (rot(&mut h, solid, "rotationX"), rot(&mut h, solid, "rotationY"), rot(&mut h, solid, "rotation"));
        assert!(x == 80.0 && y == 0.0, "{view}: the Z ring took the press: {x} {y} {z}");
        assert!((z - 100.0).abs() < 2.0, "{view}: the pointer went 100° along the ring, the layer {z}°");
    }
}

/// A parent whose source has pixels twice as wide as the comp's hands that stretch on to no child:
/// the child's ring is a circle from the front, and the layer turns as far as the pointer goes round
/// it. Breaks if the ring takes the parent's own stretched world matrix.
#[test]
fn a_ring_turns_a_child_with_the_pointer_under_a_parent_with_wide_pixels() {
    let (mut h, solid) = crate::ui_multiview::harness(1, "effectcraft");
    let s = &mut h.state_mut().session;
    s.execute("view.gizmoMode", json!({"value": "rotate"})).unwrap();
    let comp = s.state.active_comp.unwrap().0;
    let wide =
        s.execute("comp.new", json!({"name": "Wide", "width": 320, "height": 360, "duration": 2, "pixelAspect": 2.0})).unwrap()["comp"].as_u64().unwrap();
    s.execute("comp.open", json!({"comp": comp})).unwrap();
    let parent = s.execute("layer.addItem", json!({"item": wide})).unwrap()["layer"].as_u64().unwrap();
    s.execute("layer.setSwitch", json!({"layer": parent, "switch": "threeD", "value": true})).unwrap();
    s.execute("layer.setParent", json!({"layers": [solid], "parent": parent, "compensate": true})).unwrap();
    s.execute("layer.select", json!({"layers": [solid]})).unwrap();
    s.execute("view.3d.front", json!({})).unwrap();
    settle(&mut h);
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    let q = centre(&h, &format!("viewer.gizmo.{solid}.ring.z")) - a;
    let (sin, cos) = 30f32.to_radians().sin_cos();
    let to = egui::vec2(q.x * cos - q.y * sin, q.x * sin + q.y * cos);
    drag_with(&mut h, a + q, a + to, PointerButton::Primary, Modifiers::NONE, &[], &[]);
    let z = rot(&mut h, solid, "rotation");
    assert!((z - 30.0).abs() < 1.0, "the pointer went 30° round the ring, the layer {z}°");
}

/// A ring dragged straight through the anchor point does not flip the layer: there the pointer's
/// angle round the anchor point swings half a turn, and the turn waits until the pointer is out
/// of the ring's middle again.
#[test]
fn a_ring_dragged_through_the_anchor_point_never_flips_the_layer() {
    let (mut h, solid) = harness(1, "effectcraft");
    h.state_mut().session.execute("view.3d.default", json!({})).unwrap();
    settle(&mut h);
    let ring = centre(&h, &format!("viewer.gizmo.{solid}.ring.z"));
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    let p0 = pos3(&mut h, solid, "position");
    drag_with(&mut h, ring, a - (ring - a), PointerButton::Primary, Modifiers::NONE, &[], &[]);
    assert_eq!(pos3(&mut h, solid, "position"), p0, "the ring took the press");
    let r = rot(&mut h, solid, "rotation");
    assert!(r.abs() < 5.0, "no half turn: {r}");
}

/// Seen edge-on a ring is a line its turn could not follow: the front view offers no X or Y ring,
/// and pressing above the anchor point and dragging down moves the layer, as before rings.
#[test]
fn an_edge_on_ring_is_not_offered_and_the_press_moves_the_layer() {
    let (mut h, solid) = harness(1, "effectcraft");
    h.state_mut().session.execute("view.3d.default", json!({})).unwrap();
    settle(&mut h);
    // (the layer is centred on the view: its X and Y rings' planes hold the camera)
    assert!(!has(&h, &format!("viewer.gizmo.{solid}.ring.x")) && !has(&h, &format!("viewer.gizmo.{solid}.ring.y")), "no edge-on rings");
    assert!(has(&h, &format!("viewer.gizmo.{solid}.ring.z")), "the Z ring faces the view");
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    let p0 = pos3(&mut h, solid, "position");
    drag_with(&mut h, a + egui::vec2(0.0, -30.0), a + egui::vec2(0.0, 30.0), PointerButton::Primary, Modifiers::NONE, &[], &[]);
    let p1 = pos3(&mut h, solid, "position");
    let turned = ["rotationX", "rotationY", "rotation"].map(|r| rot(&mut h, solid, r));
    assert!(p1[1] > p0[1] + 5.0 && turned == [0.0; 3], "moved down, not turned: {p0:?} -> {p1:?}, rotations {turned:?}");
}

/// Each ring stays in the plane its own Rotation turns the layer in, not square to the turned
/// arrows: with Y Rotation 30° the X ring is still in the Orientation frame's YZ plane, edge-on
/// from the front (no ring there) and a full circle from the right (22.5 points round in a flat
/// view). Dragging it changes X Rotation alone.
#[test]
fn the_x_ring_stays_in_the_plane_x_rotation_turns() {
    let (mut h, solid) = harness(1, "effectcraft");
    h.state_mut().session.execute("prop.set", json!({"layer": solid, "path": "transform/rotationY", "value": 30.0})).unwrap();
    h.state_mut().session.execute("view.3d.default", json!({})).unwrap();
    settle(&mut h);
    assert!(!has(&h, &format!("viewer.gizmo.{solid}.ring.x")) && has(&h, &format!("viewer.gizmo.{solid}.ring.z")), "edge-on from the front");
    h.state_mut().session.execute("view.3d.right", json!({})).unwrap();
    settle(&mut h);
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    let ring = centre(&h, &format!("viewer.gizmo.{solid}.ring.x"));
    assert!((ring.distance(a) - 22.5).abs() < 0.5, "a circle facing the right view: {}", ring.distance(a));
    drag_with(&mut h, ring, a + clockwise(ring - a), PointerButton::Primary, Modifiers::NONE, &[], &[]);
    assert!(rot(&mut h, solid, "rotationX").abs() > 20.0, "X Rotation turned");
    assert_eq!((rot(&mut h, solid, "rotationY"), rot(&mut h, solid, "rotation")), (30.0, 0.0));
    assert_eq!(pos3(&mut h, solid, "orientation"), vec![0.0, 0.0, 0.0]);
}

/// The X and Y rings write X and Y Rotation, and nothing else.
#[test]
fn the_x_and_y_rings_write_x_and_y_rotation() {
    for (axis, path) in [("x", "rotationX"), ("y", "rotationY")] {
        let (mut h, solid) = harness(1, "effectcraft");
        h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
        settle(&mut h);
        let ring = centre(&h, &format!("viewer.gizmo.{solid}.ring.{axis}"));
        let a = centre(&h, &format!("viewer.anchor.{solid}"));
        drag_with(&mut h, ring, a + clockwise(ring - a), PointerButton::Primary, Modifiers::NONE, &[], &[]);
        assert!(rot(&mut h, solid, path).abs() > 20.0, "{axis}: turned {}", rot(&mut h, solid, path));
        for other in ["rotationX", "rotationY", "rotation", "orientation"].into_iter().filter(|p| *p != path) {
            let v = h.state_mut().session.execute("prop.get", json!({"layer": solid, "path": format!("transform/{other}")})).unwrap()["value"].clone();
            assert!(v == json!(0.0) || v == json!([0.0, 0.0, 0.0]), "{axis}: {other} stays {v}");
        }
    }
}

/// An inactive pane draws the rings and scale handles too, so they can be aimed at: the press
/// that makes the pane active grabs them there (DESIGN §7).
#[test]
fn rings_and_scale_handles_of_a_side_pane_work_in_the_same_press() {
    let (mut h, solid) = harness(4, "effectcraft");
    // A floor layer, so the Top pane (position 0) sees its face.
    h.state_mut().session.execute("prop.set", json!({"layer": solid, "path": "transform/rotationX", "value": 90.0})).unwrap();
    settle(&mut h);
    assert_eq!(views(&h).active(), 3);
    let ring = centre(&h, &format!("viewer.pane.0.gizmo.{solid}.ring.z"));
    let a = centre(&h, &format!("viewer.pane.0.anchor.{solid}"));
    let p0 = pos3(&mut h, solid, "position");
    drag_with(&mut h, ring, a + clockwise(ring - a), PointerButton::Primary, Modifiers::NONE, &[], &[]);
    assert_eq!(views(&h).active(), 0, "the Top pane became active");
    assert!(rot(&mut h, solid, "rotation").abs() > 45.0, "turned {}", rot(&mut h, solid, "rotation"));
    assert_eq!(rot(&mut h, solid, "rotationX"), 90.0);
    assert_eq!(pos3(&mut h, solid, "position"), p0, "did not move");
    // The Front pane (position 1), seeing the floor edge-on: its X scale handle.
    let x = centre(&h, &format!("viewer.pane.1.gizmo.{solid}.scale.x"));
    let a = centre(&h, &format!("viewer.pane.1.anchor.{solid}"));
    drag_with(&mut h, x, x + (x - a).normalized() * 36.0, PointerButton::Primary, Modifiers::NONE, &[], &[]);
    assert_eq!(views(&h).active(), 1, "the Front pane became active");
    let s = pos3(&mut h, solid, "scale");
    assert!(s[0] > 130.0 && s[1] == 100.0 && s[2] == 100.0, "{s:?}");
}

/// While a layer's mask points are selected, a press finds no gizmo on it, so a side pane shows
/// none (the press that activates the pane would move the layer freely instead). Deselecting the
/// points brings it back, and its X arrow moves the layer along X only.
#[test]
fn a_side_pane_shows_no_gizmo_while_the_layers_mask_points_are_selected() {
    let (mut h, solid) = harness(4, "effectcraft");
    // In the solid's top-left corner, clear of the arrows.
    let corners = [[10.0, 10.0], [50.0, 10.0], [50.0, 50.0], [10.0, 50.0]];
    let mask = h.state_mut().session.execute("mask.new", json!({"layer": solid, "vertices": corners, "closed": true})).unwrap()["mask"].as_u64().unwrap();
    h.state_mut().session.execute("layer.select", json!({"layers": [solid]})).unwrap();
    let all: Vec<_> = (0..4).map(|i| json!({"layer": solid, "mask": mask, "index": i})).collect();
    h.state_mut().session.execute("mask.selectVertices", json!({"vertices": all})).unwrap();
    settle(&mut h);
    assert_eq!(views(&h).active(), 3);
    // The Front pane (position 1).
    for part in ["x", "ring.z", "scale.x"] {
        assert!(!has(&h, &format!("viewer.pane.1.gizmo.{solid}.{part}")), "{part} is offered");
    }
    assert!(!has(&h, &format!("viewer.pane.1.anchor.{solid}")));
    h.state_mut().session.execute("mask.selectVertices", json!({"vertices": []})).unwrap();
    settle(&mut h);
    let x = centre(&h, &format!("viewer.pane.1.gizmo.{solid}.x"));
    let p0 = pos3(&mut h, solid, "position");
    drag_with(&mut h, x, x + egui::vec2(30.0, 0.0), PointerButton::Primary, Modifiers::NONE, &[], &[]);
    assert_eq!(views(&h).active(), 1, "the Front pane became active");
    let p1 = pos3(&mut h, solid, "position");
    assert!(p1[0] - p0[0] > 5.0 && p1[1] == p0[1] && p1[2] == p0[2], "moved along X: {p0:?} -> {p1:?}");
}

/// Option + drag on a ring or a scale handle keeps After Effects' meaning (DESIGN §6): it copies
/// the layer and turns or scales the copy, one undo step, and never orbits the view.
#[test]
fn option_drag_on_a_ring_or_a_scale_handle_turns_or_scales_a_copy() {
    let (mut h, solid) = harness(1, "aeBlender");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    settle(&mut h);
    let cam0 = views(&h).cam(View3D::Custom1, 640.0, 360.0);
    let (n, undo) = (layer_count(&h), h.state().session.history.undo.len());
    let ring = centre(&h, &format!("viewer.gizmo.{solid}.ring.z"));
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    drag_with(&mut h, ring, a + clockwise(ring - a), PointerButton::Primary, Modifiers::ALT, &[], &[]);
    assert_eq!(layer_count(&h), n + 1, "the layer was copied");
    assert_eq!(rot(&mut h, solid, "rotation"), 0.0, "the original stays");
    let copy = h.state().session.state.selected_layers[0].0;
    assert_ne!(copy, solid, "the copy is selected");
    assert!(rot(&mut h, copy, "rotation").abs() > 20.0, "the copy turned");
    assert_eq!(h.state().session.history.undo.len(), undo + 1, "copy and turn are one undo step");
    assert_eq!(views(&h).cam(View3D::Custom1, 640.0, 360.0), cam0, "no orbit");
    h.state_mut().session.execute("edit.undo", json!({})).unwrap();
    assert_eq!(layer_count(&h), n, "one undo removes the copy");
    h.state_mut().session.execute("layer.select", json!({"layers": [solid]})).unwrap();
    settle(&mut h);
    let x = centre(&h, &format!("viewer.gizmo.{solid}.scale.x"));
    drag_with(&mut h, x, x + (x - a).normalized() * 36.0, PointerButton::Primary, Modifiers::ALT, &[], &[]);
    assert_eq!(layer_count(&h), n + 1, "the layer was copied");
    assert_eq!(pos3(&mut h, solid, "scale"), vec![100.0, 100.0, 100.0], "the original stays");
    let copy = h.state().session.state.selected_layers[0].0;
    assert!(pos3(&mut h, copy, "scale")[0] > 130.0, "the copy grew");
}

/// An animated Rotation or Scale gets a keyframe at the current time, as the Rotation tool and the
/// box handles give it.
#[test]
fn an_animated_rotation_or_scale_gets_a_key_at_the_current_time() {
    let (mut h, solid) = harness(1, "effectcraft");
    for (path, value) in [("transform/rotation", json!(0.0)), ("transform/scale", json!([100.0, 100.0, 100.0]))] {
        h.state_mut().session.execute("prop.addKey", json!({"layer": solid, "path": path, "time": 0.0, "value": value})).unwrap();
    }
    h.state_mut().session.execute("time.set", json!({"time": 1.0})).unwrap();
    // (on the comp's frame nearest 1 s)
    let now = h.state().session.time().seconds();
    assert!(now > 0.5, "{now}");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    settle(&mut h);
    let keys = |h: &mut Harness<'_, EffectcraftApp>, path: &str| -> Vec<f64> {
        let got = h.state_mut().session.execute("prop.get", json!({"layer": solid, "path": path})).unwrap();
        got["keys"].as_array().unwrap().iter().map(|k| k["time"].as_f64().unwrap()).collect()
    };
    let ring = centre(&h, &format!("viewer.gizmo.{solid}.ring.z"));
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    drag_with(&mut h, ring, a + clockwise(ring - a), PointerButton::Primary, Modifiers::NONE, &[], &[]);
    assert_eq!(keys(&mut h, "transform/rotation"), vec![0.0, now], "a key at the current time");
    assert!(rot(&mut h, solid, "rotation").abs() > 20.0);
    settle(&mut h);
    let x = centre(&h, &format!("viewer.gizmo.{solid}.scale.x"));
    drag_with(&mut h, x, x + (x - a).normalized() * 36.0, PointerButton::Primary, Modifiers::NONE, &[], &[]);
    assert_eq!(keys(&mut h, "transform/scale"), vec![0.0, now], "a key at the current time");
    let first = h.state_mut().session.execute("prop.get", json!({"layer": solid, "path": "transform/scale", "time": 0.0})).unwrap()["value"].clone();
    assert_eq!(first, json!([100.0, 100.0, 100.0]), "the key at 0 s is unchanged");
}

/// Dragging a scale handle past the anchor point stops at 1%: the layer never flips or vanishes.
#[test]
fn a_scale_handle_stops_at_one_percent() {
    let (mut h, solid) = harness(1, "effectcraft");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    settle(&mut h);
    let x = centre(&h, &format!("viewer.gizmo.{solid}.scale.x"));
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    drag_with(&mut h, x, x - (x - a).normalized() * 200.0, PointerButton::Primary, Modifiers::NONE, &[], &[]);
    let s = pos3(&mut h, solid, "scale");
    assert!((s[0] - 1.0).abs() < 1e-9 && s[1] == 100.0 && s[2] == 100.0, "{s:?}");
}

/// Rings and scale handles belong to unlocked 3D layers only; the arrows of a locked layer stay
/// on screen as before but take no press.
/// A primary drag from `from` by way of `mid` to `to`, where the button goes up. With `moving` the
/// pointer is still on its way as the button goes up: the last stretch and the release arrive in
/// one frame. Without it the pointer is on `to` a frame before the release.
fn drag_released(h: &mut Harness<'_, EffectcraftApp>, [from, mid, to]: [Pos2; 3], moving: bool) {
    use egui::Event;
    h.event(Event::PointerMoved(from));
    h.step();
    h.event(Event::PointerButton { pos: from, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.step();
    h.event(Event::PointerMoved(mid));
    h.step();
    let release = Event::PointerButton { pos: to, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE };
    if moving {
        // (the harness gives every queued event a frame of its own: these two share one)
        h.input_mut().events.extend([Event::PointerMoved(to), release]);
    } else {
        h.event(Event::PointerMoved(to));
        h.event(release);
    }
    h.run_steps(3);
}

/// A scale handle released while the pointer is still moving scales by the whole drag, up to where
/// the button went up, as it does when the pointer rests there a frame before.
#[test]
fn a_scale_handle_released_on_the_move_scales_up_to_the_release() {
    let (mut h, solid) = harness(1, "effectcraft");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    settle(&mut h);
    let handle = centre(&h, &format!("viewer.gizmo.{solid}.scale.x"));
    let out = (handle - centre(&h, &format!("viewer.anchor.{solid}"))).normalized();
    let mut pulled = |moving: bool| {
        drag_released(&mut h, [handle, handle + out * 30.0, handle + out * 60.0], moving);
        let s = pos3(&mut h, solid, "scale");
        h.state_mut().session.execute("edit.undo", json!({})).unwrap();
        settle(&mut h);
        s
    };
    let (rested, moving) = (pulled(false), pulled(true));
    assert!(rested[0] > pos3(&mut h, solid, "scale")[0], "the handle took the press: {rested:?}");
    assert!((moving[0] - rested[0]).abs() < 0.5, "released on the move X is {}, rested first {}", moving[0], rested[0]);
}

#[test]
fn two_d_and_locked_layers_have_no_rings_or_scale_handles() {
    let (mut h, solid) = harness(1, "effectcraft");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    settle(&mut h);
    let parts =
        |h: &Harness<'_, EffectcraftApp>| ["ring.x", "ring.y", "ring.z", "scale.x", "scale.y", "scale.z"].map(|p| has(h, &format!("viewer.gizmo.{solid}.{p}")));
    assert_eq!(parts(&h), [true; 6], "an unlocked 3D layer has all of them");
    h.state_mut().session.execute("layer.setSwitch", json!({"layer": solid, "switch": "locked", "value": true})).unwrap();
    settle(&mut h);
    assert_eq!(parts(&h), [false; 6], "locked");
    h.state_mut().session.execute("layer.setSwitch", json!({"layer": solid, "switch": "locked", "value": false})).unwrap();
    h.state_mut().session.execute("layer.setSwitch", json!({"layer": solid, "switch": "threeD", "value": false})).unwrap();
    settle(&mut h);
    assert!(has(&h, &format!("viewer.anchor.{solid}")), "the 2D layer is still selected");
    assert_eq!(parts(&h), [false; 6], "2D");
}

/// Seen from the front, the X and Y rings are edge-on: lines through the anchor point. A press on
/// the anchor point still drags the layer freely, as the inner part of the arrows leaves it.
#[test]
fn a_press_on_the_anchor_point_still_moves_the_layer() {
    let (mut h, solid) = harness(1, "effectcraft");
    h.state_mut().session.execute("view.3d.default", json!({})).unwrap();
    settle(&mut h);
    let a: Pos2 = centre(&h, &format!("viewer.anchor.{solid}"));
    let p0 = pos3(&mut h, solid, "position");
    drag_with(&mut h, a, a + egui::vec2(30.0, 20.0), PointerButton::Primary, Modifiers::NONE, &[], &[]);
    let p1 = pos3(&mut h, solid, "position");
    assert!((p1[0] - p0[0]).abs() > 5.0 && (p1[1] - p0[1]).abs() > 5.0, "moved: {p0:?} -> {p1:?}");
    for r in ["rotationX", "rotationY", "rotation"] {
        assert_eq!(rot(&mut h, solid, r), 0.0, "{r}");
    }
}

/// A solid turned 45° about Z, seen from the front view.
fn turned_solid() -> (Harness<'static, EffectcraftApp>, u64) {
    let (mut h, solid) = harness(1, "effectcraft");
    h.state_mut().session.execute("prop.set", json!({"layer": solid, "path": "transform/rotation", "value": 45.0})).unwrap();
    h.state_mut().session.execute("view.3d.front", json!({})).unwrap();
    settle(&mut h);
    (h, solid)
}

#[test]
fn the_x_key_follows_the_axes_switch_on_a_rotated_layer() {
    let (mut h, solid) = turned_solid();
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    let p0 = pos3(&mut h, solid, "position");
    drag_with(&mut h, a, a + egui::vec2(40.0, 0.0), PointerButton::Primary, Modifiers::NONE, &[], &[egui::Key::X]);
    let p1 = pos3(&mut h, solid, "position");
    assert!((p1[0] - p0[0]).abs() > 5.0, "the layer moved: {p0:?} -> {p1:?}");
    assert!((p1[1] - p0[1]).abs() < 1e-6, "World: X held moves on world X only: {p0:?} -> {p1:?}");
    h.state_mut().session.execute("edit.undo", json!({})).unwrap();
    h.state_mut().session.execute("view.axisSpace", json!({"value": "object"})).unwrap();
    settle(&mut h);
    drag_with(&mut h, a, a + egui::vec2(40.0, 0.0), PointerButton::Primary, Modifiers::NONE, &[], &[egui::Key::X]);
    let p2 = pos3(&mut h, solid, "position");
    let (dx, dy) = (p2[0] - p0[0], p2[1] - p0[1]);
    assert!(dx.abs() > 5.0 && (dy.abs() - dx.abs()).abs() < 1e-3 * dx.abs().max(1.0), "Object: moves along the layer's own X, tilted 45°: {dx} {dy}");
}

#[test]
fn the_arrows_and_the_toolbar_follow_the_switch() {
    let (mut h, solid) = turned_solid();
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    let world = centre(&h, &format!("viewer.gizmo.{solid}.x")) - a;
    assert!(world.y.abs() < 1.0 && world.x.abs() > 20.0, "World: the X arrow is level: {world:?}");
    click_id(&mut h, "viewer.axisSpace.object");
    settle(&mut h);
    let object = centre(&h, &format!("viewer.gizmo.{solid}.x")) - a;
    assert!((object.y.abs() - object.x.abs()).abs() < 2.0 && object.x.abs() > 20.0, "Object: the X arrow tilts 45°: {object:?}");
    assert_eq!(h.state().session.prefs.three_d.axis_space, "object");
    click_id(&mut h, "viewer.axisSpace.world");
    settle(&mut h);
    assert_eq!(h.state().session.prefs.three_d.axis_space, "world");
    let back = centre(&h, &format!("viewer.gizmo.{solid}.x")) - a;
    assert!(back.y.abs() < 1.0, "World again: {back:?}");
}

#[test]
fn scale_handles_stay_on_the_layers_own_axes_in_world_mode() {
    let (mut h, solid) = turned_solid();
    assert_eq!(h.state().session.prefs.three_d.axis_space, "world");
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    let x = centre(&h, &format!("viewer.gizmo.{solid}.scale.x"));
    let d = x - a;
    assert!(d.length() > 30.0 && (d.y.abs() - d.x.abs()).abs() < 2.0, "the X scale handle sits on the layer's tilted X: {d:?}");
    let s0 = pos3(&mut h, solid, "scale");
    drag_with(&mut h, x, x + d.normalized() * 30.0, PointerButton::Primary, Modifiers::NONE, &[], &[]);
    let s1 = pos3(&mut h, solid, "scale");
    assert!(s1[0] > s0[0] + 5.0 && s1[1] == s0[1] && s1[2] == s0[2], "only X scaled: {s0:?} -> {s1:?}");
}

/// The Gizmo switch picks what a selected 3D layer's gizmo offers: Move the axis arrows, Rotate the
/// rings, Scale the scale handles (on their axes); a press takes only what is offered, in every pane.
#[test]
fn the_gizmo_switch_offers_arrows_rings_or_scale_handles() {
    let (mut h, solid) = crate::ui_multiview::harness(4, "effectcraft");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    settle(&mut h);
    let ids = |h: &Harness<'_, EffectcraftApp>| {
        ["x", "y", "z"].map(|a| {
            (
                has(h, &format!("viewer.gizmo.{solid}.{a}")),
                has(h, &format!("viewer.gizmo.{solid}.ring.{a}")),
                has(h, &format!("viewer.gizmo.{solid}.scale.{a}")),
            )
        })
    };
    assert_eq!(h.state().session.prefs.three_d.gizmo_mode, "move", "the default");
    assert!(ids(&h).iter().all(|&(arrow, ring, scale)| arrow && !ring && !scale), "Move: arrows only: {:?}", ids(&h));
    click_id(&mut h, "viewer.gizmoMode.rotate");
    settle(&mut h);
    assert_eq!(h.state().session.prefs.three_d.gizmo_mode, "rotate");
    let now = ids(&h);
    assert!(now.iter().all(|&(arrow, _, scale)| !arrow && !scale), "Rotate: no arrows or scale handles: {now:?}");
    assert!(now.iter().any(|&(_, ring, _)| ring), "Rotate: rings: {now:?}");
    click_id(&mut h, "viewer.gizmoMode.scale");
    settle(&mut h);
    let now = ids(&h);
    assert!(now.iter().all(|&(arrow, ring, _)| !arrow && !ring), "Scale: the arrows are not grabbed, no rings: {now:?}");
    assert!(now.iter().any(|&(_, _, scale)| scale), "Scale: handles: {now:?}");
    // The side panes offer the same.
    assert!(h.state().auto.find(&format!("viewer.pane.0.gizmo.{solid}.x")).is_none(), "a side pane's arrows are not grabbed in Scale");
    // Without a value the command takes the next mode, round to Move; an unknown one is an error.
    h.state_mut().session.execute("view.gizmoMode", json!({})).unwrap();
    assert_eq!(h.state().session.prefs.three_d.gizmo_mode, "move");
    assert!(h.state_mut().session.execute("view.gizmoMode", json!({"value": "shear"})).is_err());
}

/// In Rotate a drag on a ring turns the layer, and a press where an arrow would be moves nothing
/// by an axis (the arrows are not there); in Scale a handle scales and the arrow's shaft is no handle.
#[test]
fn rotate_and_scale_modes_drag_their_own_parts() {
    let (mut h, solid) = crate::ui_multiview::harness(1, "effectcraft");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    h.state_mut().session.execute("view.gizmoMode", json!({"value": "rotate"})).unwrap();
    settle(&mut h);
    let before = rot(&mut h, solid, "rotation");
    let ring = centre(&h, &format!("viewer.gizmo.{solid}.ring.z"));
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    drag_with(&mut h, ring, a + (ring - a).rot90(), PointerButton::Primary, Modifiers::NONE, &[], &[]);
    settle(&mut h);
    assert_ne!(rot(&mut h, solid, "rotation"), before, "the ring turned the layer");
    h.state_mut().session.execute("view.gizmoMode", json!({"value": "scale"})).unwrap();
    settle(&mut h);
    let s0 = pos3(&mut h, solid, "scale");
    let handle = centre(&h, &format!("viewer.gizmo.{solid}.scale.x"));
    let anchor = centre(&h, &format!("viewer.anchor.{solid}"));
    drag_with(&mut h, handle, handle + (handle - anchor).normalized() * 36.0, PointerButton::Primary, Modifiers::NONE, &[], &[]);
    assert!(pos3(&mut h, solid, "scale")[0] > s0[0], "the handle scaled the layer");
}

/// Line pieces the frame paints in the X axis' red (an arrow is three: its shaft and its two barbs).
fn red_pieces(h: &Harness<'_, EffectcraftApp>) -> usize {
    let red = egui::Color32::from_rgb(0xe0, 0x50, 0x50);
    h.output().shapes.iter().filter(|c| matches!(&c.shape, egui::Shape::LineSegment { stroke, .. } if stroke.color == red)).count()
}

/// Paths the frame paints in the X axis' red (a ring is one).
fn red_paths(h: &Harness<'_, EffectcraftApp>) -> usize {
    let red = egui::Color32::from_rgb(0xe0, 0x50, 0x50);
    h.output().shapes.iter().filter(|c| matches!(&c.shape, egui::Shape::Path(p) if p.stroke.color == egui::epaint::ColorMode::Solid(red))).count()
}

/// A locked 3D layer keeps its arrows on screen in every mode of the Gizmo switch, Rotate included,
/// and never shows a ring. Breaks if the Rotate mode drops the arrows before looking at the lock
/// (`gizmo3d::gizmo`).
#[test]
fn a_locked_layer_keeps_its_arrows_in_every_mode() {
    let locked_pieces = |mode: &str| {
        let (mut h, solid) = crate::ui_multiview::harness(1, "effectcraft");
        h.state_mut().session.execute("view.gizmoMode", json!({"value": mode})).unwrap();
        h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
        h.state_mut().session.execute("layer.setSwitch", json!({"layer": solid, "switch": "locked", "value": true})).unwrap();
        settle(&mut h);
        (red_pieces(&h), red_paths(&h))
    };
    let (in_move, _) = locked_pieces("move");
    for mode in ["scale", "rotate", "all"] {
        let (pieces, paths) = locked_pieces(mode);
        assert_eq!(pieces, in_move, "a locked layer in {mode} paints its X arrow as in Move");
        assert_eq!(paths, 0, "a locked layer in {mode} shows no ring");
    }
}

/// One drag from `from` to `to` in a single step, as a fast pointer makes it between two frames.
fn jump(h: &mut Harness<'_, EffectcraftApp>, from: Pos2, to: Pos2) {
    h.event(egui::Event::PointerMoved(from));
    h.step();
    h.event(egui::Event::PointerButton { pos: from, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.step();
    h.event(egui::Event::PointerMoved(to));
    h.step();
    h.event(egui::Event::PointerButton { pos: to, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(3);
}

/// One frame can carry the pointer from one side of the anchor point to the other without a
/// sample in the ring's middle: the way between the two counts, not only where it ends.
#[test]
fn a_fast_ring_drag_across_the_middle_does_not_flip_the_layer() {
    let (mut h, solid) = harness(1, "effectcraft");
    h.state_mut().session.execute("view.3d.default", json!({})).unwrap();
    settle(&mut h);
    let ring = centre(&h, &format!("viewer.gizmo.{solid}.ring.z"));
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    jump(&mut h, ring, a - (ring - a));
    let r = rot(&mut h, solid, "rotation");
    assert!(r.abs() < 45.0, "no half turn: {r}");
}

/// The handle at Scale 0 lies where it lies at Scale 100 (the layer's own axis), and dragging it
/// outward brings the axis back, one axis or (Shift) all of them.
#[test]
fn a_scale_handle_brings_a_layer_back_from_scale_zero() {
    let (mut h, solid) = harness(1, "effectcraft");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    settle(&mut h);
    let way = |h: &Harness<'_, EffectcraftApp>, axis: &str| {
        (centre(h, &format!("viewer.gizmo.{solid}.scale.{axis}")) - centre(h, &format!("viewer.anchor.{solid}"))).normalized()
    };
    let full = [way(&h, "x"), way(&h, "y")];
    for (scale, mods) in [([0.0, 100.0, 100.0], Modifiers::NONE), ([0.0, 0.0, 0.0], Modifiers::SHIFT)] {
        h.state_mut().session.execute("prop.set", json!({"layer": solid, "path": "transform/scale", "value": scale})).unwrap();
        settle(&mut h);
        assert!(way(&h, "x").dot(full[0]) > 0.99, "{scale:?}: X stays on its axis");
        if mods.shift {
            assert!(way(&h, "y").dot(full[1]) > 0.99, "{scale:?}: Y stays on its axis");
        }
        let x = centre(&h, &format!("viewer.gizmo.{solid}.scale.x"));
        let to = x + way(&h, "x") * 36.0;
        drag_with(&mut h, x, to, PointerButton::Primary, mods, &[], &[]);
        let s = pos3(&mut h, solid, "scale");
        assert!(s[0] > 10.0, "{scale:?}: X grew: {s:?}");
        assert!(!mods.shift || (s[1] > 10.0 && s[2] > 10.0), "{scale:?}: every axis grew: {s:?}");
    }
}

/// With the Rotation tool the selected 3D layer shows its rings, and a drag on one turns the
/// matching rotation; the Move | Rotate | Scale preference is left as it was.
#[test]
fn the_rotation_tool_shows_and_grabs_the_rings() {
    let (mut h, solid) = crate::ui_multiview::harness(1, "effectcraft");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    let mode = h.state().session.prefs.three_d.gizmo_mode.clone();
    h.state_mut().ui.tool = Tool::Rotate;
    settle(&mut h);
    assert!(!has(&h, &format!("viewer.gizmo.{solid}.x")), "no arrow that takes no press");
    let ring = centre(&h, &format!("viewer.gizmo.{solid}.ring.z"));
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    drag_with(&mut h, ring, a + clockwise(ring - a), PointerButton::Primary, Modifiers::NONE, &[], &[]);
    assert!(rot(&mut h, solid, "rotation").abs() > 20.0, "the Z ring turned Rotation");
    assert_eq!((rot(&mut h, solid, "rotationX"), rot(&mut h, solid, "rotationY")), (0.0, 0.0));
    assert_eq!(h.state().session.prefs.three_d.gizmo_mode, mode, "the preference is untouched");
}

/// A click on a ring outside the layer keeps the selection; a click beside it does not.
#[test]
fn a_click_on_a_ring_keeps_the_selection() {
    let (mut h, solid) = harness(1, "effectcraft");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    // Small enough that the rings lie outside it.
    h.state_mut().session.execute("prop.set", json!({"layer": solid, "path": "transform/scale", "value": [10.0, 10.0, 100.0]})).unwrap();
    settle(&mut h);
    let selected = h.state().session.state.selected_layers.clone();
    click_id(&mut h, &format!("viewer.gizmo.{solid}.ring.z"));
    assert_eq!(h.state().session.state.selected_layers, selected, "the ring's click");
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    jump(&mut h, a + egui::vec2(150.0, 90.0), a + egui::vec2(150.0, 90.0));
    assert!(h.state().session.state.selected_layers.is_empty(), "a click beside the gizmo still deselects");
}

/// A double-click on a ring over a precomp opens nothing.
#[test]
fn a_double_click_on_a_ring_over_a_precomp_opens_nothing() {
    let mut s = Session::default();
    let inner = s.execute("comp.new", json!({"name": "Inner", "width": 640, "height": 360, "duration": 2})).unwrap()["comp"].as_u64().unwrap();
    s.execute("comp.new", json!({"name": "C", "width": 640, "height": 360, "duration": 2})).unwrap();
    s.execute("layer.addItem", json!({"item": inner})).unwrap();
    let solid = s.execute("layer.newSolid", json!({"color": "#ff0000", "width": 20, "height": 20})).unwrap()["layer"].as_u64().unwrap();
    s.execute("layer.setSwitch", json!({"layer": solid, "switch": "threeD", "value": true})).unwrap();
    s.execute("layer.select", json!({"layers": [solid]})).unwrap();
    s.execute("view.gizmoMode", json!({"value": "rotate"})).unwrap();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1600.0, 1000.0))
        .with_context_setup(effectcraft_ui_egui::framework::install_headless)
        .build_eframe(|_| EffectcraftApp::new(s));
    settle(&mut h);
    let main = h.state().session.active_comp_id();
    let at = centre(&h, &format!("viewer.gizmo.{solid}.ring.z"));
    h.event(egui::Event::PointerMoved(at));
    h.step();
    // Both clicks in one frame, so they count as a double-click at the harness's long steps.
    for pressed in [true, false, true, false] {
        h.input_mut().events.push(egui::Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
    }
    h.run_steps(3);
    assert_eq!(h.state().session.active_comp_id(), main, "the precomp stayed closed");
}

/// A ring or scale handle drag turns or scales every selected 3D layer from its own value, as one
/// undo step; a locked layer stays, and so does a 2D layer, except under the Z ring.
#[test]
fn a_ring_or_scale_drag_takes_every_selected_3d_layer() {
    let (mut h, solid) = harness(1, "effectcraft");
    let s = &mut h.state_mut().session;
    let mut add = |x: f64, three_d: bool| {
        let id = s.execute("layer.newSolid", json!({"color": "#00ff00", "width": 60, "height": 60})).unwrap()["layer"].as_u64().unwrap();
        s.execute("layer.setSwitch", json!({"layer": id, "switch": "threeD", "value": three_d})).unwrap();
        let position = if three_d { json!([x, 90.0, 0.0]) } else { json!([x, 90.0]) };
        s.execute("prop.set", json!({"layer": id, "path": "transform/position", "value": position})).unwrap();
        id
    };
    let (other, locked, flat) = (add(100.0, true), add(540.0, true), add(320.0, false));
    s.execute("prop.set", json!({"layer": other, "path": "transform/rotation", "value": 20.0})).unwrap();
    s.execute("layer.setSwitch", json!({"layer": locked, "switch": "lock", "value": true})).unwrap();
    s.execute("layer.select", json!({"layers": [solid, other, locked, flat]})).unwrap();
    s.execute("view.3d.custom1", json!({})).unwrap();
    settle(&mut h);
    let ring = centre(&h, &format!("viewer.gizmo.{solid}.ring.z"));
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    drag_with(&mut h, ring, a + clockwise(ring - a), PointerButton::Primary, Modifiers::NONE, &[], &[]);
    let turned = rot(&mut h, solid, "rotation");
    assert!(turned.abs() > 20.0, "turned {turned}");
    assert!((rot(&mut h, other, "rotation") - turned - 20.0).abs() < 1e-6, "the difference stays");
    assert_eq!(rot(&mut h, locked, "rotation"), 0.0);
    assert!((rot(&mut h, flat, "rotation") - turned).abs() < 1e-6, "the Z ring takes the 2D layer too");
    h.state_mut().session.execute("edit.undo", json!({})).unwrap();
    assert_eq!((rot(&mut h, solid, "rotation"), rot(&mut h, other, "rotation")), (0.0, 20.0), "one undo step");
    settle(&mut h);
    let x = centre(&h, &format!("viewer.gizmo.{solid}.scale.x"));
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    drag_with(&mut h, x, x + (x - a).normalized() * 36.0, PointerButton::Primary, Modifiers::NONE, &[], &[]);
    assert!(pos3(&mut h, other, "scale")[0] > 130.0, "the other selected layer scaled");
    assert_eq!(pos3(&mut h, flat, "scale")[0], 100.0, "the 2D layer is not scaled");
    assert_eq!(pos3(&mut h, locked, "scale")[0], 100.0);
}

/// A front view with three solids selected: the ring harness's 3D one, another 3D one (Rotation
/// 10°) and a 2D one (Rotation 20°).
fn three_selected() -> (Harness<'static, EffectcraftApp>, [u64; 3]) {
    let (mut h, a) = harness(1, "effectcraft");
    let s = &mut h.state_mut().session;
    let mut add = |x: f64, r: f64, three_d: bool| {
        let id = s.execute("layer.newSolid", json!({"color": "#00ff00", "width": 60, "height": 60})).unwrap()["layer"].as_u64().unwrap();
        s.execute("layer.setSwitch", json!({"layer": id, "switch": "threeD", "value": three_d})).unwrap();
        let position = if three_d { json!([x, 90.0, 0.0]) } else { json!([x, 90.0]) };
        s.execute("prop.set", json!({"layer": id, "path": "transform/position", "value": position})).unwrap();
        s.execute("prop.set", json!({"layer": id, "path": "transform/rotation", "value": r})).unwrap();
        id
    };
    let (b, flat) = (add(100.0, 10.0, true), add(540.0, 20.0, false));
    s.execute("layer.select", json!({"layers": [a, b, flat]})).unwrap();
    settle(&mut h);
    (h, [a, b, flat])
}

/// A quarter turn of the pointer clockwise round the Z ring of `layer`.
fn turn_z_ring(h: &mut Harness<'_, EffectcraftApp>, layer: u64) {
    let ring = centre(h, &format!("viewer.gizmo.{layer}.ring.z"));
    let a = centre(h, &format!("viewer.anchor.{layer}"));
    drag_with(h, ring, a + clockwise(ring - a), PointerButton::Primary, Modifiers::NONE, &[], &[]);
}

/// Under a parent mirrored left to right a layer's Rotation runs the other way on screen: the ring of
/// another selected layer turns it the same way on screen, so its value goes the other way.
#[test]
fn a_ring_turns_a_selected_layer_under_a_mirrored_parent_the_same_way_on_screen() {
    let (mut h, [a, b, _]) = three_selected();
    let s = &mut h.state_mut().session;
    let mirror = s.execute("layer.newNull", json!({})).unwrap()["layer"].as_u64().unwrap();
    s.execute("layer.setParent", json!({"layers": [b], "parent": mirror})).unwrap();
    s.execute("prop.set", json!({"layer": mirror, "path": "transform/scale", "value": [-100.0, 100.0]})).unwrap();
    s.execute("layer.select", json!({"layers": [a, b]})).unwrap();
    settle(&mut h);
    let b0 = rot(&mut h, b, "rotation");
    turn_z_ring(&mut h, a);
    let r = rot(&mut h, a, "rotation");
    assert!(r.abs() > 20.0, "the grabbed layer turned: {r}");
    assert!((rot(&mut h, b, "rotation") - b0 + r).abs() < 1e-6, "the mirrored layer's value goes the other way");
}

/// The Z ring turns every selected layer the way the pointer goes, also where one of them shows its back
/// (turned half round by its Y Rotation or its Orientation), so that its Rotation runs the other way on
/// screen. Breaks if only a mirrored parent counts.
#[test]
fn a_z_ring_turns_layers_seen_from_the_front_and_the_back_the_same_way_on_screen() {
    for (a_back, b_back) in [(false, true), (true, false), (true, true)] {
        let (mut h, [a, b, flat]) = three_selected();
        let s = &mut h.state_mut().session;
        if a_back {
            s.execute("prop.set", json!({"layer": a, "path": "transform/rotationY", "value": 180.0})).unwrap();
        }
        if b_back {
            s.execute("prop.set", json!({"layer": b, "path": "transform/orientation", "value": [0.0, 180.0, 0.0]})).unwrap();
        }
        settle(&mut h);
        turn_z_ring(&mut h, a);
        // What each layer's Rotation says, as a turn clockwise on screen.
        let seen = |back: bool, value: f64| if back { -value } else { value };
        let went = seen(a_back, rot(&mut h, a, "rotation"));
        assert!(went > 20.0, "backs {a_back} {b_back}: the grabbed layer turned with the pointer: {went}");
        let other = seen(b_back, rot(&mut h, b, "rotation") - 10.0);
        let two_d = rot(&mut h, flat, "rotation") - 20.0;
        assert!((other - went).abs() < 1e-6, "backs {a_back} {b_back}: the other 3D layer turned {other}, the grabbed one {went}");
        assert!((two_d - went).abs() < 1e-6, "backs {a_back} {b_back}: the 2D layer turned {two_d}, the grabbed one {went}");
    }
}

/// A ring over a mask's outline takes the press, as the pointer there says: the layer turns and
/// the mask stays.
#[test]
fn a_ring_over_a_mask_outline_takes_the_press() {
    let mut s = Session::default();
    s.execute("comp.new", json!({"name": "C", "width": 640, "height": 360, "duration": 2})).unwrap();
    let solid = s.execute("layer.newSolid", json!({"color": "#ff0000", "width": 200, "height": 200})).unwrap()["layer"].as_u64().unwrap();
    s.execute("layer.setSwitch", json!({"layer": solid, "switch": "threeD", "value": true})).unwrap();
    s.execute("layer.select", json!({"layers": [solid]})).unwrap();
    s.execute("view.gizmoMode", json!({"value": "all"})).unwrap();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1600.0, 1000.0))
        .with_context_setup(effectcraft_ui_egui::framework::install_headless)
        .build_eframe(|_| EffectcraftApp::new(s));
    settle(&mut h);
    let ring = centre(&h, &format!("viewer.gizmo.{solid}.ring.z"));
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    // The mask's left edge runs through that point of the ring (the solid's corner is at comp
    // (220, 80), and with no camera layer the view shows its plane as the comp does).
    let q = effectcraft_ui_egui::panels::viewer::screen_to_comp(&h.ctx, ring).unwrap();
    let (x, y) = (q[0] - 220.0, q[1] - 80.0);
    let corners = [[x, y - 30.0], [x + 60.0, y - 30.0], [x + 60.0, y + 30.0], [x, y + 30.0]];
    let mask = h.state_mut().session.execute("mask.new", json!({"layer": solid, "vertices": corners, "closed": true})).unwrap()["mask"].as_u64().unwrap();
    h.state_mut().session.execute("layer.select", json!({"layers": [solid]})).unwrap();
    h.state_mut().session.execute("mask.selectVertices", json!({"vertices": []})).unwrap();
    settle(&mut h);
    let points = |h: &Harness<'_, EffectcraftApp>| {
        let comp = h.state().session.active_comp().unwrap();
        let l = comp.layer(effectcraft_engine::project::LayerId(solid)).unwrap();
        l.masks().unwrap().groups().find(|g| g.uid == mask).unwrap().get("path").unwrap().value.as_path().unwrap().vertices.clone()
    };
    let before = points(&h);
    // A double-click there is the ring's too: the mask gets no Free Transform box.
    h.event(egui::Event::PointerMoved(ring));
    h.step();
    for pressed in [true, false, true, false] {
        h.input_mut().events.push(egui::Event::PointerButton { pos: ring, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
    }
    h.run_steps(3);
    assert!(h.state().session.state.selected_vertices.is_empty(), "the double-click took no mask points");
    settle(&mut h);
    drag_with(&mut h, ring, a + clockwise(ring - a), PointerButton::Primary, Modifiers::NONE, &[], &[]);
    assert_eq!(points(&h), before, "the mask stays");
    assert!(rot(&mut h, solid, "rotation").abs() > 20.0, "the ring turned the layer");
}

/// How far (points) the gizmo part `part` of `layer` lies from its anchor point.
fn reach(h: &Harness<'_, EffectcraftApp>, layer: u64, part: &str) -> f32 {
    centre(h, &format!("viewer.gizmo.{layer}.{part}")).distance(centre(h, &format!("viewer.anchor.{layer}")))
}

/// The scale handles of a strongly enlarged layer stay by its anchor point, not ten arrows out.
#[test]
fn the_scale_handles_of_an_enlarged_layer_stay_in_reach() {
    let (mut h, solid) = crate::ui_multiview::harness(1, "effectcraft");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    h.state_mut().session.execute("view.gizmoMode", json!({"value": "scale"})).unwrap();
    h.state_mut().session.execute("prop.set", json!({"layer": solid, "path": "transform/scale", "value": [1000.0, 1000.0, 1000.0]})).unwrap();
    settle(&mut h);
    for part in ["scale.x", "scale.y", "scale.z"] {
        let d = reach(&h, solid, part);
        assert!(d < 100.0, "{part} is {d} points out");
    }
}

/// A parent's Scale sizes neither the rings nor the scale handles of its child.
#[test]
fn a_scaled_parent_leaves_the_rings_and_scale_handles_readable() {
    for scale in [1000.0, 3.0] {
        let (mut h, solid) = crate::ui_multiview::harness(1, "effectcraft");
        let s = &mut h.state_mut().session;
        let rig = s.execute("layer.newNull", json!({})).unwrap()["layer"].as_u64().unwrap();
        s.execute("layer.setSwitch", json!({"layer": rig, "switch": "threeD", "value": true})).unwrap();
        s.execute("prop.set", json!({"layer": rig, "path": "transform/position", "value": [320.0, 180.0, 0.0]})).unwrap();
        s.execute("layer.setParent", json!({"layers": [solid], "parent": rig, "compensate": true})).unwrap();
        s.execute("prop.set", json!({"layer": rig, "path": "transform/scale", "value": [scale, scale, scale]})).unwrap();
        s.execute("layer.select", json!({"layers": [solid]})).unwrap();
        s.execute("view.3d.custom1", json!({})).unwrap();
        for (mode, part) in [("rotate", "ring.z"), ("scale", "scale.x")] {
            h.state_mut().session.execute("view.gizmoMode", json!({"value": mode})).unwrap();
            settle(&mut h);
            let d = reach(&h, solid, part);
            assert!(d > 10.0 && d < 100.0, "parent at {scale}%: {part} is {d} points out");
        }
    }
}

/// The harness in the Gizmo switch's Scale mode, seen from the first custom view.
fn scale_mode() -> (Harness<'static, EffectcraftApp>, u64) {
    let (mut h, solid) = crate::ui_multiview::harness(1, "effectcraft");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    h.state_mut().session.execute("view.gizmoMode", json!({"value": "scale"})).unwrap();
    settle(&mut h);
    (h, solid)
}

/// In Scale the whole line out to a handle's square scales its axis; only the part next to the
/// anchor point stays the anchor point's, which moves the layer. Breaks if the line takes no press:
/// a pull on it then moved the layer.
#[test]
fn in_scale_mode_the_line_to_a_handle_scales_too() {
    for axis in 0..3 {
        let (mut h, solid) = scale_mode();
        let a = centre(&h, &format!("viewer.anchor.{solid}"));
        let way = centre(&h, &format!("viewer.gizmo.{solid}.scale.{}", ["x", "y", "z"][axis])) - a;
        let (s0, p0) = (pos3(&mut h, solid, "scale"), pos3(&mut h, solid, "position"));
        let from = a + way * 0.6;
        drag_with(&mut h, from, from + way.normalized() * 36.0, PointerButton::Primary, Modifiers::NONE, &[], &[]);
        let (s1, p1) = (pos3(&mut h, solid, "scale"), pos3(&mut h, solid, "position"));
        assert_eq!(p1, p0, "axis {axis}: the layer stays where it is");
        assert!((0..3).all(|k| if k == axis { s1[k] > s0[k] + 5.0 } else { s1[k] == s0[k] }), "axis {axis}: only its own scale grows: {s0:?} -> {s1:?}");
    }
    let (mut h, solid) = scale_mode();
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    let (s0, p0) = (pos3(&mut h, solid, "scale"), pos3(&mut h, solid, "position"));
    drag_with(&mut h, a, a + egui::vec2(30.0, 0.0), PointerButton::Primary, Modifiers::NONE, &[], &[]);
    assert_eq!(pos3(&mut h, solid, "scale"), s0);
    assert_ne!(pos3(&mut h, solid, "position"), p0, "the anchor point still moves the layer");
}

/// In Scale the handles rest where they are whatever the layer's Scale is, and the one being pulled
/// goes along with the pointer until it is let go.
#[test]
fn in_scale_mode_a_handle_keeps_its_place_and_follows_the_pull() {
    let (mut h, solid) = scale_mode();
    let rest = ["scale.x", "scale.y", "scale.z"].map(|p| reach(&h, solid, p));
    for scale in [300.0, 20.0, 100.0] {
        h.state_mut().session.execute("prop.set", json!({"layer": solid, "path": "transform/scale", "value": [scale, scale, scale]})).unwrap();
        settle(&mut h);
        let now = ["scale.x", "scale.y", "scale.z"].map(|p| reach(&h, solid, p));
        assert!(now.iter().zip(&rest).all(|(a, b)| (a - b).abs() < 1.0), "at {scale}% the handles rest {now:?} from the anchor point, at 100% {rest:?}");
    }
    let (a, x) = (centre(&h, &format!("viewer.anchor.{solid}")), centre(&h, &format!("viewer.gizmo.{solid}.scale.x")));
    let out = (x - a).normalized();
    let button = |pos: Pos2, pressed: bool| egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    h.event(egui::Event::PointerMoved(x));
    h.event(button(x, true));
    h.run_steps(1);
    for travel in [20.0, 50.0, -20.0] {
        h.event(egui::Event::PointerMoved(x + out * travel));
        h.run_steps(3);
        let went = reach(&h, solid, "scale.x") - rest[0];
        assert!((went - travel).abs() < 1.5, "pulled {travel} points, the handle went {went}");
        assert!((reach(&h, solid, "scale.y") - rest[1]).abs() < 1.0, "the other handles stay");
    }
    h.event(button(x + out * -20.0, false));
    settle(&mut h);
    assert!(pos3(&mut h, solid, "scale")[0] < 100.0, "the pull scaled the layer");
    assert!((reach(&h, solid, "scale.x") - rest[0]).abs() < 1.0, "let go, the handle rests again");
}

/// Pulled with Shift, all three handles go along, as all three axes scale.
#[test]
fn in_scale_mode_a_shift_pull_takes_all_three_handles_along() {
    let (mut h, solid) = scale_mode();
    let rest = ["scale.x", "scale.y", "scale.z"].map(|p| reach(&h, solid, p));
    let (a, x) = (centre(&h, &format!("viewer.anchor.{solid}")), centre(&h, &format!("viewer.gizmo.{solid}.scale.x")));
    let to = x + (x - a).normalized() * 40.0;
    h.event(egui::Event::PointerMoved(x));
    h.step();
    h.event(egui::Event::ModifiersChanged(Modifiers::SHIFT));
    h.event(egui::Event::PointerButton { pos: x, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::SHIFT });
    h.step();
    h.event(egui::Event::PointerMoved(to));
    h.run_steps(3);
    let went = ["scale.x", "scale.y", "scale.z"].map(|p| reach(&h, solid, p));
    assert!(went.iter().zip(&rest).all(|(w, r)| (w - r - 40.0).abs() < 1.5), "pulled 40 points, from {rest:?} to {went:?}");
}

/// Where one axis' line runs under another's square, the square takes the press: turned by 45°,
/// the layer's X line lies on the Z square, which points at the camera in the front view.
#[test]
fn in_scale_mode_a_square_wins_over_a_line_under_it() {
    let (mut h, solid) = scale_mode();
    h.state_mut().session.execute("view.3d.default", json!({})).unwrap();
    h.state_mut().session.execute("prop.set", json!({"layer": solid, "path": "transform/rotation", "value": -45.0})).unwrap();
    settle(&mut h);
    let (a, x) = (centre(&h, &format!("viewer.anchor.{solid}")), centre(&h, &format!("viewer.gizmo.{solid}.scale.x")));
    let z = centre(&h, &format!("viewer.gizmo.{solid}.scale.z"));
    let out = (x - a).normalized();
    assert!((z - a).dot(out) > 0.98 * (z - a).length() && (z - a).length() < (x - a).length(), "the Z square lies on the X line: {z:?}");
    // Beside the square's middle, as near to the line.
    let press = z + out * 2.0;
    drag_with(&mut h, press, press + out * 36.0, PointerButton::Primary, Modifiers::NONE, &[], &[]);
    let s = pos3(&mut h, solid, "scale");
    assert!(s[2] > 105.0 && s[0] == 100.0, "Z scales, not X: {s:?}");
}
