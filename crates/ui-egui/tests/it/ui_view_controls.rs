//! The corner controls of the viewer's panes: a lock on every pane and the grouped view menu
//! (flat views in a submenu, "Custom" and "My Presets" only when they have something).

use effectcraft_engine::Session;
use effectcraft_engine::render::three_d::View3D;
use effectcraft_ui_egui::EffectcraftApp;
use egui_kittest::Harness;
use serde_json::json;

use super::ui_multiview::{centre, click_id, empty_point, harness, settle, views};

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

/// A pane's corner controls do not activate it, and a press on the lock leaves the active pane.
#[test]
fn pressing_a_corner_control_does_not_activate_its_pane() {
    let (mut h, _) = harness(4, "effectcraft");
    click_id(&mut h, "viewer.pane.1.lock");
    assert_eq!(views(&h).active(), 3);
    let p = empty_point(&h, 1);
    assert!(p.y > centre(&h, "viewer.pane.1.lock").y, "the pane's empty point is below its controls");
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
