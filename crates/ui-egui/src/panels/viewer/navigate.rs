//! Navigating a 3D view with held keys and mouse buttons: the "After Effects + Blender keys"
//! choice of Settings ▸ 3D ▸ Navigation (DESIGN §6). In the active pane (a press makes the pane
//! under the pointer active first, `multiview`) Option + drag on empty space orbits the pane's
//! view, Space + drag and the middle button pan it, Z held before the press + drag and Alt +
//! right-drag dolly it, and Shift keeps an orbit or a pan on one direction. The mouse wheel and a
//! pinch dolly the view of the pane under the pointer, a two-finger trackpad swipe orbits it and
//! Shift + swipe pans it, in every pane ([`scroll_nav`]). The commands carry
//! `navigate: true`, so the camera layer never moves: an orbit of the Active Camera view makes the
//! pane's Custom view, and a pan or dolly there slides or magnifies the picture as today. A locked
//! view (§8), a 2D comp and the "EffectCraft" choice keep today's viewer, except that Option +
//! right-drag, the dolly gesture, starts nothing on a locked view. The toolbar's camera tools
//! keep moving the camera layer on the Active Camera view, as in After Effects, but not on a locked
//! view.

use effectcraft_engine::project::{Comp, ItemId};
use effectcraft_engine::render::three_d::{View3D, Views3D};
use egui::{Pos2, Vec2, vec2};
use serde_json::json;

use super::{EffectcraftApp, Gesture, Tool, ViewerMap, Vw, drag_merge_key, multiview};

/// The status a camera tool dragged in a locked view shows.
pub(crate) const LOCKED_MSG: &str = "This view is locked";
/// The status navigation shows when it would write over the pane's Custom view and that is locked.
pub(crate) const CUSTOM_LOCKED_MSG: &str = "This pane's Custom view is locked";

/// How far (points) a navigation drag with Shift held moves before it picks its one direction.
const SHIFT_DECIDE: f32 = 4.0;

/// The After Effects + Blender keys are on for `comp`: Settings ▸ 3D ▸ Navigation says so and the
/// comp has 3D layers (a 2D comp keeps today's viewer whatever the setting).
pub(crate) fn scheme_on(app: &EffectcraftApp, comp: &Comp) -> bool {
    app.session.prefs.three_d.navigation == "aeBlender" && comp.has_3d()
}

/// The view at layout position `pos` of comp `cid` that held keys and mouse buttons navigate.
/// `None` means "behave exactly as today": the scheme is off, the comp is 2D or the view is locked.
pub(crate) fn nav_view(app: &EffectcraftApp, cid: ItemId, pos: usize) -> Option<View3D> {
    if !scheme_on(app, app.session.project.comp(cid)?) {
        return None;
    }
    let v = view_at(app, cid, pos);
    (!app.session.state.views3d.get(&cid).is_some_and(|vs| vs.is_locked(v))).then_some(v)
}

/// The view shown at layout position `pos` of comp `cid`.
fn view_at(app: &EffectcraftApp, cid: ItemId, pos: usize) -> View3D {
    app.session.state.views3d.get(&cid).map_or_else(|| Views3D::default().view_at(pos), |vs| vs.view_at(pos))
}

/// Whether a step at `pos` of comp `cid` would create or replace that pane's Custom view while
/// it is locked: navigation (`navigate`) of the Active Camera view starts it from the camera, and
/// an orbit (`orbit`) of a fixed or flat view starts it from that view
/// ([`effectcraft_engine::Session::orbit_replaces_view`]; the engine does not ask the lock).
/// A pan or dolly of the Active Camera view moves the picture and is not asked here.
fn custom_view_locked(app: &EffectcraftApp, cid: ItemId, pos: usize, orbit: bool, navigate: bool) -> bool {
    let v = view_at(app, cid, pos);
    let writes = (navigate && v == View3D::ActiveCamera) || (orbit && app.session.orbit_replaces_view(cid, v));
    writes && app.session.state.views3d.get(&cid).is_some_and(|vs| vs.is_locked(View3D::Scratch(pos as u8)))
}

fn z_press_id() -> egui::Id {
    egui::Id::unique("viewer-nav-z-at-press")
}

/// Z is down as a key of its own: outside a text field and without Cmd or Ctrl (Cmd+Z is Undo,
/// not the Zoom tool's key).
fn z_key_down(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.key_down(egui::Key::Z) && !i.modifiers.command && !i.modifiers.ctrl) && !crate::framework::widget_has_keyboard(ctx)
}

/// On the frame a pointer button goes down, remember whether Z is held ([`z_key_down`]): only Z
/// held before the press makes a drag dolly (Z pressed once a layer drag is under way is an axis
/// key, DESIGN §7).
pub(super) fn note_press(ui: &egui::Ui) {
    if ui.input(|i| i.pointer.any_pressed()) {
        let z = z_key_down(ui.ctx());
        ui.data_mut(|d| d.insert_temp(z_press_id(), z));
    }
}

/// Z picks the Zoom tool on its release (a tap), so that held it can dolly the view: the scheme
/// is on for the active comp and no on-canvas text is being edited (`menus::shortcuts`).
pub(crate) fn z_taps(app: &EffectcraftApp) -> bool {
    app.session.state.text_edit.is_none() && app.session.active_comp().is_some_and(|c| scheme_on(app, c))
}

/// Z was held as the button of the drag starting now went down, while [`z_taps`]: the drag is the
/// Zoom tool's, held. It dollies the view, or on a locked view does nothing, as a Zoom tool drag
/// does.
pub(super) fn z_held(app: &EffectcraftApp, ctx: &egui::Context) -> bool {
    z_taps(app) && ctx.data(|d| d.get_temp::<bool>(z_press_id())).unwrap_or(false)
}

/// The tool a click or double-click ending now acts with: the Zoom tool when Z was held as its
/// button went down ([`z_held`]), else the selected tool.
pub(super) fn tool_for_click(app: &EffectcraftApp, ctx: &egui::Context) -> Tool {
    if z_held(app, ctx) { Tool::Zoom } else { app.ui.tool }
}

/// Z is down now ([`z_key_down`]) while [`z_taps`]: it is the Zoom tool held, so a press is the
/// Zoom tool's, as when Z picked the tool going down.
fn zoom_key_held(app: &EffectcraftApp, ctx: &egui::Context) -> bool {
    z_taps(app) && z_key_down(ctx)
}

/// The tool a press acts with now: the Zoom tool while Z is held as it ([`zoom_key_held`]), else
/// the selected tool.
pub(crate) fn tool_for_press(app: &EffectcraftApp, ctx: &egui::Context) -> Tool {
    if zoom_key_held(app, ctx) { Tool::Zoom } else { app.ui.tool }
}

/// The tool a panel's press, drag and click act with: while a pointer button is down, and in the
/// frame it comes up, the tool as the button went down ([`note_press`], [`tool_for_click`]), so
/// that Z coming up or going down in the middle of a drag doesn't change the drag's tool (Z used
/// to pick the Zoom tool going down, which then stayed selected). With no button down, the tool a
/// press would act with now ([`tool_for_press`]), for the cursor.
pub(crate) fn tool_for_gesture(app: &EffectcraftApp, ui: &egui::Ui) -> Tool {
    note_press(ui);
    if ui.input(|i| i.pointer.any_down() || i.pointer.any_released()) { tool_for_click(app, ui.ctx()) } else { tool_for_press(app, ui.ctx()) }
}

/// Spacebar (the Hand tool) or Z ([`zoom_key_held`], the Zoom tool) is held: a press is
/// navigation's, so the press-time tool actions (the Pen's vertex, the Type tool's text) and the
/// overlays that take presses (track points, eyedroppers) step aside for it. Asked before the press
/// too: egui gives a press to what took presses on the pass before.
pub(crate) fn nav_key_held(app: &EffectcraftApp, ctx: &egui::Context) -> bool {
    crate::panels::space_hand(ctx) || zoom_key_held(app, ctx)
}

/// F with the pointer over a pane of the active comp's viewer frames the selected layers (all of
/// them with none selected) in that pane's view: the Active Camera view turns into the pane's
/// Custom view and the camera layer stays put; a locked view says so. False when F is not ours
/// (the scheme is off, the comp is 2D, text is edited or the pointer is over no pane): it then
/// does what it did before.
pub(crate) fn frame_under_pointer(app: &mut EffectcraftApp, ctx: &egui::Context) -> bool {
    let Some(cid) = app.session.active_comp_id() else { return false };
    if !z_taps(app) {
        return false;
    }
    // (The pointer of the window the viewer is in: the key may come from the main window's input.)
    let hover = ctx.input_for(multiview::viewport(ctx), |i| i.pointer.hover_pos());
    let Some(pos) = hover.and_then(|p| multiview::pane_of(ctx, cid, p)) else { return false };
    if nav_view(app, cid, pos).is_none() {
        app.ui.status = crate::i18n::tr(LOCKED_MSG).to_string();
        return true;
    }
    // (Framing the Active Camera view writes the pane's Custom view.)
    if custom_view_locked(app, cid, pos, false, true) {
        app.ui.status = crate::i18n::tr(CUSTOM_LOCKED_MSG).to_string();
        return true;
    }
    let id = if app.session.state.selected_layers.is_empty() { "view.lookAtAll" } else { "view.lookAtSelected" };
    if let Err(e) = app.session.execute(id, json!({"position": pos, "navigate": true})) {
        app.ui.status = e.to_string();
    }
    true
}

fn camera_drag(tool: Tool, position: usize, navigate: bool, cursor: [f64; 2]) -> Gesture {
    Gesture::Camera { tool, cursor, pivot: None, position, shift_axis: None, total: Vec2::ZERO, navigate }
}

/// The variant of `base`'s camera tool (Orbit, Pan or Dolly) picked in its toolbar slot's fly-out:
/// held-key navigation turns, pans and dollies the way that tool does (about the cursor, the scene
/// or the point of interest).
fn variant(app: &EffectcraftApp, base: Tool) -> Tool {
    Tool::SLOTS
        .iter()
        .position(|slot| slot.contains(&base))
        .and_then(|si| app.ui.slot_tools.get(si).copied())
        .filter(|t| t.camera_group() == base.camera_group())
        .unwrap_or(base)
}

/// The navigation a drag starting now in the pane at `pos` asks for before the tool's own gesture,
/// wherever the press lands and with any tool: Space pans, Z held since the press (`z`) and Alt +
/// right-drag dolly. `None` leaves the drag to the tool, as today; so does Space on the Active
/// Camera view, whose picture the Hand tool slides.
pub(super) fn held_drag(app: &EffectcraftApp, ui: &egui::Ui, cid: ItemId, pos: usize, space: bool, z: bool, cursor: [f64; 2]) -> Option<Gesture> {
    let alt_right = ui.input(|i| i.modifiers.alt && i.pointer.secondary_down());
    let tool = if space {
        Tool::PanCamera
    } else if z || alt_right {
        Tool::Dolly
    } else {
        return None;
    };
    let view = nav_view(app, cid, pos)?;
    (tool != Tool::PanCamera || view != View3D::ActiveCamera).then(|| camera_drag(variant(app, tool), pos, true, cursor))
}

/// Option + right-drag (`resp`'s drag starting now) in the pane at `pos` with the After Effects +
/// Blender keys is the dolly gesture wherever it starts, so on a locked view ([`held_drag`] gave
/// nothing) it starts no tool drag either (one would copy the layer under the pointer) and says the
/// view is locked, once. True when the drag is such a gesture on a locked view.
pub(super) fn locked_dolly(app: &mut EffectcraftApp, ui: &egui::Ui, cid: ItemId, pos: usize, resp: &egui::Response) -> bool {
    let alt_right = resp.drag_started_by(egui::PointerButton::Secondary) && ui.input(|i| i.modifiers.alt);
    if !alt_right || !app.session.project.comp(cid).is_some_and(|c| scheme_on(app, c)) || nav_view(app, cid, pos).is_some() {
        return false;
    }
    app.ui.status = crate::i18n::tr(LOCKED_MSG).to_string();
    true
}

/// Option + drag with the Selection tool on empty space (the press hit no layer, gizmo arrow,
/// ring or scale handle, box handle, path point, guide, keyframe or track point: the caller tried
/// those first) orbits the view of the pane at `pos`. The Active Camera view turns into the
/// pane's Custom view.
pub(super) fn empty_drag(app: &EffectcraftApp, cid: ItemId, pos: usize, mods: egui::Modifiers, cursor: [f64; 2]) -> Option<Gesture> {
    (mods.alt && nav_view(app, cid, pos).is_some()).then(|| camera_drag(variant(app, Tool::Orbit), pos, true, cursor))
}

/// The toolbar's Orbit, Pan or Dolly Camera tool dragged in the pane at `pos`: it moves the view,
/// or the camera layer on the Active Camera view (After Effects). On a locked view it starts
/// nothing and says so, once per press, whatever the navigation setting (DESIGN §8).
/// `cursor` is the press in comp pixels: the cursor variants work about the point under it.
pub(super) fn camera_tool(app: &mut EffectcraftApp, cid: ItemId, pos: usize, tool: Tool, cursor: [f64; 2]) -> Option<Gesture> {
    if app.session.state.views3d.get(&cid).is_some_and(|vs| vs.is_locked(vs.view_at(pos))) {
        app.ui.status = crate::i18n::tr(LOCKED_MSG).to_string();
        return None;
    }
    Some(camera_drag(tool, pos, false, cursor))
}

/// One frame of a `Gesture::Camera` drag: `d` is the pointer's movement this frame. A failed
/// command ends the gesture with its message, so the status is not set again every frame; so
/// does a lock set on the drag's view since it began.
pub(super) fn drag(app: &mut EffectcraftApp, ui: &egui::Ui, v: &Vw<'_>, g: Gesture, d: Vec2, merge: &str) {
    let Gesture::Camera { tool, cursor, pivot, position, shift_axis, total, navigate } = g else { return };
    // A view locked while the drag is under way (`view.lock` from a script: the camera commands
    // do not read the lock) ends the drag, as a locked view starts none: the view stays where the
    // lock found it and the status line says why, once.
    if locked_at(app, v.cid, position) {
        app.ui.status = crate::i18n::tr(LOCKED_MSG).to_string();
        ui.data_mut(|m| m.remove::<Gesture>(v.gid));
        return;
    }
    // Shift keeps an orbit or a pan on one direction; a dolly has only one.
    let group = tool.camera_group();
    let (d, shift_axis, total) = if navigate && group != Some(2) { one_direction(d, v.mods.shift, shift_axis, total) } else { (d, shift_axis, total) };
    let through_camera = navigate && group != Some(0) && view_at(app, v.cid, position) == View3D::ActiveCamera;
    let done = if through_camera {
        picture(app, ui, &v.map, tool, d);
        Ok(None)
    } else if custom_view_locked(app, v.cid, position, group == Some(0), navigate) {
        app.ui.status = crate::i18n::tr(CUSTOM_LOCKED_MSG).to_string();
        ui.data_mut(|m| m.remove::<Gesture>(v.gid));
        return;
    } else {
        send(app, Step { tool, pos: position, navigate, cursor, pivot }, d, v.zoom, merge)
    };
    match done {
        Ok(found) => {
            // The first step's point is kept for the rest of the drag.
            let pivot = pivot.or(found);
            ui.data_mut(|m| m.insert_temp(v.gid, Gesture::Camera { tool, cursor, pivot, position, shift_axis, total, navigate }));
        }
        Err(e) => {
            app.ui.status = e;
            ui.data_mut(|m| m.remove::<Gesture>(v.gid));
        }
    }
}

/// A middle-drag (with Alt or not) in the active pane of comp `cid`, shown through `map`, pans its
/// view; `d` is this frame's movement. False when it is today's picture pan instead: the scheme is
/// off, the comp is 2D, the view is locked, or it is the Active Camera view, whose picture slides.
pub(super) fn middle_drag(app: &mut EffectcraftApp, ui: &egui::Ui, cid: ItemId, map: &ViewerMap, d: Vec2) -> bool {
    let pos = multiview::active_pos(app, cid);
    if nav_view(app, cid, pos).is_none_or(|view| view == View3D::ActiveCamera) {
        return false;
    }
    // Shift's direction, kept from the press on.
    let id = egui::Id::unique("viewer-nav-middle");
    let pressed = ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Middle));
    let (axis, total, pivot) =
        if pressed { (None, Vec2::ZERO, None) } else { ui.data(|m| m.get_temp::<(Option<bool>, Vec2, Option<[f64; 3]>)>(id)).unwrap_or_default() };
    let (d, axis, total) = one_direction(d, ui.input(|i| i.modifiers.shift), axis, total);
    let cursor = ui.input(|i| i.pointer.press_origin()).map_or(comp_centre(map), |at| map.to_comp(at));
    match send(app, Step { tool: variant(app, Tool::PanCamera), pos, navigate: true, cursor, pivot }, d, map.zoom, &drag_merge_key(ui)) {
        Ok(found) => {
            ui.data_mut(|m| m.insert_temp(id, (axis, total, pivot.or(found))));
        }
        Err(e) => {
            app.ui.status = e;
        }
    }
    true
}

/// The middle of the comp `map` shows, in comp pixels.
fn comp_centre(map: &ViewerMap) -> [f64; 2] {
    [map.comp[0] as f64 / 2.0, map.comp[1] as f64 / 2.0]
}

/// The view at layout position `pos` of comp `cid` is locked.
fn locked_at(app: &EffectcraftApp, cid: ItemId, pos: usize) -> bool {
    app.session.state.views3d.get(&cid).is_some_and(|vs| vs.is_locked(vs.view_at(pos)))
}

/// The middle button, or the right one pressed with Alt, held on an overlay that lies over the
/// active pane and so gets its presses (the track points, the Cryptomatte picker): it pans or
/// dollies that pane's view as on the bare viewer ([`middle_drag`], [`held_drag`]). False leaves
/// the drag to the overlay: its own picture pan for the middle button, or neither button is held
/// on it. A lock set on the view once such a drag is under way stops it, as it stops [`drag`].
pub(crate) fn overlay_drag(app: &mut EffectcraftApp, ui: &egui::Ui, resp: &egui::Response, cid: ItemId, map: &ViewerMap) -> bool {
    use egui::PointerButton::{Middle, Secondary};
    if !resp.is_pointer_button_down_on() {
        return false;
    }
    let (middle, right, alt) = ui.input(|i| (i.pointer.middle_down(), i.pointer.secondary_down(), i.modifiers.alt));
    let (middle_pressed, right_pressed) = ui.input(|i| (i.pointer.button_pressed(Middle), i.pointer.button_pressed(Secondary)));
    // Movement from before the press (in its frame) is not part of the drag.
    let d = if middle_pressed || right_pressed { Vec2::ZERO } else { ui.input(|i| i.pointer.delta()) };
    let pos = multiview::active_pos(app, cid);
    if middle {
        // (A pan goes on past the screen's edge, as on the bare viewer.)
        crate::pointer_wrap::track_viewer(resp, Middle);
        // Whether the press began a pan of the view, kept from the press on.
        let id = egui::Id::unique("viewer-nav-overlay-pan");
        let panned = middle_drag(app, ui, cid, map, d);
        if middle_pressed {
            ui.data_mut(|m| m.insert_temp(id, panned));
        }
        if panned || !ui.data(|m| m.get_temp::<bool>(id)).unwrap_or(false) {
            return panned;
        }
        // The drag was the view's and no longer is: it stops, and never turns into a picture pan.
        if locked_at(app, cid, pos) {
            app.ui.status = crate::i18n::tr(LOCKED_MSG).to_string();
        }
        return true;
    }
    // Whether the right button went down with Alt in a 3D view, and the dolly's point, kept
    // from the press on. A locked view's press counts too: the drag says so below and does
    // nothing, rather than becoming the overlay's marquee.
    let id = egui::Id::unique("viewer-nav-overlay-dolly");
    if right_pressed {
        let dolly = alt && app.session.project.comp(cid).is_some_and(|c| scheme_on(app, c));
        ui.data_mut(|m| m.insert_temp(id, (dolly, None::<[f64; 3]>)));
    }
    let Some((true, pivot)) = ui.data(|m| m.get_temp::<(bool, Option<[f64; 3]>)>(id)).filter(|_| right) else { return false };
    if locked_at(app, cid, pos) {
        app.ui.status = crate::i18n::tr(LOCKED_MSG).to_string();
        return true;
    }
    crate::pointer_wrap::track_viewer(resp, Secondary);
    let tool = variant(app, Tool::Dolly);
    if view_at(app, cid, pos) == View3D::ActiveCamera {
        picture(app, ui, map, tool, d);
        return true;
    }
    let cursor = ui.input(|i| i.pointer.press_origin()).map_or(comp_centre(map), |at| map.to_comp(at));
    match send(app, Step { tool, pos, navigate: true, cursor, pivot }, d, map.zoom, &drag_merge_key(ui)) {
        Ok(found) => {
            ui.data_mut(|m| m.insert_temp(id, (true, pivot.or(found))));
        }
        Err(e) => app.ui.status = e,
    }
    true
}

/// A handle drawn over the viewer of comp `cid` that drags a value. While a navigation key is held
/// it only senses hover, so the press is the viewer's; the middle button and Alt + right-drag on it
/// move the view (or the picture) as on the bare viewer. The caller acts on the primary button only.
pub(crate) fn handle_drag(app: &mut EffectcraftApp, ui: &egui::Ui, rect: egui::Rect, id: egui::Id, cid: ItemId, map: &ViewerMap) -> egui::Response {
    let sense = if nav_key_held(app, ui.ctx()) { egui::Sense::hover() } else { egui::Sense::drag() };
    let resp = ui.interact(rect, id, sense);
    if !overlay_drag(app, ui, &resp, cid, map) && resp.dragged_by(egui::PointerButton::Middle) {
        let d = ui.input(|i| if i.pointer.button_pressed(egui::PointerButton::Middle) { Vec2::ZERO } else { i.pointer.delta() });
        if d.x.is_finite() && d.y.is_finite() {
            app.ui.viewer.pan = [app.ui.viewer.pan[0] + d.x, app.ui.viewer.pan[1] + d.y];
        }
    }
    resp
}

/// What one navigation step moves: the view at layout position `pos`, the way camera tool `tool`
/// does; `navigate` never edits the camera layer. `cursor` is where the drag began (comp pixels)
/// and `pivot` the point an earlier step of the drag found.
#[derive(Clone, Copy)]
struct Step {
    tool: Tool,
    pos: usize,
    navigate: bool,
    cursor: [f64; 2],
    pivot: Option<[f64; 3]>,
}

/// Move the view at layout position `pos` (the camera layer, for a toolbar tool on the Active
/// Camera view) by the pointer movement `d`, the way camera tool `tool` does, with today's factors:
/// an orbit turns 0.4° per point, a pan and a dolly follow the picture's magnification `zoom`.
/// The point this step worked about comes back, so the drag can keep it.
fn send(app: &mut EffectcraftApp, step: Step, d: Vec2, zoom: f32, merge: &str) -> Result<Option<[f64; 3]>, String> {
    let Step { tool, pos, navigate, cursor, pivot } = step;
    if d == Vec2::ZERO || !d.x.is_finite() || !d.y.is_finite() {
        return Ok(None);
    }
    let Some((id, mode)) = tool.camera_command() else { return Ok(None) };
    let (dx, dy) = ((d.x / zoom) as f64, (d.y / zoom) as f64);
    let mut params = match id {
        "camera.orbit" => json!({"yaw": -d.x as f64 * 0.4, "pitch": d.y as f64 * 0.4}),
        "camera.pan" => json!({"dx": dx, "dy": dy}),
        _ => json!({"amount": -dy * 2.0}),
    };
    params["mode"] = json!(mode);
    params["cursor"] = json!(cursor);
    if let Some(pv) = pivot {
        params["point"] = json!(pv);
    }
    params["position"] = json!(pos);
    params["navigate"] = json!(navigate);
    params["merge"] = json!(merge);
    let r = app.session.execute(id, params).map_err(|e| e.to_string())?;
    Ok(r["pivot"].as_array().and_then(|a| Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?, a.get(2)?.as_f64()?])))
}

/// A pan or dolly of the Active Camera view slides or magnifies the picture, today's picture pan
/// and zoom (DESIGN §6): the view stays through the camera and the camera layer stays put. A dolly
/// magnifies about where the drag began, by the mouse wheel's factor (dragging up enlarges).
fn picture(app: &mut EffectcraftApp, ui: &egui::Ui, map: &ViewerMap, tool: Tool, d: Vec2) {
    if !d.x.is_finite() || !d.y.is_finite() {
        return;
    }
    let viewer = &mut app.ui.viewer;
    if tool.camera_group() == Some(1) {
        viewer.pan = [viewer.pan[0] + d.x, viewer.pan[1] + d.y];
        return;
    }
    let Some(at) = ui.input(|i| i.pointer.press_origin()).filter(|_| d.y != 0.0) else { return };
    let nz = (map.zoom * (-d.y / 300.0).exp()).clamp(0.01, 32.0);
    zoom_about(viewer, at, map.to_comp(at), nz, vec2(map.comp[0], map.comp[1]), map.area.center());
}

/// Magnify the picture to `nz` keeping the comp point `comp_at` under the screen point `at`:
/// `size` is the comp's size in pixels and `centre` the middle of the area it is framed in.
pub(super) fn zoom_about(viewer: &mut crate::state::ViewerState, at: Pos2, comp_at: [f64; 2], nz: f32, size: Vec2, centre: Pos2) {
    let origin = at - vec2(comp_at[0] as f32 * nz, comp_at[1] as f32 * nz);
    let pan = origin + size * nz / 2.0 - centre;
    viewer.zoom = Some(nz);
    viewer.pan = [pan.x, pan.y];
}

/// The wheel, a pinch or a trackpad swipe over the pane at layout position `pos` moves that pane's
/// view (DESIGN §6): the mouse wheel and a pinch dolly (the eye-to-point-of-interest distance
/// scales by `1 / scroll.zoom`; an orthographic view scales by `scroll.zoom`), a two-finger swipe
/// orbits with the drag's factors, flat views included, and Shift + swipe pans (`mag` is the
/// picture's magnification in that pane, as for a drag). On the Active Camera view a swipe orbits
/// into the pane's Custom view while the wheel, a pinch and Shift + swipe are left to the picture
/// (false). Momentum after the fingers lift moves nothing, whether it would orbit, pan or (with
/// Alt, Cmd or Ctrl held) dolly, nor on the Active Camera view the picture. Returns whether the scroll's pan and whether its zoom are used;
/// one that is not is left to today's picture pan or zoom (on the Active Camera view a pinch still
/// magnifies the picture in a frame whose pan, a swipe's tail, is used up), or to nothing in a
/// pane that is not active.
pub(crate) fn scroll_nav(app: &mut EffectcraftApp, cid: ItemId, pos: usize, scroll: &crate::panels::ViewerScroll, mag: f32) -> (bool, bool) {
    let Some(view) = nav_view(app, cid, pos) else { return (false, false) };
    let on_camera = view == View3D::ActiveCamera;
    let zooming = scroll.zoom.is_finite() && (scroll.zoom - 1.0).abs() > 3e-4;
    let pan = swipe_pan(scroll);
    let finite = |v: Vec2| v.x.is_finite() && v.y.is_finite() && v != Vec2::ZERO;
    let moving = finite(scroll.pan) || finite(pan);
    let swipe = scroll.trackpad && !scroll.shift;
    let (mut used, mut zoom_used) = (false, false);
    let mut sent: Vec<(&str, serde_json::Value)> = vec![];
    if moving {
        if scroll.momentum {
            // The swipe's tail is not a new swipe, nor a new pan: on the Active Camera view a
            // Shift + swipe's tail slides the picture no further either.
            used = true;
        } else if swipe && custom_view_locked(app, cid, pos, true, true) {
            used = true;
            app.ui.status = crate::i18n::tr(CUSTOM_LOCKED_MSG).to_string();
        } else if swipe {
            used = true;
            let d = scroll.pan;
            sent.push(("camera.orbit", json!({"yaw": -d.x as f64 * 0.4, "pitch": d.y as f64 * 0.4})));
        } else if !on_camera {
            // A wheel's sideways scroll is not a pan.
            used = true;
            if scroll.trackpad && finite(pan) {
                let mag = if mag.is_finite() && mag > 0.0 { mag } else { 1.0 };
                sent.push(("camera.pan", json!({"dx": (pan.x / mag) as f64, "dy": (pan.y / mag) as f64})));
            }
        }
    }
    // A swipe's tail that zooms (Alt, Cmd or Ctrl still held) is no new gesture either: it is
    // used up and dollies nothing, nor magnifies the Active Camera view's picture. A pinch is
    // never a tail.
    let tail = scroll.momentum && !scroll.pinch;
    if zooming && tail {
        zoom_used = true;
    } else if zooming && !on_camera {
        zoom_used = true;
        let comp = app.session.project.comp(cid);
        let (w, h) = comp.map_or((640.0, 360.0), |c| (c.width as f64, c.height as f64));
        let cam = app.session.state.views3d.get(&cid).cloned().unwrap_or_default().cam(view, w, h);
        let z = scroll.zoom as f64;
        let amount = if cam.ortho {
            500.0 * z.ln()
        } else {
            let dist = (0..3).map(|i| (cam.eye[i] - cam.poi[i]).powi(2)).sum::<f64>().sqrt();
            dist * (1.0 - 1.0 / z)
        };
        sent.push(("camera.dolly", json!({"amount": amount})));
    }
    for (command, mut params) in sent {
        params["position"] = json!(pos);
        params["navigate"] = json!(true);
        if let Err(e) = app.session.execute(command, params) {
            app.ui.status = e.to_string();
        }
    }
    (used, zoom_used)
}

/// The pan of a two-finger swipe: the fingers' own movement with Shift held, which egui's smoothed
/// scroll turns sideways.
pub(super) fn swipe_pan(scroll: &crate::panels::ViewerScroll) -> Vec2 {
    if scroll.trackpad && scroll.shift && !scroll.momentum { scroll.raw } else { scroll.pan }
}

/// This frame's movement `d` of a navigation drag with Shift (`shift`) kept on one direction:
/// the one the drag has moved along most once it has moved [`SHIFT_DECIDE`] points with Shift held
/// (`axis`: `Some(true)` = horizontal; `total` = the movement since Shift went down). Until then it
/// holds still, and then catches up along that direction. Releasing Shift frees the drag again.
fn one_direction(d: Vec2, shift: bool, axis: Option<bool>, total: Vec2) -> (Vec2, Option<bool>, Vec2) {
    let along = |v: Vec2, horizontal: bool| if horizontal { vec2(v.x, 0.0) } else { vec2(0.0, v.y) };
    if !shift {
        return (d, None, Vec2::ZERO);
    }
    let total = total + d;
    match axis {
        Some(horizontal) => (along(d, horizontal), axis, total),
        None if total.length() >= SHIFT_DECIDE => {
            let horizontal = total.x.abs() >= total.y.abs();
            (along(total, horizontal), Some(horizontal), total)
        }
        None => (Vec2::ZERO, None, total),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shift_picks_a_direction_after_four_points_and_catches_up() {
        let (d, axis, total) = one_direction(vec2(2.0, 1.0), true, None, Vec2::ZERO);
        assert_eq!((d, axis), (Vec2::ZERO, None), "undecided: holds still");
        let (d, axis, total) = one_direction(vec2(2.0, 1.0), true, axis, total);
        assert_eq!((d, axis, total), (vec2(4.0, 0.0), Some(true), vec2(4.0, 2.0)), "decided horizontal, with the held-back movement");
        let (d, axis, _) = one_direction(vec2(1.0, 5.0), true, axis, total);
        assert_eq!((d, axis), (vec2(1.0, 0.0), Some(true)), "stays horizontal");
        assert_eq!(one_direction(vec2(1.0, 5.0), false, axis, total), (vec2(1.0, 5.0), None, Vec2::ZERO), "released: free again");
        assert_eq!(one_direction(vec2(0.0, -4.0), true, None, Vec2::ZERO).0, vec2(0.0, -4.0), "vertical");
    }
}
