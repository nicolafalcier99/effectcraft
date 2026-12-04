use super::*;
use egui::{Event, Id, Modifiers, PointerButton, pos2, vec2};

struct Scrub {
    ctx: Context,
    value: f64,
    bounds: Rect,
    time: f64,
    accept_warp: bool,
    warps: Vec<Pos2>,
    standard: bool,
    ordinary: bool,
    object: bool,
    angle: bool,
    angle_rects: Option<(Rect, Rect)>,
    modifiers: Modifiers,
    injected: bool,
    /// Where the `object` drag last read the pointer (`interact_pointer_pos`), the release frame
    /// included.
    place: Option<Pos2>,
}

impl Scrub {
    fn new() -> Self {
        Self {
            ctx: Context::default(),
            value: 0.0,
            bounds: Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0)),
            time: 0.0,
            accept_warp: true,
            warps: Vec::new(),
            standard: false,
            ordinary: false,
            object: false,
            angle: false,
            angle_rects: None,
            modifiers: Modifiers::NONE,
            injected: false,
            place: None,
        }
    }

    fn frame(&mut self, events: Vec<Event>, focused: bool) {
        self.time += 0.02;
        let mut raw =
            RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), time: Some(self.time), events, focused, ..Default::default() };
        raw.events.push(Event::ModifiersChanged(self.modifiers));
        prepare_input(&self.ctx, &mut raw, self.injected);
        let mut out = self.ctx.run_ui(raw, |ui| {
            if self.standard {
                ui.put(
                    Rect::from_min_size(pos2(100.0, 100.0), vec2(60.0, 20.0)),
                    crate::widgets::drag_value(egui::DragValue::new(&mut self.value).speed(1.0).max_decimals(3)),
                );
            } else if self.object {
                // A viewer gesture: the drag's travel moves the object, and it opts in as
                // `phase_press` does for the gestures `Gesture::wraps` lets through.
                let resp = ui.interact(Rect::from_min_size(pos2(100.0, 100.0), vec2(60.0, 20.0)), Id::unique("object"), egui::Sense::drag());
                crate::pointer_wrap::track(&resp);
                self.value += f64::from(resp.drag_delta().x);
                if resp.dragged() || resp.drag_stopped() {
                    self.place = resp.interact_pointer_pos();
                }
            } else if self.ordinary {
                ui.interact(Rect::from_min_size(pos2(100.0, 100.0), vec2(60.0, 20.0)), Id::unique("ordinary"), egui::Sense::drag());
            } else if self.angle {
                let (rr, dr, value) = crate::panels::fx_widgets::angle_field(
                    ui,
                    pos2(100.0, 100.0),
                    Id::unique("scrub"),
                    self.value,
                    1,
                    &crate::theme::Tokens::for_kind(crate::theme::ThemeKind::Dark),
                );
                self.angle_rects = Some((rr, dr));
                if let Some(v) = value {
                    self.value = v;
                }
            } else {
                let (_, value, _) = crate::widgets::hot_number_at(
                    ui,
                    pos2(100.0, 100.0),
                    Id::unique("scrub"),
                    self.value,
                    &crate::widgets::HotSpec { speed: 1.0, range: (-1e9, 1e9), decimals: 1, suffix: "" },
                    &crate::theme::Tokens::for_kind(crate::theme::ThemeKind::Dark),
                );
                if let Some(v) = value {
                    self.value = v;
                }
            }
            finish_frame(ui.ctx(), self.bounds, |p| {
                self.warps.push(p);
                self.accept_warp.then_some(p)
            });
        });
        out.textures_delta.clear();
    }

    fn move_to(&mut self, p: Pos2) {
        self.frame(vec![Event::PointerMoved(p)], true);
    }

    fn begin(&mut self) {
        self.frame(vec![], true);
        let p = pos2(105.0, 108.0);
        self.frame(
            vec![Event::PointerMoved(p), Event::PointerButton { pos: p, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }],
            true,
        );
        self.move_to(p + vec2(10.0, 0.0));
    }
}

#[test]
fn angle_degrees_continue_across_zero_and_repeated_monitor_wraps() {
    for initial in [0.0, 359.5, -359.5, 720.0, -720.0] {
        for direction in [-1.0, 1.0] {
            let mut s = Scrub::new();
            s.angle = true;
            s.value = initial;
            s.frame(vec![], true);
            let p = s.angle_rects.unwrap().1.center();
            s.frame(
                vec![Event::PointerMoved(p), Event::PointerButton { pos: p, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }],
                true,
            );
            let mut last = p;
            let mut expected = initial;
            // Feed small real movements, including zero/whole-turn crossings, then
            // the synthetic OS warp. Every real pixel contributes exactly once.
            for step in 0..800 {
                let direction = if step < 400 { direction } else { -direction };
                let next = pos2((last.x + direction * 13.0).clamp(1.0, 799.0), last.y);
                expected += f64::from(next.x - last.x) * 0.5;
                let count = s.warps.len();
                s.move_to(next);
                assert!((s.value - expected).abs() < 1e-6, "initial={initial}, direction={direction}, actual={}, expected={expected}", s.value);
                last = next;
                if s.warps.len() > count {
                    last = *s.warps.last().unwrap();
                    s.move_to(last);
                    assert!((s.value - expected).abs() < 1e-6, "the teleport must not reset the angle");
                }
            }
            assert!(s.warps.len() >= 5);
        }
    }
}

#[test]
fn numeric_drag_wraps_repeatedly_without_counting_the_teleport() {
    let mut s = Scrub::new();
    s.begin();
    for _ in 0..5 {
        s.move_to(pos2(799.0, 108.0));
        let target = *s.warps.last().expect("numeric drag must wrap at the monitor edge");
        assert!(target.x < 16.0);
        let before = s.value;
        s.move_to(target);
        assert_eq!(s.value, before, "the warp itself must not change the value");
        s.move_to(target + vec2(20.0, 0.0));
        assert_eq!(s.value, before + 20.0);
    }
    assert_eq!(s.warps.len(), 5);
    s.move_to(pos2(0.0, 108.0));
    let target = *s.warps.last().unwrap();
    assert!(target.x > 780.0);
    let before = s.value;
    s.move_to(target - vec2(3.0, 0.0));
    assert_eq!(s.value, before - 3.0, "coalesced movement after a left-edge warp is preserved");
}

/// An agent's `ui.drag` over the control channel scrubs the value but never moves the user's
/// real cursor, even at the window's (monitor's) edge.
#[test]
fn injected_drags_never_warp_the_real_cursor() {
    let mut s = Scrub::new();
    s.injected = true;
    s.begin();
    s.move_to(pos2(799.0, 108.0));
    assert!(s.warps.is_empty());
}

#[test]
fn normal_pointer_movement_does_not_warp() {
    let mut s = Scrub::new();
    s.move_to(pos2(799.0, 108.0));
    assert!(s.warps.is_empty());
}

#[test]
fn standard_editor_wraps_at_top_bottom_and_corner_without_a_value_jump() {
    let mut s = Scrub::new();
    s.standard = true;
    s.begin();
    for edge in [pos2(200.0, 0.0), pos2(200.0, 599.0), pos2(799.0, 599.0)] {
        s.move_to(edge);
        let target = *s.warps.last().unwrap();
        assert_ne!(target, edge);
        let before = s.value;
        s.move_to(target);
        assert_eq!(s.value, before);
        s.move_to(target + vec2(5.0, -5.0));
        assert_eq!(s.value, before + 10.0);
    }
}

#[test]
fn release_and_focus_loss_end_wrapping_and_restore_normal_hit_testing() {
    for lose_focus in [false, true] {
        let mut s = Scrub::new();
        s.begin();
        s.move_to(pos2(799.0, 108.0));
        let target = *s.warps.last().unwrap();
        s.move_to(target);
        let value = s.value;
        let events = if lose_focus {
            vec![Event::WindowFocused(false)]
        } else {
            vec![Event::PointerButton { pos: target, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }]
        };
        s.frame(events, !lose_focus);
        s.move_to(pos2(799.0, 108.0));
        assert_eq!(s.warps.len(), 1);
        assert_eq!(s.value, value);
        assert_eq!(s.ctx.input(|i| i.pointer.latest_pos()), Some(pos2(799.0, 108.0)));
        s.begin();
        s.move_to(pos2(799.0, 108.0));
        assert_eq!(s.warps.len(), 2, "the next independent drag still wraps");
    }
}

#[test]
fn object_drag_does_not_wrap_and_failed_warp_is_not_retried() {
    let mut s = Scrub::new();
    s.ordinary = true;
    s.begin();
    s.move_to(pos2(799.0, 108.0));
    assert!(s.warps.is_empty());

    let mut s = Scrub::new();
    s.accept_warp = false;
    s.begin();
    s.move_to(pos2(799.0, 108.0));
    for _ in 0..3 {
        s.move_to(pos2(799.0, 108.0));
    }
    assert_eq!(s.warps.len(), 1);
    let value = s.value;
    s.move_to(pos2(779.0, 108.0));
    assert_eq!(s.value, value - 20.0);
}

/// Dragging an object past the screen's edge: the pointer reappears on the other side and the
/// object moves by the pointer's travel only, never by the jump.
#[test]
fn an_object_drag_that_opts_in_wraps_without_the_object_jumping() {
    let mut s = Scrub::new();
    s.object = true;
    s.begin();
    let start = s.value;
    let mut travelled = 0.0;
    for _ in 0..4 {
        s.move_to(pos2(799.0, 108.0));
        let target = *s.warps.last().expect("an opted-in object drag must wrap at the screen's edge");
        assert!(target.x < 16.0, "it reappears on the opposite side");
        let before = s.value;
        s.move_to(target);
        assert_eq!(s.value, before, "the jump itself must not move the object");
        s.move_to(target + vec2(25.0, 0.0));
        assert_eq!(s.value, before + 25.0);
        travelled += 25.0;
    }
    assert!(s.value - start >= travelled, "four laps across the screen keep adding up");
    // The same gesture without the opt-in, as a box drawn on the canvas, stays where the pointer is.
    let mut s = Scrub::new();
    s.ordinary = true;
    s.begin();
    s.move_to(pos2(799.0, 108.0));
    assert!(s.warps.is_empty());
}

#[test]
fn modifiers_keep_their_sensitivity_after_wrapping() {
    for (modifiers, multiplier) in [(Modifiers::SHIFT, 10.0), (Modifiers::COMMAND, 0.1)] {
        let mut s = Scrub::new();
        s.modifiers = modifiers;
        s.begin();
        s.move_to(pos2(799.0, 108.0));
        let target = *s.warps.last().unwrap();
        let value = s.value;
        s.move_to(target + vec2(10.0, 0.0));
        assert!((s.value - value - 10.0 * multiplier).abs() < 1e-8);
    }
}

#[test]
fn monitor_rect_can_extend_beyond_the_app_and_have_a_negative_origin() {
    let mut s = Scrub::new();
    s.bounds = Rect::from_min_size(pos2(-200.0, -100.0), vec2(1200.0, 800.0));
    s.begin();
    s.move_to(pos2(999.0, 108.0));
    let target = *s.warps.last().unwrap();
    assert_eq!(target, pos2(-192.0, 108.0));
    let value = s.value;
    s.frame(vec![Event::PointerGone, Event::PointerMoved(target)], true);
    assert_eq!(s.value, value);
    s.move_to(target + vec2(10.0, 0.0));
    assert_eq!(s.value, value + 10.0);
}

#[test]
fn real_properties_and_angle_drags_keep_each_gesture_in_one_undo_step() {
    use crate::{EffectcraftApp, dock::PanelKind};
    use effectcraft_engine::project::LayerId;
    use eframe::App;
    use serde_json::json;

    for angle in [false, true] {
        let mut session = effectcraft_host::session();
        session.execute("comp.new", json!({"width": 32, "height": 16})).unwrap();
        let lid = session.execute("layer.newSolid", json!({"width": 8, "height": 8})).unwrap()["layer"].as_u64().unwrap();
        let path = if angle { "transform/rotation" } else { "transform/position" };
        let prop = session.active_comp().unwrap().layer(LayerId(lid)).unwrap().props.prop(path).unwrap();
        let uid = prop.uid;
        let original = prop.value.clone();
        let undo = session.history.undo.len();
        let panel = PanelKind::Properties;
        let id = if angle { format!("properties.prop.{uid}.value") } else { format!("properties.prop.{uid}.value.0") };
        let mut app = EffectcraftApp::new(session);
        app.show_panel(panel);
        app.toggle_maximize(panel);
        let ctx = Context::default();
        crate::framework::install_headless(&ctx);
        let bounds = Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 1000.0));
        let mut frame = eframe::Frame::_new_kittest();
        let mut time = 0.0;
        let mut step = |app: &mut EffectcraftApp, events| {
            time += 1.0 / 60.0;
            let mut raw = RawInput { screen_rect: Some(bounds), time: Some(time), events, ..Default::default() };
            app.raw_input_hook(&ctx, &mut raw);
            let mut warp = None;
            let mut out = ctx.run_ui(raw, |ui| {
                app.logic(ui.ctx(), &mut frame);
                app.ui(ui, &mut frame);
                finish_frame(ui.ctx(), bounds, |p| {
                    warp = Some(p);
                    Some(p)
                });
            });
            out.textures_delta.clear();
            warp
        };
        for _ in 0..4 {
            step(&mut app, vec![]);
        }
        for gesture in 1..=2 {
            let direction = if gesture == 1 { -1.0 } else { 1.0 };
            let r = app.auto.find(&id).unwrap().rect;
            let p = pos2(r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
            step(
                &mut app,
                vec![Event::PointerMoved(p), Event::PointerButton { pos: p, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }],
            );
            step(&mut app, vec![Event::PointerMoved(p + vec2(direction * 10.0, 0.0))]);
            let mut last = p;
            for _ in 0..3 {
                let edge = if direction < 0.0 { 1.0 } else { 1599.0 };
                let target = step(&mut app, vec![Event::PointerMoved(pos2(edge, p.y))]).expect("real property scrubs wrap");
                let before = app.session.active_comp().unwrap().layer(LayerId(lid)).unwrap().props.find(uid).unwrap().value.clone();
                step(&mut app, vec![Event::PointerMoved(target)]);
                assert_eq!(app.session.active_comp().unwrap().layer(LayerId(lid)).unwrap().props.find(uid).unwrap().value, before);
                last = target + vec2(direction * 10.0, 0.0);
                step(&mut app, vec![Event::PointerMoved(last)]);
                if angle {
                    let value = app.session.active_comp().unwrap().layer(LayerId(lid)).unwrap().props.find(uid).unwrap().value.as_f64();
                    assert!((value - before.as_f64() - f64::from(direction) * 5.0).abs() < 1e-6);
                }
            }
            step(&mut app, vec![Event::PointerButton { pos: last, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }]);
            assert_eq!(app.session.history.undo.len(), undo + gesture, "each drag is one undo step: {panel:?}");
        }
        app.session.execute("edit.undo", json!({})).unwrap();
        app.session.execute("edit.undo", json!({})).unwrap();
        assert_eq!(app.session.active_comp().unwrap().layer(LayerId(lid)).unwrap().props.find(uid).unwrap().value, original);
    }
}

/// Past the right edge, back past the left edge, then past the right edge again, in small steps
/// as a hand moves: every crossing wraps and the object follows the hand.
#[test]
fn an_object_drag_wraps_back_and_forth_in_small_steps() {
    let mut s = Scrub::new();
    s.object = true;
    s.begin();
    let mut real = pos2(115.0, 108.0);
    let mut travelled = s.value;
    for (dir, laps) in [(1.0f32, 1), (-1.0, 2), (1.0, 2), (-1.0, 1)] {
        let mut crossed = 0;
        while crossed < laps {
            let next = pos2((real.x + dir * 3.0).clamp(0.0, 799.0), real.y);
            travelled += f64::from(next.x - real.x);
            let warps = s.warps.len();
            s.move_to(next);
            real = next;
            if s.warps.len() > warps {
                crossed += 1;
                real = *s.warps.last().unwrap();
                s.move_to(real);
            }
            assert!((s.value - travelled).abs() < 1e-3, "dir {dir}: value {} vs hand travel {travelled}", s.value);
            assert!(s.warps.len() < 40, "runaway warps");
        }
    }
    assert_eq!(s.warps.len(), 6);
}

/// Letting go after a wrap: the frame of the release is in the drag's coordinates like every frame
/// before it, so a gesture that reads the pointer's place there (the viewer's Move, a rotation
/// ring, a scale handle) finds it where the drag is, not one screen width back. Four ways the
/// release arrives: after a move that followed the warp (Windows, X11 send one for the warp
/// itself), as the first event after the warp (macOS sends none), with the hand still moving (a
/// move on either side of it in its frame), and made up when the window loses the focus. On the
/// frame after it the pointer is where it really is again, for hovering and the wheel. Breaks if
/// `prepare_input` forgets the wrap before it has placed the release.
#[test]
fn the_release_after_a_wrap_lands_where_the_drag_is() {
    let release = |pos| Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE };
    for case in ["a move, then the release", "the release first", "released on the move", "the focus lost"] {
        let mut s = Scrub::new();
        s.object = true;
        s.begin();
        s.move_to(pos2(799.0, 108.0));
        let target = *s.warps.last().expect("the drag wraps at the screen's edge");
        let real = if case == "the release first" {
            target
        } else {
            s.move_to(target);
            s.move_to(target + vec2(25.0, 0.0));
            target + vec2(25.0, 0.0)
        };
        let (value, during) = (s.value, s.place.expect("the drag reads the pointer"));
        assert!(during.x > 790.0, "{case}: the drag goes on past the edge: {during:?}");
        let (events, travel) = match case {
            "the focus lost" => (vec![Event::WindowFocused(false)], 0.0),
            "released on the move" => {
                (vec![Event::PointerMoved(real + vec2(2.0, 0.0)), release(real + vec2(2.0, 0.0)), Event::PointerMoved(real + vec2(5.0, 0.0))], 5.0)
            }
            _ => (vec![release(real)], 0.0),
        };
        s.frame(events, case != "the focus lost");
        let released = s.place.expect("the drag reads the pointer");
        assert!(released.distance(during + vec2(travel, 0.0)) < 0.5, "{case}: the release is at {released:?}, the drag was at {during:?}, {travel} on");
        assert_eq!(s.value, value, "{case}: the release moves nothing");
        s.frame(vec![], case != "the focus lost");
        let after = s.ctx.input(|i| i.pointer.latest_pos()).expect("the pointer is somewhere");
        assert!(after.distance(real + vec2(travel, 0.0)) < 0.5, "{case}: a frame later the pointer is at {after:?}, really at {real:?}, {travel} on");
    }
}

/// A press that follows a wrapped drag's release in the same frame is a new press, where the
/// pointer really is: it must hit what is under the real pointer.
#[test]
fn a_press_in_the_frame_of_a_wrapped_release_is_where_the_pointer_is() {
    let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    let mut s = Scrub::new();
    s.object = true;
    s.begin();
    s.move_to(pos2(799.0, 108.0));
    let target = *s.warps.last().expect("the drag wraps at the screen's edge");
    s.move_to(target);
    let again = target + vec2(3.0, 0.0);
    s.frame(vec![button(target, false), Event::PointerMoved(again), button(again, true)], true);
    assert_eq!(s.ctx.input(|i| i.pointer.press_origin()), Some(again));
    s.frame(vec![], true);
    assert_eq!(s.ctx.input(|i| i.pointer.latest_pos()), Some(again), "and nothing moves it afterwards");
}

/// The viewer's drags that read the pointer's place and may wrap, in the real app: a layer moved
/// by its body, a rotation ring and a scale handle of the 3D gizmo. Each is dragged past the
/// screen's edge, a little further after the wrap, and let go: the release leaves the layer as
/// the drag had it. Breaks if the frame of the release is not placed where the drag is (the layer
/// jumped back by one screen width, a ring's angle flipped), or if a drag takes the pointer's
/// travel on that frame from somewhere a wrap is not counted in.
#[test]
fn viewer_drags_let_go_after_a_wrap_stay_as_the_drag_left_them() {
    use crate::EffectcraftApp;
    use eframe::App;
    use serde_json::json;

    let mut jumped = vec![];
    for (name, part, prop) in
        [("a layer move", "anchor", "position"), ("a rotation ring", "gizmo.ring.z", "rotation"), ("a scale handle", "gizmo.scale.x", "scale")]
    {
        let mut session = effectcraft_engine::Session::default();
        session.execute("comp.new", json!({"width": 640, "height": 360})).unwrap();
        let lid = session.execute("layer.newSolid", json!({"color": "#ff0000", "width": 200, "height": 200})).unwrap()["layer"].as_u64().unwrap();
        session.execute("layer.setSwitch", json!({"layer": lid, "switch": "threeD", "value": true})).unwrap();
        session.execute("layer.select", json!({"layers": [lid]})).unwrap();
        session.execute("view.gizmoMode", json!({"value": "all"})).unwrap();
        session.execute("view.3d.custom1", json!({})).unwrap();
        let mut app = EffectcraftApp::new(session);
        let ctx = Context::default();
        crate::framework::install_headless(&ctx);
        let bounds = Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 1000.0));
        let mut frame = eframe::Frame::_new_kittest();
        let mut time = 0.0;
        let mut step = |app: &mut EffectcraftApp, events| {
            time += 1.0 / 60.0;
            let mut raw = RawInput { screen_rect: Some(bounds), time: Some(time), events, ..Default::default() };
            app.raw_input_hook(&ctx, &mut raw);
            let mut warp = None;
            let mut out = ctx.run_ui(raw, |ui| {
                app.logic(ui.ctx(), &mut frame);
                app.ui(ui, &mut frame);
                finish_frame(ui.ctx(), bounds, |p| {
                    warp = Some(p);
                    Some(p)
                });
            });
            out.textures_delta.clear();
            warp
        };
        let centre = |app: &EffectcraftApp, id: &str| app.auto.find(id).map(|e| pos2(e.rect[0] + e.rect[2] / 2.0, e.rect[1] + e.rect[3] / 2.0));
        let (anchor_id, part_id) =
            (format!("viewer.anchor.{lid}"), part.replacen("gizmo", &format!("viewer.gizmo.{lid}"), 1).replace("anchor", &format!("viewer.anchor.{lid}")));
        for _ in 0..40 {
            step(&mut app, vec![]);
            if centre(&app, &part_id).is_some() && centre(&app, &anchor_id).is_some() {
                break;
            }
        }
        let anchor = centre(&app, &anchor_id).expect("the selected layer's anchor point is drawn");
        // A press on the layer's body beside its anchor point, or on the gizmo's part; the drag
        // goes to the screen edge on the part's side of the anchor point, so a scale handle is
        // pulled outwards.
        let at = if part == "anchor" { anchor + vec2(20.0, 20.0) } else { centre(&app, &part_id).expect("the gizmo's part is drawn") };
        let side = if at.x < anchor.x { -1.0 } else { 1.0 };
        let value = |app: &mut EffectcraftApp| -> Vec<f64> {
            let v = app.session.execute("prop.get", json!({"layer": lid, "path": format!("transform/{prop}")})).unwrap()["value"].clone();
            v.as_array().map_or_else(|| vec![v.as_f64().unwrap()], |a| a.iter().map(|x| x.as_f64().unwrap()).collect())
        };
        let start = value(&mut app);
        step(
            &mut app,
            vec![Event::PointerMoved(at), Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }],
        );
        let mut real = at;
        let mut to = None;
        for _ in 0..200 {
            real = pos2((real.x + side * 40.0).clamp(1.0, 1599.0), real.y);
            if let Some(t) = step(&mut app, vec![Event::PointerMoved(real)]) {
                to = Some(t);
                break;
            }
        }
        let to = to.unwrap_or_else(|| panic!("{name} wraps at the screen's edge"));
        step(&mut app, vec![Event::PointerMoved(to)]);
        let on = to + vec2(side * 20.0, 0.0);
        step(&mut app, vec![Event::PointerMoved(on)]);
        let dragged = value(&mut app);
        assert_ne!(dragged, start, "{name}: the drag changed {prop}");
        step(&mut app, vec![Event::PointerButton { pos: on, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }]);
        step(&mut app, vec![]);
        let released = value(&mut app);
        if dragged.iter().zip(&released).any(|(a, b)| (a - b).abs() > 1e-6) {
            jumped.push(format!("{name}: {prop} {dragged:?} became {released:?} on the release"));
        }
    }
    assert!(jumped.is_empty(), "the release after a wrap moved the layer: {jumped:#?}");
}
