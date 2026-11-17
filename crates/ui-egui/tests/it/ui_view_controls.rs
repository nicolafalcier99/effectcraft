//! The corner controls of the viewer's panes: a lock on every pane and the grouped view menu
//! (flat views in a submenu, "Custom" and "My Presets" only when they have something).

use effectcraft_engine::Session;
use effectcraft_engine::render::three_d::View3D;
use effectcraft_ui_egui::EffectcraftApp;
use egui_kittest::Harness;
use serde_json::json;

use egui::{Modifiers, PointerButton};

use super::ui_multiview::{centre, click_id, drag_with, harness, pos3, settle, views};

#[test]
fn every_pane_has_a_lock_and_the_menu_groups_flat_views() {
    let (mut h, _) = harness(4, "effectcraft");
    for p in 0..4 {
        assert!(h.state().auto.find(&format!("viewer.pane.{p}.lock")).is_some(), "pane {p} lock");
    }
    click_id(&mut h, "viewer.pane.0.lock");
    assert!(views(&h).is_locked(View3D::Top));
    click_id(&mut h, "viewer.pane.0.view");
    assert!(h.state().auto.find("viewer.pane.0.menu.item.frontLeft").is_some());
    assert!(h.state().auto.find("viewer.pane.0.menu.item.left").is_none(), "flat views sit in the submenu");
    click_id(&mut h, "viewer.pane.0.menu.flat");
    click_id(&mut h, "viewer.pane.0.menu.item.left");
    assert_eq!(views(&h).view_at(0), View3D::Left);
    assert!(h.state().auto.find("viewer.pane.0.menu.presets").is_none(), "no presets yet: no My Presets row");
    h.state_mut().session.execute("camera.orbit", json!({"yaw": 15.0, "position": 1})).unwrap();
    settle(&mut h);
    click_id(&mut h, "viewer.pane.1.view");
    assert!(h.state().auto.find("viewer.pane.1.menu.item.scratch1").is_some(), "the pane's Custom view is listed once it exists");
}

#[test]
fn the_single_view_has_a_lock_and_the_toolbar_menu_matches() {
    let (mut h, _) = harness(1, "effectcraft");
    assert!(h.state().auto.find("viewer.pane.3.lock").is_some());
    assert!(h.state().auto.find("viewer.pane.3.view").is_none(), "the toolbar dropdown serves the active pane");
    click_id(&mut h, "viewer.view3d");
    click_id(&mut h, "viewer.view3d.item.frontRight");
    assert_eq!(views(&h).current, View3D::FrontRight);
}

/// The lock of the active pane toggles that pane's view, and a second click unlocks it.
#[test]
fn the_lock_of_the_active_pane_toggles_its_view() {
    let (mut h, _) = harness(4, "effectcraft");
    let before = views(&h).current;
    click_id(&mut h, "viewer.pane.3.lock");
    assert!(views(&h).is_locked(before));
    assert_eq!(views(&h).active(), 3);
    click_id(&mut h, "viewer.pane.3.lock");
    assert!(!views(&h).is_locked(before));
}

/// A menu left open on an inactive pane does not survive the pane becoming active: it would
/// reappear open later and hold the keyboard shortcuts.
#[test]
fn a_pane_menu_closes_when_its_pane_becomes_active() {
    let (mut h, _) = harness(4, "effectcraft");
    click_id(&mut h, "viewer.pane.0.view");
    assert!(h.state().auto.find("viewer.pane.0.menu.item.default").is_some(), "the menu is open");
    h.state_mut().session.execute("view.activatePane", json!({"position": 0})).unwrap();
    settle(&mut h);
    assert!(h.state().auto.find("viewer.pane.0.menu.item.default").is_none());
    h.state_mut().session.execute("view.activatePane", json!({"position": 3})).unwrap();
    settle(&mut h);
    assert!(h.state().auto.find("viewer.pane.0.menu.item.default").is_none(), "it does not come back open");
    assert!(!egui::Popup::is_any_open(&h.ctx), "no menu is left open to hold the shortcuts");
}

/// A press on an inactive pane's lock or on its view button leaves the active pane alone.
#[test]
fn pressing_a_corner_control_does_not_activate_its_pane() {
    let (mut h, _) = harness(4, "effectcraft");
    for id in ["viewer.pane.1.lock", "viewer.pane.1.view"] {
        click_id(&mut h, id);
        assert_eq!(views(&h).active(), 3, "{id}");
    }
}

/// A press-drag-release on the active pane's lock is the lock's: it does not start a marquee,
/// deselect the layer or move anything in the viewer under it.
#[test]
fn dragging_on_the_active_lock_does_not_reach_the_viewer() {
    let (mut h, solid) = harness(4, "effectcraft");
    let before = (h.state().session.state.selected_layers.clone(), pos3(&mut h, solid, "position"));
    let from = centre(&h, "viewer.pane.3.lock");
    drag_with(&mut h, from, from + egui::vec2(-12.0, 14.0), PointerButton::Primary, Modifiers::NONE, &[], &[]);
    settle(&mut h);
    assert_eq!(h.state().session.state.selected_layers, before.0, "the selection stays");
    assert_eq!(pos3(&mut h, solid, "position"), before.1);
    assert_eq!(views(&h).active(), 3);
}

/// The toolbar's 3D View menu closes when the comp stops being 3D and its dropdown is not drawn.
#[test]
fn the_toolbar_menu_closes_when_the_comp_turns_2d() {
    let (mut h, solid) = harness(1, "effectcraft");
    click_id(&mut h, "viewer.view3d");
    assert!(h.state().auto.find("viewer.view3d.item.default").is_some());
    let cam = h
        .state()
        .session
        .active_comp_id()
        .and_then(|c| h.state().session.project.comp(c).and_then(|c| c.layers.iter().find(|l| l.id.0 != solid).map(|l| l.id.0)))
        .unwrap();
    h.state_mut().session.execute("layer.setSwitch", json!({"layer": solid, "switch": "threeD", "value": false})).unwrap();
    h.state_mut().session.execute("layer.select", json!({"layers": [cam]})).unwrap();
    h.state_mut().session.execute("edit.clear", json!({})).unwrap();
    settle(&mut h);
    assert!(h.state().auto.find("viewer.view3d").is_none(), "a 2D comp has no 3D View dropdown");
    assert!(!egui::Popup::is_any_open(&h.ctx), "no menu is left open to hold the shortcuts");
}

/// A 2D comp has neither a lock nor a view menu on its panes (as before).
#[test]
fn a_2d_comp_has_no_pane_controls() {
    let mut s = Session::default();
    s.execute("comp.new", json!({"name": "C", "width": 640, "height": 360, "duration": 2})).unwrap();
    s.execute("layer.newSolid", json!({"color": "#ff0000", "width": 200, "height": 200})).unwrap();
    s.execute("view.layout", json!({"views": 4})).unwrap();
    let mut h = Harness::builder().with_size(egui::vec2(1600.0, 1000.0)).build_eframe(|_| EffectcraftApp::new(s));
    settle(&mut h);
    for p in 0..4 {
        assert!(h.state().auto.find(&format!("viewer.pane.{p}.lock")).is_none(), "pane {p}");
        assert!(h.state().auto.find(&format!("viewer.pane.{p}.view")).is_none(), "pane {p}");
    }
}
