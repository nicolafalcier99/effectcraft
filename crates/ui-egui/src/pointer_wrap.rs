//! Continuous scrubbing across native monitor edges: number fields and the Composition viewer's
//! move, scale, rotate, anchor, pan and camera drags. At the screen's edge the real pointer
//! reappears on the opposite side while the drag's coordinates stay continuous.

use egui::{Context, Event, Id, PointerButton, Pos2, RawInput, Response, Vec2};
#[cfg(any(not(target_arch = "wasm32"), test))]
use egui::{Rect, pos2, vec2};

#[derive(Clone, Default)]
struct State {
    numeric: Option<(Id, u64)>,
    offset: Vec2,
    pending: Option<(Pos2, Pos2)>,
    /// The offset the drag ended with, for the frame of its last step ([`on_screen`]).
    ended: Vec2,
    /// A number scrub ends its Undo group when it ends; a viewer drag keeps its own merge key.
    closes_undo: bool,
    /// The button the gesture runs on (`None`: the primary one).
    held: Option<PointerButton>,
    #[cfg(any(not(target_arch = "wasm32"), test))]
    disabled: bool,
}

impl State {
    fn button(&self) -> PointerButton {
        self.held.unwrap_or(PointerButton::Primary)
    }

    /// Move an event's position onto the continuous drag line. Rebase first when the OS has
    /// acknowledged a warp: events from before it must not count as another monitor-width move.
    fn shift(&mut self, p: &mut Pos2) {
        if let Some((from, to)) = self.pending
            && p.distance_sq(to) < p.distance_sq(from)
        {
            self.offset += from - to;
            self.pending = None;
        }
        *p += self.offset;
    }
}

/// The temp-data id of the [`State`] that tracks a scrub across monitor edges.
fn state_id() -> Id {
    Id::unique("numeric-pointer-wrap")
}

/// Where the real pointer is after a wrapped drag ended: the next frame starts from there.
fn restore_id() -> Id {
    Id::unique("pointer-wrap-restore")
}

/// The temp-data id of the flag a typed commit sets until the next [`prepare_input`] takes it.
fn typed_commit_id() -> Id {
    Id::unique("numeric-typed-commit")
}

/// End the numeric gesture after a typed value is committed, as releasing a scrub does, so the
/// next edit of the same property is its own undo step.
pub(crate) fn end_typed_gesture(ctx: &Context) {
    ctx.data_mut(|d| d.insert_temp(typed_commit_id(), true));
}

/// The temp-data id of the number field that has the keyboard for a typed value, until it loses it.
fn typing_id() -> Id {
    Id::unique("numeric-typing-field")
}

/// The temp-data id of the flag the typed field sets when it is drawn, until the next
/// [`prepare_input`] takes it.
fn typing_drawn_id() -> Id {
    Id::unique("numeric-typing-drawn")
}

/// Track the typed value of a number field. Losing the focus ends it. A field that is no longer
/// drawn ends it too, even while it keeps the focus: [`prepare_input`] sees that it was not drawn
/// in the pass before.
pub(crate) fn track_typing(response: &Response) {
    let ctx = &response.ctx;
    if response.lost_focus() {
        ctx.data_mut(|d| {
            if d.get_temp::<Id>(typing_id()) == Some(response.id) {
                d.remove::<Id>(typing_id());
            }
        });
        end_typed_gesture(ctx);
    } else if response.has_focus() {
        ctx.data_mut(|d| d.insert_temp(typing_id(), response.id));
    }
    if ctx.data(|d| d.get_temp::<Id>(typing_id())) == Some(response.id) {
        ctx.data_mut(|d| d.insert_temp(typing_drawn_id(), true));
    }
}

fn track_with(response: &Response, button: PointerButton, closes_undo: bool) {
    if response.dragged_by(button) {
        let pass = response.ctx.cumulative_pass_nr();
        response.ctx.data_mut(|d| {
            let state = d.get_temp_mut_or_default::<State>(state_id());
            state.numeric = Some((response.id, pass));
            state.held = Some(button);
            state.closes_undo = closes_undo;
        });
    }
}

/// Opt in only number scrubs, never object, keyframe, panel or scrollbar drags.
pub(crate) fn track(response: &Response) {
    track_with(response, PointerButton::Primary, true);
}

/// Opt in a Composition viewer drag whose result follows the pointer's travel (move, scale,
/// rotate, anchor, pan, camera), not one that ends where the pointer is (a drawn shape, a marquee).
/// The gesture keeps its own Undo merge key. The web app keeps stopping at the edge.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn track_viewer(response: &Response, button: PointerButton) {
    track_with(response, button, false);
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn track_viewer(_response: &Response, _button: PointerButton) {}

/// `line`, points of a tracked drag's continuous line, as they are on the screen now: where the real
/// pointer is, and where its last step would have started on this side of a wrap. A drag that turns
/// something by the pointer's angle round a point takes its angles here: on the continuous line each
/// wrap takes the pointer one screen width further from that point, so the turn got ever slower.
/// Good for the frame that ends the drag too.
pub(crate) fn on_screen<const N: usize>(ctx: &Context, line: [Pos2; N]) -> [Pos2; N] {
    let state = ctx.data(|d| d.get_temp::<State>(state_id())).unwrap_or_default();
    line.map(|p| p - state.offset - state.ended)
}

/// Keep egui's drag coordinates continuous while the visible native pointer wraps.
/// Rebase only when the OS acknowledges a successful warp: queued events from before
/// it must not be interpreted as another monitor-width movement. A coalesced event
/// may include a little real movement beyond the requested destination.
/// The button-up that ends a drag is moved onto the same line, so the drag's last step sees
/// where the drawn result is, not where the wrapped pointer is; the next frame then moves egui's
/// pointer back to the real one (also in a window that lost the focus), so that hovering and the
/// wheel find it there before it next moves.
/// Returns whether a numeric gesture ended, so the app can close its Undo group: a scrub was
/// released, or a typed value was committed while no scrub is running (#4894). `injected`:
/// this frame carries pointer events from the control channel (an agent's `ui.drag`), whose
/// gesture must never move the user's real cursor. It queues its own button-up, so an unfocused
/// window does not release it either.
pub(crate) fn prepare_input(ctx: &Context, raw: &mut RawInput, injected: bool) -> bool {
    let lost_focus = !raw.focused || raw.events.iter().any(|e| matches!(e, Event::WindowFocused(false)));
    let held = ctx.data(|d| d.get_temp::<State>(state_id())).unwrap_or_default().button();
    let (down, last_pos, modifiers) = ctx.input(|i| (i.pointer.button_down(held), i.pointer.latest_pos(), i.modifiers));
    // A typed field that no longer has the focus, or was not drawn in the pass before, has ended
    // its typed value (#4894): a hidden field can keep the focus.
    let typing = ctx.data(|d| d.get_temp::<Id>(typing_id()));
    let typing_focused = typing.is_some_and(|id| ctx.memory(|m| m.has_focus(id)));
    let (ended, wrapped_end) = ctx.data_mut(|d| {
        let restore = d.remove_temp::<Pos2>(restore_id());
        let mut committed = d.remove_temp::<bool>(typed_commit_id()).unwrap_or(false);
        let drawn = d.remove_temp::<bool>(typing_drawn_id()).unwrap_or(false);
        if typing.is_some() && (!typing_focused || !drawn) {
            d.remove::<Id>(typing_id());
            committed = true;
        }
        let state = d.get_temp_mut_or_default::<State>(state_id());
        let (button, was_active, closes_undo) = (state.button(), state.numeric.is_some(), state.closes_undo);
        if lost_focus
            && !injected
            && down
            && was_active
            && let Some(pos) = last_pos
        {
            // The OS may deliver the eventual button-up to another app. Explicitly
            // finish this scrub so focus returning cannot restart it or leave Undo merged.
            // It goes in as a real pointer position and is moved onto the drag line with the
            // other events, after any warp acknowledgement in this frame has been rebased.
            let real = raw
                .events
                .iter()
                .rev()
                .find_map(|e| match e {
                    Event::PointerMoved(p) | Event::PointerButton { pos: p, .. } => Some(*p),
                    _ => None,
                })
                .unwrap_or(pos - state.offset);
            raw.events.push(Event::PointerButton { pos: real, button, pressed: false, modifiers });
        }
        let touch = injected || raw.events.iter().any(|e| matches!(e, Event::Touch { .. }));
        if let Some(p) = restore
            && !touch
            && !raw.events.iter().any(|e| matches!(e, Event::PointerMoved(_) | Event::PointerButton { .. } | Event::PointerGone))
        {
            raw.events.insert(0, Event::PointerMoved(p));
        }
        let mut finished = lost_focus || touch;
        let mut real_pos = None;
        if was_active && !touch {
            let ends = |e: &Event| match e {
                Event::WindowFocused(false) => true,
                Event::PointerButton { button: b, .. } => *b == button,
                _ => false,
            };
            // Mouse capture can report leaving the client area mid-scrub. Keep the
            // drag's previous coordinate until its next captured movement arrives.
            // A frame that ends the drag keeps it: the pointer did leave.
            if !lost_focus && !raw.events.iter().any(ends) {
                raw.events.retain(|e| !matches!(e, Event::PointerGone));
            }
            for event in &mut raw.events {
                match event {
                    Event::WindowFocused(false) => finished = true,
                    // The new gesture starts at the real pointer, even if its press
                    // arrives in the same frame as the old gesture's release.
                    Event::PointerButton { button: b, pressed: true, .. } if *b == button => {
                        real_pos = None;
                        finished = true;
                        break;
                    }
                    Event::PointerGone if finished => real_pos = None,
                    // Events after the button-up in the same frame stay on the line too: the drag's
                    // last step reads the latest of them.
                    Event::PointerMoved(p) => {
                        let at = *p;
                        state.shift(p);
                        if finished && state.offset != Vec2::ZERO {
                            real_pos = Some(at);
                        }
                    }
                    Event::PointerButton { pos, button: b, pressed, .. } => {
                        let at = *pos;
                        state.shift(pos);
                        if !*pressed && *b == button {
                            finished = true;
                        }
                        if finished && state.offset != Vec2::ZERO {
                            real_pos = Some(at);
                        }
                    }
                    _ => {}
                }
            }
        }
        // Another button pressed or released while the gesture's own button stays down (Primary
        // during a middle-button pan) does not end it.
        finished = finished
            || raw.events.iter().any(|e| matches!(e, Event::WindowFocused(false)) || matches!(e, Event::PointerButton { button: b, .. } if *b == button));
        if !finished {
            // A typed commit during a scrub leaves the scrub one step (#4894).
            return (committed && !was_active, false);
        }
        *state = State {
            ended: if real_pos.is_some() { state.offset } else { Vec2::ZERO },
            #[cfg(any(not(target_arch = "wasm32"), test))]
            disabled: touch,
            ..Default::default()
        };
        if let Some(p) = real_pos {
            d.insert_temp(restore_id(), p);
        }
        ((was_active && closes_undo) || committed, real_pos.is_some())
    });
    if wrapped_end {
        // The frame that puts the pointer back comes even when nothing moves.
        ctx.request_repaint();
    }
    ended
}

#[cfg(any(not(target_arch = "wasm32"), test))]
fn wrap_target(p: Pos2, bounds: Rect) -> Option<Pos2> {
    if !p.is_finite() || !bounds.is_finite() || bounds.width() < 32.0 || bounds.height() < 32.0 {
        return None;
    }
    let axis = |v: f32, lo: f32, hi: f32| {
        if v <= lo + 2.0 {
            hi - 8.0
        } else if v >= hi - 2.0 {
            lo + 8.0
        } else {
            v
        }
    };
    let to = pos2(axis(p.x, bounds.min.x, bounds.max.x), axis(p.y, bounds.min.y, bounds.max.y));
    (to != p).then_some(to)
}

#[cfg(any(not(target_arch = "wasm32"), test))]
fn finish_frame(ctx: &Context, bounds: Rect, warp: impl FnOnce(Pos2) -> Option<Pos2>) {
    let state = ctx.data(|d| d.get_temp::<State>(state_id())).unwrap_or_default();
    let active = state.numeric.is_some_and(|(id, pass)| pass == ctx.cumulative_pass_nr() && ctx.is_being_dragged(id));
    let button = state.button();
    let (down, focused, virtual_pos) = ctx.input(|i| (i.pointer.button_down(button), i.focused, i.pointer.latest_pos()));
    if !active || !down || !focused {
        ctx.data_mut(|d| d.remove::<State>(state_id()));
        return;
    }
    if state.disabled || state.pending.is_some() {
        return;
    }
    let Some(from) = virtual_pos.map(|p| p - state.offset) else { return };
    let Some(to) = wrap_target(from, bounds) else { return };
    let destination = warp(to);
    ctx.data_mut(|d| {
        let state = d.get_temp_mut_or_default::<State>(state_id());
        if let Some(to) = destination {
            state.pending = Some((from, to));
        } else {
            // Unsupported backends keep ordinary dragging; do not retry/log every frame.
            state.disabled = true;
        }
    });
    if destination.is_some() {
        ctx.request_repaint();
    }
}

/// A monitor as the window system reports it: its place and size on the desktop, and the scale
/// that brings them to the units the desktop is laid out in. macOS lays it out in points, while
/// winit reports each monitor in that monitor's own pixels and the window in the window's, so
/// there the scale is the monitor's (the window's); elsewhere everything is in pixels and it is 1.
#[cfg(any(not(target_arch = "wasm32"), test))]
#[derive(Clone, Copy)]
struct Screen {
    position: [f64; 2],
    size: [f64; 2],
    scale: f64,
}

/// The monitor a drag that began at `press` (UI points in the window) is on, as a rectangle in
/// the window's UI points: the one of `screens` that holds the press, else `current`. `origin` and
/// `window_scale` are the window's inner position and its scale, as a [`Screen`]'s, and `ppp` is
/// the UI's pixels per point.
#[cfg(any(not(target_arch = "wasm32"), test))]
fn screen_bounds(screens: &[Screen], current: Option<Screen>, origin: [f64; 2], window_scale: f64, press: Pos2, ppp: f32) -> Option<Rect> {
    let usable = |s: f64| if s.is_finite() && s > 0.0 { s } else { 1.0 };
    let window_scale = usable(window_scale);
    let per_point = f64::from(ppp) / window_scale;
    let origin = origin.map(|v| v / window_scale);
    let press = [origin[0] + f64::from(press.x) * per_point, origin[1] + f64::from(press.y) * per_point];
    let on_desktop = |s: &Screen| (s.position.map(|v| v / usable(s.scale)), s.size.map(|v| v / usable(s.scale)));
    let holds = |s: &&Screen| {
        let (p, size) = on_desktop(s);
        (0..2).all(|i| press[i] >= p[i] && press[i] <= p[i] + size[i])
    };
    let (p, size) = on_desktop(screens.iter().find(holds).or(current.as_ref())?);
    Some(Rect::from_min_size(
        pos2(((p[0] - origin[0]) / per_point) as f32, ((p[1] - origin[1]) / per_point) as f32),
        vec2((size[0] / per_point) as f32, (size[1] / per_point) as f32),
    ))
}

/// Native monitor coordinates are physical pixels; egui input uses UI points.
/// Use the monitor containing the original press, including negative desktop origins.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn finish_native(ctx: &Context, frame: &eframe::Frame) {
    let pass = ctx.cumulative_pass_nr();
    // An unfocused window keeps no tracked drag, as in `finish_frame`. Dropped before the returns
    // below: on Wayland the window's position is unknown, so `finish_frame` is never reached.
    if !ctx.input(|i| i.focused) || !ctx.data(|d| d.get_temp::<State>(state_id()).is_some_and(|s| s.numeric.is_some_and(|(_, p)| p == pass))) {
        ctx.data_mut(|d| d.remove::<State>(state_id()));
        return;
    }
    let Some(window) = frame.winit_window() else { return };
    let Ok(origin) = window.inner_position() else { return };
    let ppp = ctx.pixels_per_point();
    if !ppp.is_finite() || ppp <= 0.0 {
        return;
    }
    let Some(press) = ctx.input(|i| i.pointer.press_origin()) else { return };
    let unit = |scale: f64| if cfg!(target_os = "macos") { scale } else { 1.0 };
    let current = window.current_monitor();
    let has_current = current.is_some();
    let mut screens: Vec<Screen> = window
        .available_monitors()
        .chain(current)
        .map(|m| {
            let (p, size) = (m.position(), m.size());
            Screen { position: [f64::from(p.x), f64::from(p.y)], size: [f64::from(size.width), f64::from(size.height)], scale: unit(m.scale_factor()) }
        })
        .collect();
    // (the current monitor was chained last)
    let current = if has_current { screens.pop() } else { None };
    let at = [f64::from(origin.x), f64::from(origin.y)];
    let Some(bounds) = screen_bounds(&screens, current, at, unit(window.scale_factor()), press, ppp) else { return };
    finish_frame(ctx, bounds, |to| {
        // Reuse winit's physical position type obtained above, now client-relative.
        let mut target = origin;
        target.x = (to.x * ppp).round() as i32;
        target.y = (to.y * ppp).round() as i32;
        // macOS holds back the mouse's own events for a while after a program moves the cursor
        // (0.25 s by default, often longer): the drag froze after each wrap, and a hand that
        // stopped and let go there lost the gesture (a trace showed 100 to 800 ms with no
        // pointer event after each warp). As SDL does, no suppression for this move, then the
        // default back.
        #[cfg(target_os = "macos")]
        #[allow(deprecated)] // Apple's replacement covers posted events, not cursor warps.
        let _ = objc2_core_graphics::CGSetLocalEventsSuppressionInterval(0.0);
        let moved = window.set_cursor_position(target);
        #[cfg(target_os = "macos")]
        #[allow(deprecated)]
        let _ = objc2_core_graphics::CGSetLocalEventsSuppressionInterval(0.25);
        match moved {
            // Remember the actual device pixel to avoid fractional-DPI drift on every wrap.
            Ok(()) => Some(pos2(target.x as f32 / ppp, target.y as f32 / ppp)),
            Err(e) => {
                static WARNED: std::sync::Once = std::sync::Once::new();
                WARNED.call_once(|| log::warn!("cursor wrap is unavailable: {e}"));
                None
            }
        }
    });
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod screen_tests {
    use super::*;

    /// A Retina screen (scale 2) with a scale 1 screen to its right, as macOS reports them: each
    /// in its own pixels. A drag in a window on either one is bounded by that screen. Compared as
    /// reported, the Retina screen's rectangle reaches far over its neighbour and takes its drags.
    #[test]
    fn a_drag_is_bounded_by_the_screen_it_is_on_when_the_scales_differ() {
        let retina = Screen { position: [0.0, 0.0], size: [3024.0, 1964.0], scale: 2.0 };
        let plain = Screen { position: [1512.0, 0.0], size: [1920.0, 1080.0], scale: 1.0 };
        let press = pos2(50.0, 50.0);
        let on_plain = screen_bounds(&[retina, plain], None, [1600.0, 100.0], 1.0, press, 1.0).unwrap();
        assert_eq!(on_plain, Rect::from_min_size(pos2(-88.0, -100.0), vec2(1920.0, 1080.0)));
        // A window at (100, 100) points on the Retina screen: its own pixels are twice that.
        let on_retina = screen_bounds(&[plain, retina], None, [200.0, 200.0], 2.0, press, 2.0).unwrap();
        assert_eq!(on_retina, Rect::from_min_size(pos2(-100.0, -100.0), vec2(1512.0, 982.0)));
    }
}
