//! The keyframe arrows (previous key, add or remove a key, next key) beside an animated property in
//! the Timeline and the Properties panel, for a screen reader and the keyboard: names, the
//! diamond's on-a-key state, Tab order, visible focus, and Enter or Space. Each is also a full
//! pointer target (24 points wide, and as tall as a shorter row), clear of the names and values.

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

/// The smallest target accessibility.md (WCAG 2.5.8) asks for, in points.
const TARGET: f32 = 24.0;

/// A 3D solid whose Anchor Point, Position, Scale, Orientation, X Rotation and Rotation are
/// animated (the long names among them), with Y Rotation and Opacity left on their stopwatches.
fn session() -> (Session, u64) {
    let mut s = Session::default();
    s.execute("comp.new", json!({"name": "Keys", "width": 320, "height": 180, "duration": 4})).unwrap();
    let lid = s.execute("layer.newSolid", json!({"name": "Plate", "color": "#406080"})).unwrap()["layer"].as_u64().unwrap();
    s.execute("layer.setSwitch", json!({"layers": [lid], "switch": "threeD", "value": true})).unwrap();
    for p in ["anchor", "position", "scale", "orientation", "rotationX", "rotation"] {
        s.execute("prop.addKey", json!({"layer": lid, "path": format!("transform/{p}"), "time": 1.0})).unwrap();
    }
    s.execute("layer.select", json!({"layers": [lid]})).unwrap();
    (s, lid)
}

fn sized(s: Session, size: egui::Vec2) -> Harness<'static, EffectcraftApp> {
    let mut h =
        Harness::builder().with_size(size).with_context_setup(effectcraft_ui_egui::framework::install_headless).build_eframe(|_| EffectcraftApp::new(s));
    h.run_steps(4);
    h
}

fn uids(h: &Harness<'_, EffectcraftApp>) -> Vec<(u64, String)> {
    h.state().session.active_comp().unwrap().layers[0].transform().unwrap().props().map(|p| (p.uid, p.name.clone())).collect()
}

fn rect(h: &Harness<'_, EffectcraftApp>, id: &str) -> Option<Rect> {
    h.state().auto.find(id).map(|e| Rect::from_min_size(pos2(e.rect[0], e.rect[1]), vec2(e.rect[2], e.rect[3])))
}

fn overlap(a: Rect, b: Rect) -> bool {
    a.intersect(b).is_positive()
}

/// The three navigator cells are full targets (24 wide, as tall as the row up to 24), side by
/// side in order and inside `within` (x only).
fn assert_full_targets(cells: [Rect; 3], row_h: f32, within: (f32, f32), what: &str) {
    for c in cells {
        assert!(c.width() >= TARGET && c.height() >= row_h.min(TARGET), "{what}: a navigator cell is a full target: {c:?} in a {row_h} pt row");
        assert!(c.min.x >= within.0 && c.max.x <= within.1, "{what}: the navigator stays inside {within:?}: {c:?}");
    }
    assert!(cells[0].max.x <= cells[1].min.x && cells[1].max.x <= cells[2].min.x, "{what}: previous, key and next sit side by side: {cells:?}");
}

/// Every Properties transform row: full navigator targets clear of each other, of the name and of
/// the values (also between rows); the stopwatch where the diamond goes; the names line up and
/// never run into the values.
fn check_properties(h: &Harness<'_, EffectcraftApp>, what: &str) {
    let panel = rect(h, &format!("panel.{}", PanelKind::Properties.id())).expect("the Properties panel shows");
    let (mut controls, mut names, mut diamonds, mut stopwatches) = (vec![], vec![], vec![], vec![]);
    for (uid, name) in uids(h) {
        let base = format!("properties.prop.{uid}");
        let Some(label) = rect(h, &format!("{base}.label")) else { continue };
        let at = |part: &str| rect(h, &format!("{base}.{part}"));
        if let (Some(prev), Some(key), Some(next)) = (at("prevKey"), at("keyKey"), at("nextKey")) {
            assert_full_targets([prev, key, next], label.height(), (panel.min.x, label.min.x), &format!("{what}, {name}"));
            controls.extend([prev, key, next]);
            diamonds.push(key);
        } else {
            stopwatches.push(at("stopwatch").unwrap_or_else(|| panic!("{what}: {name} has a navigator or a stopwatch")));
        }
        controls.push(label);
        let values: Vec<Rect> = ["value", "value.0", "value.1", "value.2", "revolutions", "constrain"].iter().filter_map(|p| at(p)).collect();
        assert!(!values.is_empty(), "{what}: {name} shows its value");
        controls.extend(values);
        names.push((name, label));
    }
    assert!(diamonds.len() >= 6 && stopwatches.len() >= 2, "{what}: animated and stopwatch rows are both checked");
    for (i, a) in controls.iter().enumerate() {
        for b in &controls[i + 1..] {
            assert!(!overlap(*a, *b), "{what}: controls overlap: {a:?} and {b:?}");
        }
    }
    let x = names[0].1.min.x;
    for (name, label) in &names {
        assert!((label.min.x - x).abs() < 0.5, "{what}: {name} lines up with the other names");
    }
    for sw in stopwatches {
        assert!(diamonds.iter().all(|d| d.min.x <= sw.center().x && sw.center().x <= d.max.x), "{what}: the stopwatch {sw:?} sits where the diamond goes");
    }
}

#[test]
fn the_properties_key_navigator_has_full_targets_clear_of_the_names_and_values() {
    let h = sized(session().0, vec2(1600.0, 1000.0));
    check_properties(&h, "default workspace");
    // The narrowest layout: the panel is too narrow for the values to start half way across, so
    // they start at their minimum and the long names would reach them.
    let mut h = sized(session().0, vec2(280.0, 700.0));
    h.state_mut().toggle_maximize(PanelKind::Properties);
    h.run_steps(4);
    check_properties(&h, "narrow panel");
}

/// The Position row's navigator cells in the Timeline.
fn timeline_cells(h: &Harness<'_, EffectcraftApp>, uid: u64) -> [Rect; 3] {
    ["prevKey", "addKey", "nextKey"].map(|p| rect(h, &format!("timeline.prop.{uid}.{p}")).unwrap_or_else(|| panic!("no timeline.prop.{uid}.{p}")))
}

fn reveal(h: &mut Harness<'_, EffectcraftApp>, lid: u64) {
    let props: Vec<_> = uids(h).iter().map(|(uid, _)| json!({"layer": lid, "prop": uid})).collect();
    let ctx = h.ctx.clone();
    effectcraft_ui_egui::menus::frontend(h.state_mut(), &ctx, "timeline.revealProps", json!({"props": props})).unwrap();
    h.run_steps(4);
}

#[test]
fn the_timeline_key_navigator_has_full_targets_inside_its_column() {
    let (s, lid) = session();
    let mut h = sized(s, vec2(1600.0, 1000.0));
    reveal(&mut h, lid);
    let rows: Vec<u64> = uids(&h).into_iter().map(|(uid, _)| uid).filter(|uid| rect(&h, &format!("timeline.prop.{uid}.addKey")).is_some()).collect();
    assert!(rows.len() >= 6, "the animated rows show");
    // In the A/V Features column (the default), then in the Keys column.
    for column in ["av", "keys"] {
        if column == "keys" {
            let ctx = h.ctx.clone();
            effectcraft_ui_egui::menus::invoke(h.state_mut(), &ctx, "timeline.column", json!({"column": "keys"})).unwrap();
            h.run_steps(4);
        }
        let header = rect(&h, &format!("timeline.header.{column}")).expect("the column shows");
        let mut all = vec![];
        for uid in &rows {
            let row = rect(&h, &format!("timeline.prop.{uid}.row")).expect("the row shows");
            let cells = timeline_cells(&h, *uid);
            assert_full_targets(cells, row.height(), (header.min.x, header.max.x), column);
            all.extend(cells);
        }
        for (i, a) in all.iter().enumerate() {
            assert!(all[i + 1..].iter().all(|b| !overlap(*a, *b)), "{column}: navigator cells of neighbouring rows overlap: {a:?}");
        }
    }
}
