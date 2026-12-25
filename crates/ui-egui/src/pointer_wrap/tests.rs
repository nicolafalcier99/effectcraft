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
    /// The button the `object` drag runs on.
    button: PointerButton,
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
            button: PointerButton::Primary,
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
                // A viewer gesture: the drag's travel moves the object, and it opts in as the
                // viewer does for the gestures that follow a wrapped pointer.
                let resp = ui.interact(Rect::from_min_size(pos2(100.0, 100.0), vec2(60.0, 20.0)), Id::unique("object"), egui::Sense::drag());
                track_viewer(&resp, self.button);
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
        self.frame(vec![Event::PointerMoved(p), Event::PointerButton { pos: p, button: self.button, pressed: true, modifiers: Modifiers::NONE }], true);
        self.move_to(p + vec2(10.0, 0.0));
    }
}

#[test]
fn angle_degrees_continue_across_zero_and_repeated_monitor_wraps() {
    for initial in [359.5, -720.0] {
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

/// A right-button drag (Alt + right-drag dollies a 3D view) goes on past the screen's edge too,
/// and ends like any other when the window loses the focus with the button down.
#[test]
fn a_right_button_drag_wraps_and_ends_on_its_own_button() {
    let mut s = Scrub::new();
    s.object = true;
    s.button = PointerButton::Secondary;
    s.begin();
    s.move_to(pos2(799.0, 108.0));
    let target = *s.warps.last().expect("a right-button drag wraps at the screen's edge");
    s.move_to(target);
    let before = s.value;
    s.move_to(target + vec2(20.0, 0.0));
    assert_eq!(s.value, before + 20.0, "the drag carries on");
    s.frame(vec![Event::WindowFocused(false)], false);
    assert!(!s.ctx.input(|i| i.pointer.button_down(PointerButton::Secondary)), "the right button is let go");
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

#[test]
fn letting_go_after_a_wrap_ends_where_the_drag_was_drawn_and_hands_back_the_real_pointer() {
    let mut s = Scrub::new();
    s.begin();
    s.move_to(pos2(799.0, 108.0));
    let target = *s.warps.last().unwrap();
    s.move_to(target);
    let release = |pos| vec![Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }];
    s.frame(release(target), true);
    let drawn = s.ctx.input(|i| i.pointer.latest_pos()).unwrap();
    assert!(drawn.x > 700.0, "the button-up is where the drag was drawn, not on the far side: {drawn:?}");
    s.frame(vec![], true);
    assert_eq!(s.ctx.input(|i| i.pointer.latest_pos()), Some(target), "the next frame starts from the real pointer");
}

#[test]
fn release_does_not_restore_a_pointer_outdated_by_a_new_press_or_departure() {
    let press = pos2(345.0, 120.0);
    for (event, expected) in [
        (Event::PointerButton { pos: press, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }, Some(press)),
        (Event::PointerGone, None),
    ] {
        let mut s = Scrub::new();
        s.begin();
        s.move_to(pos2(799.0, 108.0));
        let target = *s.warps.last().unwrap();
        s.move_to(target);
        s.frame(vec![Event::PointerButton { pos: target, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }, event], true);
        assert_eq!(s.ctx.data(|d| d.get_temp::<Pos2>(restore_id())), None);
        s.frame(vec![], true);
        assert_eq!(s.ctx.input(|i| i.pointer.latest_pos()), expected);
    }
}

/// The real app, one frame at a time, with the hooks the desktop frame loop runs around egui.
struct AppRig {
    app: crate::EffectcraftApp,
    ctx: Context,
    frame: eframe::Frame,
    time: f64,
    bounds: Rect,
}

impl AppRig {
    fn new(session: effectcraft_engine::Session) -> Self {
        Self::with_system(session, std::sync::Arc::new(craft_window::system::NoWindows))
    }

    fn with_system(session: effectcraft_engine::Session, system: std::sync::Arc<dyn craft_window::system::WindowSystem>) -> Self {
        use crate::dock::PanelKind;
        let mut app = crate::EffectcraftApp::new(session);
        app.show_panel(PanelKind::Composition);
        app.toggle_maximize(PanelKind::Composition);
        let ctx = Context::default();
        crate::framework::install_with(&ctx, Default::default(), system).unwrap();
        let mut rig = Self { app, ctx, frame: eframe::Frame::_new_kittest(), time: 0.0, bounds: Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 1000.0)) };
        for _ in 0..6 {
            rig.step(vec![]);
        }
        rig
    }

    /// One frame. Returns where the app asked to move the real cursor, if it did.
    fn step(&mut self, events: Vec<Event>) -> Option<Pos2> {
        self.step_focused(events, true)
    }

    fn step_focused(&mut self, events: Vec<Event>, focused: bool) -> Option<Pos2> {
        use eframe::App;
        self.time += 1.0 / 60.0;
        let mut raw = RawInput { screen_rect: Some(self.bounds), time: Some(self.time), events, focused, ..Default::default() };
        self.app.raw_input_hook(&self.ctx, &mut raw);
        let (app, frame, bounds) = (&mut self.app, &mut self.frame, self.bounds);
        let mut warp = None;
        let mut out = self.ctx.run_ui(raw, |ui| {
            app.logic(ui.ctx(), frame);
            app.ui(ui, frame);
            finish_frame(ui.ctx(), bounds, |p| {
                warp = Some(p);
                Some(p)
            });
        });
        out.textures_delta.clear();
        warp
    }

    fn at(&self, comp: [f32; 2]) -> Pos2 {
        crate::panels::viewer::comp_to_screen(&self.ctx, comp).expect("the viewer has drawn")
    }

    fn button(&mut self, pos: Pos2, button: PointerButton, pressed: bool) -> Option<Pos2> {
        self.step(vec![Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE }])
    }

    fn undo_steps(&self) -> usize {
        self.app.session.history.undo.len()
    }

    /// Drag from `press` to the right edge of the screen and on, then let go.
    /// Returns the warp target the app asked for, if it did.
    fn drag_past_the_edge(&mut self, press: Pos2, button: PointerButton, value: impl Fn(&Self) -> f64, writes_undo: bool, trailing_move: bool) -> Option<Pos2> {
        let undo = self.undo_steps();
        self.step(vec![Event::PointerMoved(press)]);
        self.button(press, button, true);
        self.step(vec![Event::PointerMoved(press + vec2(14.0, 3.0))]);
        self.step(vec![Event::PointerMoved(press + vec2(40.0, 6.0))]);
        let target = self.step(vec![Event::PointerMoved(pos2(1599.0, press.y + 6.0))])?;
        let at_the_edge = value(self);
        self.step(vec![Event::PointerMoved(target)]);
        assert!((value(self) - at_the_edge).abs() < 1e-6, "the cursor jump itself changes nothing");
        let on = target + vec2(30.0, 0.0);
        self.step(vec![Event::PointerMoved(on)]);
        let drawn = value(self);
        assert!((drawn - at_the_edge).abs() > 1e-6, "the drag carries on after the wrap");
        // The button comes up one step further on, with or without a last move in the same frame.
        let up = on + vec2(5.0, 0.0);
        let mut events = vec![Event::PointerButton { pos: up, button, pressed: false, modifiers: Modifiers::NONE }];
        if trailing_move {
            events.push(Event::PointerMoved(up));
        }
        self.step(events);
        self.step(vec![]);
        let (last_step, jump_back) = ((value(self) - drawn).abs(), (drawn - at_the_edge).abs());
        assert!(last_step < jump_back, "letting go leaves it where it was drawn, not on the far side: {drawn} -> {}", value(self));
        assert_eq!(self.undo_steps(), undo + usize::from(writes_undo), "the whole drag is one undo step");
        Some(target)
    }
}

fn viewer_session() -> (effectcraft_engine::Session, u64) {
    use serde_json::json;
    let mut session = effectcraft_host::session();
    session.execute("comp.new", json!({"width": 640, "height": 360, "duration": 2})).unwrap();
    let solid = session.execute("layer.newSolid", json!({"width": 200, "height": 200})).unwrap()["layer"].as_u64().unwrap();
    session.execute("layer.select", json!({"layers": [solid]})).unwrap();
    (session, solid)
}

/// The first number of a layer property (its x for a position, scale or anchor).
fn prop(rig: &AppRig, layer: u64, path: &str) -> f64 {
    use effectcraft_engine::project::LayerId;
    rig.app.session.active_comp().unwrap().layer(LayerId(layer)).unwrap().props.prop(path).unwrap().value.as_f64()
}

#[test]
fn viewer_moves_scales_rotations_anchor_drags_and_pans_carry_on_across_the_screen_edge() {
    use crate::state::Tool;
    type Value = Box<dyn Fn(&AppRig) -> f64>;
    let cases: Vec<(&str, Tool, PointerButton, [f32; 2], bool, fn(u64) -> Value)> = vec![
        ("move", Tool::Selection, PointerButton::Primary, [300.0, 150.0], true, |l| Box::new(move |r: &AppRig| prop(r, l, "transform/position"))),
        ("scale", Tool::Selection, PointerButton::Primary, [420.0, 180.0], true, |l| Box::new(move |r: &AppRig| prop(r, l, "transform/scale"))),
        ("rotate", Tool::Rotate, PointerButton::Primary, [370.0, 180.0], true, |l| Box::new(move |r: &AppRig| prop(r, l, "transform/rotation"))),
        ("anchor", Tool::PanBehind, PointerButton::Primary, [320.0, 180.0], true, |l| Box::new(move |r: &AppRig| prop(r, l, "transform/anchor"))),
        ("hand pan", Tool::Hand, PointerButton::Primary, [320.0, 180.0], false, |_| Box::new(|r: &AppRig| f64::from(r.app.ui.viewer.pan[0]))),
        ("middle-button pan", Tool::Selection, PointerButton::Middle, [320.0, 180.0], false, |_| Box::new(|r: &AppRig| f64::from(r.app.ui.viewer.pan[0]))),
    ];
    for (name, tool, button, comp, writes_undo, value) in cases {
        let (session, solid) = viewer_session();
        let mut rig = AppRig::new(session);
        rig.app.ui.tool = tool;
        rig.step(vec![]);
        let press = rig.at(comp);
        let target = rig.drag_past_the_edge(press, button, value(solid), writes_undo, name == "scale" || name == "anchor");
        assert!(target.is_some_and(|t| t.x < 16.0), "{name}: the drag wraps at the screen edge");
    }
}

/// The Rotation tool and a rotation ring pulled off one edge of the screen and in again on the
/// other, lap after lap, with a hand that drifts sideways, so the pointer comes past the anchor
/// point now on one side and now on the other: every lap goes on turning the layer the way it was
/// going, as far as the lap before, and pulled back over the same edges, onto the first screen and
/// on, it turns back all the way. The cursor's jump adds nothing and the button's last step counts
/// as any other. Breaks if a wrapped drag takes the pointer's angle
/// round the anchor point: on the continuous line it turned slower and slower, and where the pointer
/// is on the screen it turned back as soon as the pointer passed on the other side.
#[test]
fn a_rotation_keeps_its_pace_and_way_however_often_the_drag_crosses_the_screen() {
    use crate::state::Tool;
    use serde_json::json;
    let pulls = [vec2(10.0, 0.0), vec2(10.0, -0.3), vec2(10.0, 0.4), vec2(-10.0, 0.3), vec2(0.4, 10.0), vec2(-0.4, -10.0)];
    for (ring, pull) in [false, true].into_iter().flat_map(|ring| pulls.map(|pull| (ring, pull))) {
        let name = format!("{} pulled by {pull:?}", if ring { "ring" } else { "Rotation tool" });
        let (mut session, solid) = viewer_session();
        if ring {
            session.execute("layer.setSwitch", json!({"layer": solid, "switch": "threeD", "value": true})).unwrap();
            session.execute("view.gizmoMode", json!({"value": "rotate"})).unwrap();
        }
        let mut rig = AppRig::new(session);
        rig.app.ui.tool = if ring { Tool::Selection } else { Tool::Rotate };
        for _ in 0..6 {
            rig.step(vec![]);
        }
        let anchor = rig.at([320.0, 180.0]);
        let radius = if ring {
            let r = rig.app.auto.find(&format!("viewer.gizmo.{solid}.ring.z")).expect("the ring is drawn").rect;
            pos2(r[0] + r[2] / 2.0, r[1] + r[3] / 2.0).distance(anchor)
        } else {
            60.0
        };
        // Beside the anchor point, square to the pull.
        let press = anchor + if pull.x.abs() > pull.y.abs() { vec2(0.0, radius) } else { vec2(radius, 0.0) };
        let turn = |rig: &AppRig| prop(rig, solid, "transform/rotation");
        let undo = rig.undo_steps();
        rig.step(vec![Event::PointerMoved(press)]);
        rig.button(press, PointerButton::Primary, true);
        // (a pointer stops short of the far edges, so a wrap there is not the mirror of one here)
        let inside = Rect::from_min_max(Pos2::ZERO, pos2(1599.0, 999.0));
        let (mut real, mut laps, mut lap_start) = (press, vec![], None);
        for _ in 0..4000 {
            real = inside.clamp(real + pull);
            let Some(to) = rig.step(vec![Event::PointerMoved(real)]) else { continue };
            let edge = turn(&rig);
            rig.step(vec![Event::PointerMoved(to)]);
            assert!((turn(&rig) - edge).abs() < 1e-3, "{name}: the jump itself turns nothing");
            if let Some(from) = lap_start.replace(edge) {
                laps.push(edge - from);
            }
            real = to;
            if laps.len() == 4 {
                break;
            }
        }
        assert_eq!(laps.len(), 4, "{name}: the drag crosses the screen again and again");
        let first = laps[0];
        assert!(first.abs() > 90.0, "{name}: a lap turns the layer well round: {laps:?}");
        assert!(laps.iter().all(|l| (l - first).abs() < 0.15 * first.abs()), "{name}: every lap turns it as far as the first: {laps:?}");
        assert!(lap_start.is_some_and(|end| (end - laps.iter().sum::<f64>()) * first >= 0.0), "{name}: the way it turned before the first wrap");
        // Back over every edge it crossed, onto the first screen and 600 points on.
        let (mut wraps, mut before) = (0, turn(&rig));
        for _ in 0..4000 {
            real = inside.clamp(real - pull);
            let jump = rig.step(vec![Event::PointerMoved(real)]);
            let now = turn(&rig);
            assert!((now - before) * first <= 1e-3, "{name}: pulled back it turned on, from {before} to {now}, after {wraps} edges");
            before = now;
            if let Some(to) = jump {
                rig.step(vec![Event::PointerMoved(to)]);
                real = to;
                wraps += 1;
            }
            if wraps == 5 && (real - press).dot(pull.normalized()) < 200.0 {
                break;
            }
        }
        assert_eq!(wraps, 5, "{name}: back on the first screen");
        // And the button's last step, on the move.
        let at = turn(&rig);
        rig.step(vec![Event::PointerMoved(real - pull)]);
        let step = turn(&rig) - at;
        assert!(step * first < 0.0, "{name}: it still turns back: {step}");
        rig.button(real - pull * 2.0, PointerButton::Primary, false);
        rig.step(vec![]);
        assert!((turn(&rig) - at - step * 2.0).abs() < 0.1 * step.abs(), "{name}: the step of the release counts as any other");
        assert_eq!(rig.undo_steps(), undo + 1, "{name}: one undo step");
    }
}

/// The Rotation tool and a ring turned by going round and round the anchor point so wide that every
/// round goes off the top of the screen and in again: each round is one full turn, as it is when
/// the round stays on the screen. Breaks if every wrap makes the drag a slider: the way there and
/// the way back then cancel out and the layer only swings.
#[test]
fn a_hand_going_round_the_anchor_point_turns_a_full_turn_a_round_over_the_screens_edge() {
    use crate::state::Tool;
    use serde_json::json;
    for ring in [false, true] {
        let (mut session, solid) = viewer_session();
        if ring {
            session.execute("layer.setSwitch", json!({"layer": solid, "switch": "threeD", "value": true})).unwrap();
            session.execute("view.gizmoMode", json!({"value": "rotate"})).unwrap();
        }
        let mut rig = AppRig::new(session);
        rig.app.ui.tool = if ring { Tool::Selection } else { Tool::Rotate };
        for _ in 0..6 {
            rig.step(vec![]);
        }
        let anchor = rig.at([320.0, 180.0]);
        let grab = if ring {
            let r = rig.app.auto.find(&format!("viewer.gizmo.{solid}.ring.z")).expect("the ring is drawn").rect;
            pos2(r[0] + r[2] / 2.0, r[1] + r[3] / 2.0).distance(anchor)
        } else {
            60.0
        };
        let turn = |rig: &AppRig| prop(rig, solid, "transform/rotation");
        let press = anchor + vec2(grab, 0.0);
        rig.step(vec![Event::PointerMoved(press)]);
        rig.button(press, PointerButton::Primary, true);
        // To the right, 60 points further out than the top of the screen is, then round and round.
        let radius = anchor.y + 60.0;
        let inside = Rect::from_min_max(Pos2::ZERO, pos2(1599.0, 999.0));
        assert!(inside.shrink(20.0).x_range().contains(anchor.x + radius), "ring {ring}: the way out stays on the screen: {anchor:?}");
        let mut path: Vec<Pos2> = (1..=20).map(|i| anchor + vec2(grab + (radius - grab) * i as f32 / 20.0, 0.0)).collect();
        path.extend((1..=3 * 120).map(|i| anchor + egui::Vec2::angled((i as f32 * 3.0).to_radians()) * radius));
        let (mut real, mut last, mut wraps, mut rounds) = (press, press, 0, vec![]);
        for (i, p) in path.into_iter().enumerate() {
            real = inside.clamp(real + (p - last));
            last = p;
            if let Some(to) = rig.step(vec![Event::PointerMoved(real)]) {
                rig.step(vec![Event::PointerMoved(to)]);
                real = to;
                wraps += 1;
            }
            if i >= 20 && (i - 19) % 120 == 0 {
                rounds.push(turn(&rig));
            }
        }
        assert!(wraps >= 6, "ring {ring}: every round goes over the edge and back: {wraps}");
        for (n, turned) in rounds.iter().enumerate() {
            assert!((turned - 360.0 * (n + 1) as f64).abs() < 30.0, "ring {ring}: a full turn a round: {rounds:?}");
        }
    }
}

#[test]
fn control_drag_survives_the_native_buttons_up_snapshot() {
    use craft_window::system::{FakeSystem, HeldButtons};
    use serde_json::json;

    let up = Some(HeldButtons::NONE);
    for (held, focused, shift) in [(None, true, false), (up, true, false), (up, false, false), (up, false, true)] {
        let system = std::sync::Arc::new(FakeSystem::new());
        system.set_buttons_held(held);
        let (mut session, solid) = viewer_session();
        // Shift toggles the hit layer before the viewer builds the move set.
        // Start unselected so that a Shift drag selects the layer it moves.
        if shift {
            session.execute("layer.select", json!({"layers": []})).unwrap();
        }
        let mut rig = AppRig::with_system(session, system.clone());
        rig.app.ui.tool = crate::state::Tool::Selection;
        let (from, to) = (rig.at([300.0, 150.0]), rig.at([450.0, 150.0]));
        let start = prop(&rig, solid, "transform/position");
        let undo = rig.undo_steps();
        let params = json!({"from":{"x":from.x,"y":from.y},"to":{"x":to.x,"y":to.y},"steps":12,"modifiers":{"shift":shift}});
        let (request, reply) = crate::ControlRequest::new("ui.drag", params);
        let (tx, rx) = std::sync::mpsc::channel();
        rig.app.control_rx = Some(rx);
        tx.send(request).unwrap();
        let mut releases = vec![];
        let mut result = None;
        for _ in 0..32 {
            assert_eq!(rig.step_focused(vec![], focused), None);
            rig.ctx.input(|input| {
                for event in &input.events {
                    if let Event::PointerButton { button: PointerButton::Primary, pressed: false, pos, modifiers } = event {
                        releases.push((*pos, modifiers.shift));
                    }
                }
            });
            if let Ok(value) = reply.try_recv() {
                result = Some(value);
                break;
            }
        }
        assert_eq!(result.expect("drag reply")["ok"], true);
        assert_eq!(releases, [(to, shift)], "held={held:?}, focused={focused}, shift={shift}");
        let travelled = prop(&rig, solid, "transform/position") - start;
        assert!((travelled - 150.0).abs() < 1.0, "held={held:?}, focused={focused}, shift={shift}: travelled {travelled}");
        assert_eq!(rig.undo_steps(), undo + 1);
        assert!(system.warps().is_empty());
        assert!(!rig.ctx.input(|i| i.pointer.primary_down()));

        // A real press whose release the window missed must still be repaired.
        if held.is_some() && focused {
            rig.button(to, PointerButton::Primary, true);
            assert!(rig.ctx.input(|i| i.pointer.primary_down()));
            rig.step(vec![Event::PointerMoved(from)]);
            assert!(rig.ctx.input(|i| i.pointer.primary_released()));
        }
    }
}

/// An agent's drag in a window without keyboard focus, on Wayland: the window's position is
/// unknown there, so `finish_frame` never runs and only `finish_native` can drop the tracked drag.
#[test]
fn an_injected_viewer_drag_in_an_unfocused_window_travels_the_whole_distance() {
    use eframe::App;
    // The window never has focus, or loses it once the drag is under way.
    for focused_frames in [0, 6] {
        let (session, solid) = viewer_session();
        let mut rig = AppRig::new(session);
        let (from, to) = (rig.at([300.0, 150.0]), rig.at([450.0, 150.0]));
        let start = prop(&rig, solid, "transform/position");
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        rig.app.synthetic.extend([Event::PointerMoved(from), button(from, true)]);
        rig.app.synthetic.extend((1..=12u8).map(|i| Event::PointerMoved(from.lerp(to, f32::from(i) / 12.0))));
        rig.app.synthetic.push(button(to, false));
        // One queued pointer event is applied per frame.
        for n in 0..rig.app.synthetic.len() + 2 {
            rig.time += 1.0 / 60.0;
            let focused = n < focused_frames;
            let mut raw = RawInput { screen_rect: Some(rig.bounds), time: Some(rig.time), focused, ..Default::default() };
            rig.app.raw_input_hook(&rig.ctx, &mut raw);
            let mut out = rig.ctx.run_ui(raw, |ui| {
                rig.app.logic(ui.ctx(), &mut rig.frame);
                rig.app.ui(ui, &mut rig.frame);
            });
            out.textures_delta.clear();
            if !focused {
                assert!(rig.ctx.data(|d| d.get_temp::<State>(state_id())).is_none_or(|s| s.numeric.is_none()), "no drag stays tracked");
            }
        }
        let travelled = prop(&rig, solid, "transform/position") - start;
        assert!((travelled - 150.0).abs() < 1.0, "focused for {focused_frames} frames: the layer travelled {travelled} of 150");
    }
}

#[test]
fn camera_tool_orbit_carries_on_across_the_screen_edge() {
    use crate::state::Tool;
    use serde_json::json;
    let (mut session, solid) = viewer_session();
    session.execute("layer.setSwitch", json!({"layer": solid, "switch": "threeD", "value": true})).unwrap();
    let camera = session.execute("layer.newCamera", json!({"position": [320, 180, -600], "poi": [320, 180, 0]})).unwrap()["layer"].as_u64().unwrap();
    let mut rig = AppRig::new(session);
    rig.app.ui.tool = Tool::OrbitScene;
    rig.step(vec![]);
    let press = rig.at([320.0, 180.0]);
    let target = rig.drag_past_the_edge(press, PointerButton::Primary, |r| prop(r, camera, "transform/position"), true, false);
    assert!(target.is_some_and(|t| t.x < 16.0), "the orbit wraps at the screen edge");
}

#[test]
fn viewer_drags_that_end_where_the_pointer_is_keep_stopping_at_the_screen_edge() {
    use crate::state::Tool;
    for (tool, from) in [(Tool::Rectangle, [320.0, 180.0]), (Tool::Selection, [600.0, 340.0])] {
        let (session, _) = viewer_session();
        let mut rig = AppRig::new(session);
        rig.app.ui.tool = tool;
        rig.step(vec![]);
        let press = rig.at(from);
        rig.step(vec![Event::PointerMoved(press)]);
        rig.button(press, PointerButton::Primary, true);
        rig.step(vec![Event::PointerMoved(press + vec2(14.0, 3.0))]);
        assert!(rig.step(vec![Event::PointerMoved(pos2(1599.0, press.y))]).is_none(), "{tool:?}: no wrap");
        rig.button(pos2(1599.0, press.y), PointerButton::Primary, false);
    }
}

#[test]
fn losing_focus_in_the_frame_that_acknowledges_a_wrap_releases_where_the_drag_was_drawn() {
    let mut s = Scrub::new();
    s.begin();
    s.move_to(pos2(799.0, 108.0));
    let target = *s.warps.last().unwrap();
    let value = s.value;
    s.frame(vec![Event::PointerMoved(target), Event::WindowFocused(false)], false);
    assert_eq!(s.value, value, "the release does not move the value by another monitor width");
    let drawn = s.ctx.input(|i| i.pointer.latest_pos()).unwrap();
    assert!(drawn.x > 700.0 && drawn.x < 800.0, "the release is where the drag was drawn: {drawn:?}");
    s.frame(vec![], true);
    assert_eq!(s.ctx.input(|i| i.pointer.latest_pos()), Some(target), "the next frame starts from the real pointer");
}

#[test]
fn pressing_primary_during_a_wrapped_middle_button_pan_does_not_jump_the_view() {
    use crate::state::Tool;
    let (session, _) = viewer_session();
    let mut rig = AppRig::new(session);
    rig.app.ui.tool = Tool::Selection;
    rig.step(vec![]);
    let press = rig.at([320.0, 180.0]);
    rig.step(vec![Event::PointerMoved(press)]);
    rig.button(press, PointerButton::Middle, true);
    rig.step(vec![Event::PointerMoved(press + vec2(14.0, 3.0))]);
    rig.step(vec![Event::PointerMoved(press + vec2(40.0, 6.0))]);
    let target = rig.step(vec![Event::PointerMoved(pos2(1599.0, press.y + 6.0))]).expect("the pan wraps");
    rig.step(vec![Event::PointerMoved(target)]);
    rig.step(vec![Event::PointerMoved(target + vec2(30.0, 0.0))]);
    let before = rig.app.ui.viewer.pan[0];
    rig.button(target + vec2(30.0, 0.0), PointerButton::Primary, true);
    let after = rig.app.ui.viewer.pan[0];
    assert!((after - before).abs() < 1.0, "pressing Primary with Middle held keeps the pan continuous: {before} -> {after}");
}

/// A mask vertex drag does not wrap: at the edge of the view it pans the view, and a wrap would
/// add to that.
#[test]
fn a_vertex_drag_does_not_wrap_at_the_screen_edge() {
    use serde_json::json;
    let (mut session, solid) = viewer_session();
    let mask =
        session.execute("mask.new", json!({"layer": solid, "vertices": [[50, 50], [150, 50], [150, 150]], "closed": true})).unwrap()["mask"].as_u64().unwrap();
    session.execute("layer.select", json!({"layers": [solid]})).unwrap();
    session.execute("mask.selectVertices", json!({"vertices": [{"layer": solid, "mask": mask, "index": 0}]})).unwrap();
    let mut rig = AppRig::new(session);
    rig.app.ui.tool = crate::state::Tool::Selection;
    rig.step(vec![]);
    // (The solid's corner is at comp (220, 80).)
    let press = rig.at([270.0, 130.0]);
    rig.step(vec![Event::PointerMoved(press)]);
    rig.button(press, PointerButton::Primary, true);
    rig.step(vec![Event::PointerMoved(press + vec2(30.0, 6.0))]);
    assert_eq!(rig.step(vec![Event::PointerMoved(pos2(1599.0, press.y))]), None);
}
