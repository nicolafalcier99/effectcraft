//! The keyframe arrows (previous key, add or remove a key, next key) beside an animated property in
//! the Timeline and the Properties panel, for a screen reader and the keyboard: names, the
//! diamond's on-a-key state, Tab order, visible focus, and Enter or Space.

use effectcraft_engine::Session;
use effectcraft_ui_egui::EffectcraftApp;
use effectcraft_ui_egui::dock::PanelKind;
use egui::accesskit::Toggled;
use egui::{Event, Key, Modifiers, Rect, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::json;

const TIMELINE: [&str; 3] = ["Previous keyframe: Position (Plate)", "Add or remove keyframe: Position (Plate)", "Next keyframe: Position (Plate)"];
const PROPERTIES: [&str; 3] = ["Previous keyframe: Position", "Add or remove keyframe: Position", "Next keyframe: Position"];

/// A solid with Position keys at 0 s and 1 s, shown in the Timeline and the Properties panel, at
/// 0 s; returns the harness and the Position property's uid.
fn harness() -> (Harness<'static, EffectcraftApp>, u64) {
    let mut s = Session::default();
    s.execute("comp.new", json!({"name": "Keys", "width": 320, "height": 180, "duration": 4})).unwrap();
    let lid = s.execute("layer.newSolid", json!({"name": "Plate", "color": "#406080"})).unwrap()["layer"].as_u64().unwrap();
    for time in [0.0, 1.0] {
        s.execute("prop.addKey", json!({"layer": lid, "path": "transform/position", "time": time})).unwrap();
    }
    s.execute("layer.select", json!({"layers": [lid]})).unwrap();
    s.execute("time.set", json!({"time": 0.0})).unwrap();
    let uid = s.active_comp().unwrap().layers[0].props.prop("transform/position").unwrap().uid;
    let mut h = Harness::builder()
        .with_size(vec2(1600.0, 1000.0))
        .with_context_setup(effectcraft_ui_egui::framework::install_headless)
        .build_eframe(|_| EffectcraftApp::new(s));
    h.run_steps(4);
    let ctx = h.ctx.clone();
    effectcraft_ui_egui::menus::frontend(h.state_mut(), &ctx, "timeline.revealProps", json!({"props": [{"layer": lid, "prop": uid}]})).unwrap();
    h.state_mut().show_panel(PanelKind::Properties);
    h.run_steps(4);
    (h, uid)
}

fn focused(h: &Harness<'_, EffectcraftApp>) -> String {
    h.root().children_recursive().find(|n| n.is_focused()).and_then(|n| n.accesskit_node().label()).unwrap_or_default()
}

fn press(h: &mut Harness<'_, EffectcraftApp>, key: Key) {
    for pressed in [true, false] {
        h.input_mut().events.push(Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE });
        h.step();
    }
    h.run_steps(3);
}

fn focus(h: &mut Harness<'_, EffectcraftApp>, label: &str) {
    h.get_by_label(label).focus();
    h.run_steps(3);
    assert_eq!(focused(h), label);
}

/// Whether the last frame painted the focus outline just inside the control `id`.
fn outlined(h: &Harness<'_, EffectcraftApp>, id: &str) -> bool {
    fn walk(s: &egui::Shape, want: Rect, color: egui::Color32) -> bool {
        match s {
            egui::Shape::Vec(v) => v.iter().any(|s| walk(s, want, color)),
            egui::Shape::Rect(r) => {
                r.stroke.color == color && r.stroke.width > 1.0 && r.rect.min.distance(want.min) < 1.0 && r.rect.max.distance(want.max) < 1.0
            }
            _ => false,
        }
    }
    let e = h.state().auto.find(id).unwrap_or_else(|| panic!("no {id}"));
    let want = Rect::from_min_size(pos2(e.rect[0], e.rect[1]), vec2(e.rect[2], e.rect[3])).shrink(1.0);
    let color = h.state().tokens.text;
    h.output().shapes.iter().any(|c| walk(&c.shape, want, color))
}

#[test]
fn the_key_arrows_are_named_and_the_diamond_says_whether_the_time_is_on_a_key() {
    let (mut h, _) = harness();
    for (time, state) in [(0.0, Toggled::True), (0.5, Toggled::False)] {
        h.state_mut().session.execute("time.set", json!({"time": time})).unwrap();
        h.run_steps(4);
        for [prev, key, next] in [TIMELINE, PROPERTIES] {
            assert_eq!(h.get_by_label(prev).accesskit_node().toggled(), None, "{prev} is a push button");
            assert_eq!(h.get_by_label(next).accesskit_node().toggled(), None, "{next} is a push button");
            assert_eq!(h.get_by_label(key).accesskit_node().toggled(), Some(state), "{key} at {time} s");
        }
    }
}

#[test]
fn tab_walks_the_key_arrows_from_left_to_right_and_shows_the_focus() {
    let (mut h, uid) = harness();
    let timeline = ["prevKey", "addKey", "nextKey"].map(|p| format!("timeline.prop.{uid}.{p}"));
    let properties = ["prevKey", "keyKey", "nextKey"].map(|p| format!("properties.prop.{uid}.{p}"));
    for (labels, ids) in [(TIMELINE, timeline), (PROPERTIES, properties)] {
        focus(&mut h, labels[0]);
        for (i, label) in labels.iter().enumerate() {
            if i > 0 {
                press(&mut h, Key::Tab);
            }
            assert_eq!(focused(&h), *label, "Tab goes previous, key, next");
            for (j, id) in ids.iter().enumerate() {
                assert_eq!(outlined(&h, id), i == j, "{id} with {label} focused");
            }
        }
    }
}

#[test]
fn enter_and_space_on_a_focused_key_arrow_move_the_time() {
    let (mut h, _) = harness();
    for [prev, _, next] in [TIMELINE, PROPERTIES] {
        focus(&mut h, next);
        press(&mut h, Key::Enter);
        assert!((h.state().session.time().seconds() - 1.0).abs() < 0.01, "Enter on {next}");
        focus(&mut h, prev);
        press(&mut h, Key::Space);
        assert!(h.state().session.time().seconds().abs() < 0.01, "Space on {prev}");
    }
}
