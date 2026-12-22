//! The corner controls of the viewer's panes: a lock on every pane and the grouped view menu
//! (flat views in a submenu, "Custom" and "My Presets" only when they have something).

use effectcraft_engine::Session;
use effectcraft_engine::render::three_d::View3D;
use effectcraft_ui_egui::EffectcraftApp;
use egui_kittest::Harness;
use serde_json::json;

use egui::{Event, Key, Modifiers, PointerButton};

use super::ui_multiview::{centre, click_id, drag_with, harness, pos3, settle, views};

#[test]
fn every_pane_has_a_lock_and_the_menu_groups_flat_views() {
    let (mut h, _) = harness(4, "effectcraft");
    for p in 0..4 {
        assert!(h.state().auto.find(&format!("viewer.pane.{p}.lock")).is_some(), "pane {p} lock");
    }
    click_id(&mut h, "viewer.pane.0.lock");
    assert!(views(&h).is_locked(View3D::Top));
    // `viewer.view.<n>.type` names the same button, by view number
    click_id(&mut h, "viewer.view.1.type");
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
    let mut h = Harness::builder()
        .with_size(egui::vec2(1600.0, 1000.0))
        .with_context_setup(effectcraft_ui_egui::framework::install_headless)
        .build_eframe(|_| EffectcraftApp::new(s));
    settle(&mut h);
    for p in 0..4 {
        assert!(h.state().auto.find(&format!("viewer.pane.{p}.lock")).is_none(), "pane {p}");
        assert!(h.state().auto.find(&format!("viewer.pane.{p}.view")).is_none(), "pane {p}");
    }
}

/// Type into the dialog's name field, which has the keyboard (its text is selected on opening).
fn type_text(h: &mut Harness<'_, EffectcraftApp>, text: &str) {
    assert!(h.ctx.egui_wants_keyboard_input(), "the name field has the keyboard");
    h.input_mut().events.push(Event::Text(text.into()));
    h.run_steps(2);
}

fn label_of(h: &Harness<'_, EffectcraftApp>, id: &str) -> String {
    h.state().auto.find(id).unwrap_or_else(|| panic!("{id} is registered")).label.clone()
}

fn preset_names(h: &Harness<'_, EffectcraftApp>) -> Vec<String> {
    h.state().session.prefs.three_d.view_presets.iter().map(|p| p.name.clone()).collect()
}

#[test]
fn save_a_custom_view_as_a_preset_then_save_its_changes() {
    let (mut h, _) = harness(4, "aeBlender");
    h.state_mut().session.execute("camera.orbit", json!({"yaw": 25.0, "position": 1})).unwrap();
    settle(&mut h);
    assert!(h.state().auto.find("viewer.pane.1.save").is_none());
    click_id(&mut h, "viewer.pane.1.saveAs");
    assert_eq!(label_of(&h, "dialog.savePreset.ok"), "Save");
    type_text(&mut h, "Hero");
    click_id(&mut h, "dialog.savePreset.ok");
    assert_eq!(views(&h).view_at(1), View3D::Preset(1));
    assert!(h.state().auto.find("viewer.pane.1.saveAs").is_none());
    assert_eq!(label_of(&h, "viewer.pane.1"), "Hero");
    h.state_mut().session.execute("camera.orbit", json!({"yaw": 5.0, "position": 1})).unwrap();
    settle(&mut h);
    assert!(h.state().auto.find("viewer.pane.1.save").is_some(), "changed preset shows Save");
    assert_eq!(label_of(&h, "viewer.pane.1"), "Hero \u{2022}");
    click_id(&mut h, "viewer.pane.1.save");
    assert!(!views(&h).is_changed(View3D::Preset(1)));
    assert!(h.state().auto.find("viewer.pane.1.save").is_none());
    assert_eq!(label_of(&h, "viewer.pane.1"), "Hero");
    click_id(&mut h, "viewer.pane.0.view");
    click_id(&mut h, "viewer.pane.0.menu.presets");
    assert_eq!(label_of(&h, "viewer.pane.0.menu.item.preset1"), "Hero");
}

#[test]
fn deleting_a_preset_in_settings_falls_back_to_default() {
    let (mut h, _) = harness(4, "aeBlender");
    // Saved from the pane's Custom view, so the pane shows the preset.
    h.state_mut().session.execute("camera.orbit", json!({"yaw": 25.0, "position": 1})).unwrap();
    let id = h.state_mut().session.execute("view.savePreset", json!({"name": "Hero", "position": 1})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(views(&h).view_at(1), View3D::Preset(id as u32));
    h.state_mut().session.execute("prefs.open", json!({"page": "3d"})).unwrap();
    settle(&mut h);
    click_id(&mut h, &format!("settings.3d.viewPresets.{id}.delete"));
    settle(&mut h);
    assert_eq!(views(&h).view_at(1), View3D::Default);
    assert!(preset_names(&h).is_empty());
    assert!(h.state().auto.find(&format!("settings.3d.viewPresets.{id}.name")).is_none(), "no presets: nothing is listed");
}

/// The name field starts as "Preset {n}", the button reads Replace for a name in use (and replaces
/// it), an empty name cannot be saved, and Cancel leaves everything as it was.
#[test]
fn the_name_dialog_offers_a_name_replaces_and_refuses_an_empty_one() {
    let (mut h, _) = harness(4, "aeBlender");
    h.state_mut().session.execute("view.savePreset", json!({"name": "Hero", "position": 1})).unwrap();
    h.state_mut().session.execute("camera.orbit", json!({"yaw": 25.0, "position": 2})).unwrap();
    settle(&mut h);
    click_id(&mut h, "viewer.pane.2.view");
    click_id(&mut h, "viewer.pane.2.menu.saveAs");
    assert_eq!(label_of(&h, "dialog.savePreset.name"), "Preset 2");
    type_text(&mut h, "Hero");
    assert_eq!(label_of(&h, "dialog.savePreset.name"), "Hero");
    assert_eq!(label_of(&h, "dialog.savePreset.ok"), "Replace");
    for _ in 0..8 {
        h.input_mut().events.push(Event::Key { key: Key::Backspace, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
        h.run_steps(2);
    }
    click_id(&mut h, "dialog.savePreset.ok");
    assert!(h.state().auto.find("dialog.savePreset.name").is_some(), "an empty name does not close the dialog");
    assert_eq!(preset_names(&h), ["Hero"]);
    click_id(&mut h, "dialog.savePreset.name");
    type_text(&mut h, "Hero");
    click_id(&mut h, "dialog.savePreset.ok");
    assert_eq!(preset_names(&h), ["Hero"], "replaced, not added");
    assert_eq!(views(&h).view_at(2), View3D::Preset(1));
    click_id(&mut h, "viewer.pane.1.view");
    click_id(&mut h, "viewer.pane.1.menu.saveAs");
    click_id(&mut h, "dialog.savePreset.cancel");
    assert!(h.state().auto.find("dialog.savePreset.name").is_none());
    assert_eq!(preset_names(&h), ["Hero"]);
}

#[test]
fn picking_a_preset_from_the_menu_applies_it_and_settings_renames_it() {
    let (mut h, _) = harness(4, "aeBlender");
    let id = h.state_mut().session.execute("view.savePreset", json!({"name": "Hero", "position": 1})).unwrap()["id"].as_u64().unwrap();
    h.state_mut().session.execute("view.setPaneView", json!({"position": 0, "view": "left"})).unwrap();
    settle(&mut h);
    click_id(&mut h, "viewer.pane.0.view");
    click_id(&mut h, "viewer.pane.0.menu.presets");
    click_id(&mut h, "viewer.pane.0.menu.item.preset1");
    assert_eq!(views(&h).view_at(0), View3D::Preset(id as u32));
    h.state_mut().session.execute("prefs.open", json!({"page": "3d"})).unwrap();
    settle(&mut h);
    click_id(&mut h, &format!("settings.3d.viewPresets.{id}.name"));
    h.input_mut().events.push(Event::Key { key: Key::A, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND });
    h.run_steps(2);
    type_text(&mut h, "Wide");
    h.input_mut().events.push(Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
    h.run_steps(3);
    assert_eq!(preset_names(&h), ["Wide"]);
}

/// A rename made elsewhere (the control channel) shows in the Settings field that is not being edited.
#[test]
fn the_settings_name_field_follows_a_rename_made_elsewhere() {
    let (mut h, _) = harness(4, "aeBlender");
    let id = h.state_mut().session.execute("view.savePreset", json!({"name": "Hero", "position": 1})).unwrap()["id"].as_u64().unwrap();
    h.state_mut().session.execute("prefs.open", json!({"page": "3d"})).unwrap();
    settle(&mut h);
    h.run_steps(4);
    let field = format!("settings.3d.viewPresets.{id}.name");
    assert_eq!(label_of(&h, &field), "Hero");
    h.state_mut().session.execute("view.renamePreset", json!({"id": id, "name": "Hero 2"})).unwrap();
    h.run_steps(3);
    assert_eq!(label_of(&h, &field), "Hero 2");
}

#[test]
fn the_layout_buttons_switch_between_one_two_and_four_views() {
    let (mut h, _) = harness(1, "effectcraft");
    let (first, last) = (views(&h).view_at(0), views(&h).view_at(3));
    click_id(&mut h, "viewer.layout.4");
    settle(&mut h);
    assert_eq!(h.state().session.state.view_layout, 4);
    for p in 0..4 {
        assert!(h.state().auto.find(&format!("viewer.pane.{p}")).is_some(), "pane {p} is registered");
    }
    click_id(&mut h, "viewer.layout.2");
    settle(&mut h);
    assert_eq!(h.state().session.state.view_layout, 2);
    click_id(&mut h, "viewer.layout.1");
    settle(&mut h);
    assert_eq!(h.state().session.state.view_layout, 1);
    assert_eq!((views(&h).view_at(0), views(&h).view_at(3)), (first, last), "switching keeps every pane's view");
}

/// The three switches of the 3D viewer (Views, Axes and the gizmo's Move | Rotate | Scale) say
/// which choice is on as a pressed button, not by its colour alone, and a click moves that state.
#[test]
fn the_viewer_switches_report_the_choice_that_is_on() {
    use egui::accesskit::{Role, Toggled};
    use egui_kittest::kittest::{NodeT, Queryable};
    let (mut h, _) = harness(1, "effectcraft");
    // (other buttons carry the same words, the Scale property's for one: the switch's is the one
    // that says whether it is pressed)
    let on = |h: &Harness<'_, EffectcraftApp>, name: &str| {
        let states: Vec<Toggled> =
            h.query_all_by_label(name).filter(|n| n.accesskit_node().role() == Role::Button).filter_map(|n| n.accesskit_node().toggled()).collect();
        assert_eq!(states.len(), 1, "one switch choice named {name}: {states:?}");
        states.first().copied()
    };
    let pressed = |h: &Harness<'_, EffectcraftApp>, names: &[&str]| names.iter().map(|n| on(h, n) == Some(Toggled::True)).collect::<Vec<_>>();
    assert_eq!(pressed(&h, &["1 View", "2 Views", "4 Views"]), [true, false, false]);
    click_id(&mut h, "viewer.layout.4");
    settle(&mut h);
    assert_eq!(pressed(&h, &["1 View", "2 Views", "4 Views"]), [false, false, true]);
    assert_eq!(pressed(&h, &["World", "Object"]), [true, false]);
    click_id(&mut h, "viewer.axisSpace.object");
    settle(&mut h);
    assert_eq!(pressed(&h, &["World", "Object"]), [false, true]);
    assert_eq!(pressed(&h, &["Move", "Rotate", "Scale"]), [true, false, false]);
    click_id(&mut h, "viewer.gizmoMode.scale");
    settle(&mut h);
    assert_eq!(pressed(&h, &["Move", "Rotate", "Scale"]), [false, false, true]);
    // The preferences' fourth gizmo choice lights none of the three.
    h.state_mut().session.execute("view.gizmoMode", json!({"value": "all"})).unwrap();
    settle(&mut h);
    assert_eq!(pressed(&h, &["Move", "Rotate", "Scale"]), [false, false, false]);
    assert!(["Move", "Rotate", "Scale"].iter().all(|n| on(&h, n) == Some(Toggled::False)), "each still says it is off");
}

#[test]
fn the_layout_buttons_show_in_2d_comps_too() {
    let (mut h, solid) = harness(1, "effectcraft");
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
    assert!(h.state().auto.find("viewer.view3d").is_none(), "this is a 2D comp");
    assert!(h.state().auto.find("viewer.layout.1").is_some());
    click_id(&mut h, "viewer.layout.4");
    settle(&mut h);
    assert_eq!(h.state().session.state.view_layout, 4);
}
