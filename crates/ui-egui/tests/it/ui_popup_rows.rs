//! A drop-down list takes a press anywhere along an entry, not only on its words: each entry spans
//! the list's width, as the zoom menu's do.

use effectcraft_engine::Session;
use effectcraft_ui_egui::{EffectcraftApp, dock::PanelKind};
use egui::{Event, Modifiers, Pos2, Rect, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

/// Comp "Main" with solids "Alpha" (top), "Bb" and "A much longer layer name" (bottom).
fn harness() -> (Harness<'static, EffectcraftApp>, Vec<u64>) {
    let mut s = Session::default();
    s.execute("comp.new", json!({"name": "Main", "width": 320, "height": 180, "frameRate": 30, "duration": 4})).unwrap();
    let mut ids: Vec<u64> = ["A much longer layer name", "Bb", "Alpha"]
        .iter()
        .map(|name| s.execute("layer.newSolid", json!({"name": name, "color": "#406080"})).unwrap()["layer"].as_u64().unwrap())
        .collect();
    ids.reverse();
    s.execute("edit.deselectAll", json!({})).unwrap();
    let mut h = Harness::builder()
        .with_size(vec2(1600.0, 1000.0))
        .with_context_setup(effectcraft_ui_egui::framework::install_headless)
        .build_eframe(|_| EffectcraftApp::new(s));
    h.run_steps(3);
    h.state_mut().ui.timeline.show_modes = true;
    h.run_steps(3);
    (h, ids)
}

fn rect(h: &Harness<'_, EffectcraftApp>, id: &str) -> Rect {
    let e = h.state().auto.find(id).unwrap_or_else(|| panic!("no {id}")).clone();
    Rect::from_min_size(pos2(e.rect[0], e.rect[1]), vec2(e.rect[2], e.rect[3]))
}

fn click_at(h: &mut Harness<'_, EffectcraftApp>, p: Pos2) {
    h.event(Event::PointerMoved(p));
    h.step();
    h.event(Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.step();
    h.event(Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(3);
}

/// The widths of the entries named `labels` in the open list.
fn widths(h: &Harness<'_, EffectcraftApp>, labels: &[&str]) -> Vec<f32> {
    labels.iter().map(|l| h.query_by_label(l).unwrap_or_else(|| panic!("no entry {l}")).rect().width()).collect()
}

/// The Parent & Link drop-down (a `popup_menu`): a short entry is as wide as the longest one.
#[test]
fn the_parent_list_selects_by_row() {
    let (mut h, ids) = harness();
    let p = rect(&h, &format!("timeline.layer.{}.parent", ids[0])).center();
    click_at(&mut h, p);
    let w = widths(&h, &["2. Bb", "3. A much longer layer name"]);
    assert!(w[1] > 100.0 && (w[0] - w[1]).abs() < 1.0, "every entry spans the list: {w:?}");
}

/// The Effects & Presets contents menu is a popup list: "Refresh List" is far shorter than "Show GPU
/// Accelerated Effects Only", and its entry is as wide as that one.
#[test]
fn the_effects_menu_entries_span_the_list() {
    let mut h = Harness::builder().with_size(vec2(1600.0, 1000.0)).with_context_setup(effectcraft_ui_egui::framework::install_headless).build_eframe(|_| {
        let mut app = EffectcraftApp::new(Session::default());
        app.ui.start_screen = false;
        app.show_panel(PanelKind::EffectsPresets);
        app
    });
    h.run_steps(3);
    let menu = rect(&h, "effects.menu").center();
    click_at(&mut h, menu);
    let w = widths(&h, &["Refresh List", "Show GPU Accelerated Effects Only"]);
    assert!(w[1] > 100.0 && (w[0] - w[1]).abs() < 1.0, "every entry spans the list: {w:?}");
}
