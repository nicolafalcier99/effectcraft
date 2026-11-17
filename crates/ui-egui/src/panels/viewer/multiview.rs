//! The panes of View ▸ Switch View Layout, as in After Effects: in a comp with 3D layers every pane
//! of a 2- or 4-view layout takes the press (in a 2D comp only the active pane does, as before).
//! The viewer's pipeline runs once, in the active pane, through that pane's view; the other panes
//! are drawn by `aux_views`. A press in an inactive pane makes it the
//! active pane before the pipeline runs ([`pre_activate`]), and the pipeline then takes the same
//! press there: egui gives a press to the widget id that was under the pointer in the previous
//! pass, and each layout position has its own id ([`input_id`]), held by the inactive pane's
//! sensor and, once the pane is active, by the pipeline over the same rectangle. Each position
//! keeps its own picture framing ([`sync_framing`]).

use effectcraft_engine::geom::vec3;
use effectcraft_engine::project::{ItemId, Layer};
use effectcraft_engine::render::EvalCtx;
use effectcraft_engine::render::three_d::{CameraState, View3D, Views3D};
use egui::{Color32, Pos2, Rect, Stroke, StrokeKind, pos2, vec2};
use serde_json::json;

use super::{VIEW_CAM, ViewerMap, axis_drag, cam_state, gv2, layer_outline, layer_quad, map_id, parent_world_inverse, project_segment, snap_to_pixels};
use crate::EffectcraftApp;
use crate::frames::FrameKey;
use crate::state::PaneFrame;

/// Space between neighbouring panes, in points.
const GAP: f32 = 2.0;

/// The input id of layout position `pos`: the sensor of the pane while it is inactive, the
/// viewer's own interaction while it is active.
pub(crate) fn input_id(pos: usize) -> egui::Id {
    crate::framework::viewer_pane_id(pos)
}

/// The active layout position of comp `cid`'s viewer.
pub(super) fn active_pos(app: &EffectcraftApp, cid: ItemId) -> usize {
    app.session.state.views3d.get(&cid).map_or(Views3D::HOME, Views3D::active)
}

/// Where layout positions `shown` sit in `full` for a `layout` of 1, 2 or 4 views: one view fills
/// it; two put position 0 on the left half and 3 on the right; four put 0, 1, 2 and 3 in the
/// top-left, top-right, bottom-left and bottom-right quarters. Neighbours are [`GAP`] apart.
pub(crate) fn layout_rects(full: Rect, layout: u8, shown: &[usize]) -> Vec<(usize, Rect)> {
    let (c, g) = (full.center(), GAP / 2.0);
    let (left, right, top, bottom) = (c.x - g, c.x + g, c.y - g, c.y + g);
    let rect = |pos: usize| match (layout, pos) {
        (0 | 1, _) => full,
        (2, 0) => Rect::from_min_max(full.min, pos2(left, full.max.y)),
        (2, _) => Rect::from_min_max(pos2(right, full.min.y), full.max),
        (_, 0) => Rect::from_min_max(full.min, pos2(left, top)),
        (_, 1) => Rect::from_min_max(pos2(right, full.min.y), pos2(full.max.x, top)),
        (_, 2) => Rect::from_min_max(pos2(full.min.x, bottom), pos2(left, full.max.y)),
        _ => Rect::from_min_max(pos2(right, bottom), full.max),
    };
    shown.iter().map(|&pos| (pos, rect(pos))).collect()
}

/// The panes one viewer pass laid out, read by the next pass.
#[derive(Clone, Debug)]
struct Panes {
    comp: u64,
    /// The pass that drew them (`cumulative_pass_nr`).
    pass: u64,
    active: usize,
    /// Every shown pane: its layout position, its rectangle and, for an inactive pane, the
    /// mapping of its picture (the active pane's is the viewer's own [`ViewerMap`]).
    panes: Vec<(usize, Rect, Option<ViewerMap>)>,
    /// The inactive panes' corner controls: a press there is theirs, not the pane's.
    corners: Vec<Rect>,
}

fn panes_id() -> egui::Id {
    egui::Id::unique("viewer-panes")
}

/// The panes the viewer drew in this pass or the one before: once it is no longer drawn (closed,
/// another tab in its dock slot) its old rectangles are nobody's.
fn published(ctx: &egui::Context) -> Option<Panes> {
    let now = ctx.cumulative_pass_nr();
    ctx.data(|d| d.get_temp::<Panes>(panes_id())).filter(|p| now.saturating_sub(p.pass) <= 1)
}

/// Record this pass's panes of comp `comp` (see [`Panes`]).
pub(super) fn publish(ctx: &egui::Context, comp: ItemId, active: usize, panes: Vec<(usize, Rect, Option<ViewerMap>)>, corners: Vec<Rect>) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| d.insert_temp(panes_id(), Panes { comp: comp.0, pass, active, panes, corners }));
}

fn shown_id(pos: usize) -> egui::Id {
    egui::Id::unique(("viewer-pane-shown", pos))
}

/// Record the key of the picture the side pane at `pos` drew this pass (`None`: nothing yet).
pub(super) fn note_shown(ctx: &egui::Context, pos: usize, key: Option<FrameKey>) {
    ctx.data_mut(|d| match key {
        Some(k) => {
            d.insert_temp(shown_id(pos), k);
        }
        None => {
            d.remove::<FrameKey>(shown_id(pos));
        }
    });
}

/// The cache key of the picture the side pane at layout position `pos` drew in the last pass.
pub fn shown_frame_key(ctx: &egui::Context, pos: usize) -> Option<FrameKey> {
    ctx.data(|d| d.get_temp(shown_id(pos)))
}

/// The layout position of the pane under screen point `p`, as the viewer last laid them out.
pub(crate) fn pane_at(ctx: &egui::Context, p: Pos2) -> Option<usize> {
    published(ctx)?.panes.iter().find(|(_, r, _)| r.contains(p)).map(|(pos, ..)| *pos)
}

/// The layout position of the pane of comp `comp` under screen point `p`: `None` when the panes
/// last laid out are another comp's.
pub(crate) fn pane_of(ctx: &egui::Context, comp: ItemId, p: Pos2) -> Option<usize> {
    published(ctx).filter(|s| s.comp == comp.0)?;
    pane_at(ctx, p)
}

/// The picture mapping of the pane at layout position `pos`, as the viewer last drew it.
#[allow(dead_code)] // No caller yet: for input over a pane outside the viewer's pipeline (wheel, keys).
pub(crate) fn pane_map(ctx: &egui::Context, pos: usize) -> Option<ViewerMap> {
    let shown = published(ctx)?;
    let (_, _, map) = shown.panes.iter().find(|(p, ..)| *p == pos)?;
    map.or_else(|| ctx.data(|d| d.get_temp(map_id())))
}

/// A press in an inactive pane makes it the active pane before the viewer's pipeline runs, so the
/// pipeline, now in that pane and through its view, takes the same press: it selects or drags
/// there, and a middle-click only activates (After Effects). A press on the pane's corner
/// controls is theirs, and one over a popup or a window above the viewer is not the viewer's.
/// A comp with no 3D layer keeps today's viewer: only the active pane takes input.
pub(super) fn pre_activate(app: &mut EffectcraftApp, ui: &egui::Ui, cid: ItemId) {
    if !app.session.project.comp(cid).is_some_and(|c| c.has_3d()) {
        return;
    }
    let ctx = ui.ctx();
    let press = ui.input(|i| {
        i.events.iter().find_map(|e| match e {
            egui::Event::PointerButton { pos, pressed: true, .. } => Some(*pos),
            _ => None,
        })
    });
    let (Some(at), Some(last)) = (press, published(ctx)) else { return };
    let Some(pos) = pane_at(ctx, at) else { return };
    let layout = app.session.state.view_layout.max(1);
    let views = app.session.state.views3d.get(&cid);
    let shown = views.map_or_else(|| Views3D::default().shown(layout), |v| v.shown(layout));
    let inactive = pos != last.active && pos != active_pos(app, cid) && shown.contains(&pos);
    let ours = ui.is_enabled() && ctx.layer_id_at(at) == Some(ui.layer_id()) && !last.corners.iter().any(|r| r.contains(at));
    // A second button pressed during a drag belongs to that drag, which must not change panes
    // under it.
    let dragging = ctx.dragged_id().is_some();
    if last.comp != cid.0 || !inactive || !ours || dragging {
        return;
    }
    if let Err(e) = app.session.execute("view.activatePane", json!({"position": pos, "comp": cid.0})) {
        app.ui.status = e.to_string();
    }
}

/// Each layout position keeps its own picture framing: when the active position or the comp
/// changed since the last pass, the framing in `zoom` and `pan` is stored for the position it
/// belonged to and the active position's comes out.
pub(super) fn sync_framing(app: &mut EffectcraftApp, cid: ItemId) {
    let now = (cid.0, active_pos(app, cid));
    let v = &mut app.ui.viewer;
    if let Some((_, was)) = v.framed.filter(|f| *f != now) {
        if let Some(slot) = v.pane_frames.get_mut(was) {
            *slot = PaneFrame { zoom: v.zoom, pan: v.pan };
        }
        let next = v.pane_frames.get(now.1).copied().unwrap_or_default();
        v.zoom = next.zoom;
        v.pan = next.pan;
    }
    v.framed = Some(now);
}

/// The picture's mapping in `area` for a comp of `comp` (width, height) pixels: fitted with 20
/// points around it (Fit up to 100% stops at 100%), at `frame`'s magnification and pan, and
/// returns the fit magnification too. The active pane and the inactive ones are framed alike, on
/// the area the rulers leave them, so a pane's picture stays put when it becomes active.
pub(super) fn fit_map(area: Rect, comp: [f32; 2], frame: PaneFrame, fit_up_to_100: bool, ppp: f32) -> (ViewerMap, f32) {
    let [cw, ch] = comp;
    let fit = ((area.width() - 40.0) / cw).min((area.height() - 40.0) / ch).max(0.01);
    // Fit up to 100% follows the panel's size like Fit does, and stops at 100%.
    let fit = if fit_up_to_100 { fit.min(1.0 / ppp) } else { fit };
    let zoom = frame.zoom.unwrap_or(fit);
    let center = area.center() + vec2(frame.pan[0], frame.pan[1]);
    // On the physical pixel grid, so at 100 % every comp pixel covers exactly one screen pixel
    // instead of being blended with its neighbour (#882).
    let origin = snap_to_pixels(center - vec2(cw * zoom / 2.0, ch * zoom / 2.0), ppp);
    (ViewerMap { origin, zoom, comp, area }, fit)
}

/// One arrow of a 3D layer's axis gizmo.
pub(super) struct Arrow {
    /// `x`, `y` or `z`.
    pub(super) name: &'static str,
    pub(super) color: Color32,
    /// Screen points; the tail is on the anchor point.
    pub(super) tail: Pos2,
    pub(super) tip: Pos2,
    /// Position change per comp pixel of drag in x and y that moves the layer along the arrow.
    pub(super) drag: ([f64; 3], [f64; 3]),
}

/// The axis gizmo of 3D layer `l` with anchor point `a`, 60 points long, through the current 3D
/// view (`VIEW_CAM`) and `map`. The axes are clipped at the camera's near plane (#572); an axis
/// pointing at the camera (Z in the default front view) projects to a dot and gets a short
/// diagonal stub instead, so it can still be grabbed.
pub(super) fn axis_arrows(ectx: &EvalCtx, l: &Layer, a: [f64; 3], map: &ViewerMap) -> Vec<Arrow> {
    let zoom = map.zoom as f64;
    let w = ectx.world_matrix(l);
    let pc = cam_state(ectx).projection(map.comp[0] as f64, map.comp[1] as f64) * w;
    let a3 = vec3(a[0], a[1], a[2]);
    let len = 60.0 / zoom;
    let pinv = parent_world_inverse(ectx, l);
    let axes = [
        (vec3(len, 0.0, 0.0), Color32::from_rgb(0xe0, 0x50, 0x50), "x"),
        (vec3(0.0, len, 0.0), Color32::from_rgb(0x60, 0xd0, 0x60), "y"),
        (vec3(0.0, 0.0, len), Color32::from_rgb(0x50, 0x8c, 0xf0), "z"),
    ];
    axes.into_iter()
        .filter_map(|(axis, color, name)| {
            let [o, e] = project_segment(&pc, a3, a3 + axis)?;
            let mut s = [e[0] - o[0], e[1] - o[1]];
            if (s[0] * s[0] + s[1] * s[1]).sqrt() * zoom < 12.0 {
                let k = 24.0 / zoom;
                s = [k, -k];
            }
            let dir = pinv.apply_vec(w.apply_vec(axis));
            let (tail, tip) = (map.to_screen(o), map.to_screen([o[0] + s[0], o[1] + s[1]]));
            Some(Arrow { name, color, tail, tip, drag: axis_drag([dir.x, dir.y, dir.z], s) })
        })
        .collect()
}

/// The selected layers' outlines, anchor points and axis gizmos in the inactive pane at layout
/// position `pos`, through that pane's view (`view`; None = the comp's camera), so a layer or an
/// arrow can be aimed at before the press that activates the pane. Registers
/// `viewer.pane.{pos}.anchor.{layer}` and `viewer.pane.{pos}.gizmo.{layer}.{x|y|z}`.
pub(super) fn draw_selection(app: &mut EffectcraftApp, painter: &egui::Painter, map: &ViewerMap, ectx: &EvalCtx, pos: usize, view: Option<CameraState>) {
    if !app.layer_controls_visible() {
        return;
    }
    let t = app.tokens;
    let label_handles = app.session.prefs.appearance.use_label_color_for_handles;
    let selected = app.session.state.selected_layers.clone();
    // The pane's camera while drawing it; the viewer's own camera after.
    let viewer_cam = VIEW_CAM.with(|c| c.replace(view));
    for l in ectx.comp.layers.iter().filter(|l| selected.contains(&l.id) && l.is_active_at(ectx.time) && (l.switches.video || l.source.is_av())) {
        let col = if label_handles { t.label(l.label) } else { t.accent };
        let Some((m, q, _)) = layer_quad(ectx, l) else {
            // A 3D layer reaching past the camera: the part of its box in front of it.
            let outline = layer_outline(ectx, l);
            if outline.len() > 2 {
                painter.add(egui::Shape::closed_line(outline.iter().map(|p| map.to_screen(*p)).collect(), Stroke::new(1.0, col)));
            }
            continue;
        };
        painter.add(egui::Shape::closed_line(q.iter().map(|p| map.to_screen(*p)).collect(), Stroke::new(1.0, col)));
        let Some(tr) = l.transform() else { continue };
        let a = ectx.v3(l, tr, "anchor", [0.0; 3]);
        let c = m.apply(gv2(a[0], a[1]));
        let s = map.to_screen([c.x, c.y]);
        painter.circle_stroke(s, 5.0, Stroke::new(1.0, Color32::WHITE));
        painter.line_segment([s - vec2(9.0, 0.0), s + vec2(9.0, 0.0)], Stroke::new(1.0, Color32::WHITE));
        painter.line_segment([s - vec2(0.0, 9.0), s + vec2(0.0, 9.0)], Stroke::new(1.0, Color32::WHITE));
        app.auto.add(&format!("viewer.pane.{pos}.anchor.{}", l.id.0), Rect::from_center_size(s, vec2(12.0, 12.0)), "anchor point");
        if !l.is_3d() {
            continue;
        }
        for g in axis_arrows(ectx, l, a, map) {
            painter.arrow(g.tail, g.tip - g.tail, Stroke::new(2.0, g.color));
            if !l.switches.locked {
                app.auto.add(&format!("viewer.pane.{pos}.gizmo.{}.{}", l.id.0, g.name), Rect::from_center_size(g.tip, vec2(12.0, 12.0)), "3D axis");
            }
        }
    }
    VIEW_CAM.with(|c| c.set(viewer_cam));
}

/// What a row of the view menu chose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MenuPick {
    /// A view; [`view_menu`] has already shown it in the position.
    View(View3D),
    /// A saved view preset (by id).
    Preset(u32),
    /// "Save Current View as Preset…".
    SaveAs,
}

/// The popup id of the view menu with automation `prefix`.
fn menu_id(prefix: &str) -> egui::Id {
    egui::Id::unique(("view-menu", prefix))
}

/// Open or close the view menu with automation `prefix` (its button's click).
pub(crate) fn toggle_menu(ctx: &egui::Context, prefix: &str) {
    egui::Popup::toggle_id(ctx, menu_id(prefix));
}

/// Close the view menu with automation `prefix`.
pub(crate) fn close_menu(ctx: &egui::Context, prefix: &str) {
    egui::Popup::close_id(ctx, menu_id(prefix));
}

/// Close the menus of the layout positions in 0..4 that `drawn` does not list: a menu that is not
/// drawn would stay open in egui's memory and hold the keyboard shortcuts (`any_menu_open`), or
/// reappear open later (a pane that became active, or a layout without it).
pub(super) fn close_idle_menus(ctx: &egui::Context, drawn: &[usize]) {
    for pos in (0..4).filter(|p| !drawn.contains(p)) {
        egui::Popup::close_id(ctx, menu_id(&format!("viewer.pane.{pos}.menu")));
    }
}

/// The view menu of layout position `pos` (showing `current`), below or above `anchor` when open:
/// the views of View ▸ Switch 3D View, the flat views and saved presets in submenus, the pane's
/// own "Custom" view once it exists (DESIGN §7b). Rows register `{prefix}.item.{viewId}`,
/// `{prefix}.flat`, `{prefix}.presets` and `{prefix}.saveAs`. A view row runs `view.setPaneView`,
/// a preset `view.applyPreset`, and the last row opens the Save as Preset dialog.
pub(crate) fn view_menu(app: &mut EffectcraftApp, ui: &mut egui::Ui, prefix: &str, anchor: Rect, current: View3D, pos: usize) -> Option<MenuPick> {
    use crate::i18n::tr;
    let ctx = ui.ctx().clone();
    let id = menu_id(prefix);
    if !egui::Popup::is_id_open(&ctx, id) {
        return None;
    }
    let scratch = View3D::Scratch(pos as u8);
    let has_scratch = current == scratch
        || app
            .session
            .active_comp_id()
            .and_then(|c| app.session.state.views3d.get(&c))
            .is_some_and(|v| v.cams.contains_key(&scratch) || v.bases.contains_key(&scratch));
    let presets: Vec<(u32, String)> = app.session.prefs.three_d.view_presets.iter().map(|p| (p.id, p.name.clone())).collect();
    let row = |app: &mut EffectcraftApp, ui: &mut egui::Ui, v: View3D| {
        let r = ui.selectable_label(v == current, super::view3d_label(app, v));
        app.auto.add(&format!("{prefix}.item.{}", v.id()), r.rect, v.label());
        r.clicked().then_some(MenuPick::View(v))
    };
    let shown = egui::Popup::new(id, ctx.clone(), anchor, ui.layer_id())
        .kind(egui::PopupKind::Menu)
        .layout(egui::Layout::top_down_justified(egui::Align::Min))
        .style(crate::widgets::menu_style)
        .gap(0.0)
        .open_memory(None)
        .show(|ui| {
            ui.set_min_width(150.0);
            let mut pick = None;
            for v in [View3D::ActiveCamera, View3D::Default, View3D::FrontLeft, View3D::FrontRight, View3D::Custom1, View3D::Custom2, View3D::Custom3] {
                pick = row(app, ui, v).or(pick);
            }
            let flat = ui.menu_button(tr("Flat Views"), |ui| {
                let mut pick = None;
                for v in View3D::FLAT {
                    pick = row(app, ui, v).or(pick);
                }
                pick
            });
            app.auto.add(&format!("{prefix}.flat"), flat.response.rect, "Flat Views");
            pick = flat.inner.flatten().or(pick);
            if !presets.is_empty() {
                let list = ui.menu_button(tr("My Presets"), |ui| {
                    let mut pick = None;
                    for (pid, name) in &presets {
                        let r = ui.selectable_label(current == View3D::Preset(*pid), name);
                        app.auto.add(&format!("{prefix}.item.preset{pid}"), r.rect, name);
                        if r.clicked() {
                            pick = Some(MenuPick::Preset(*pid));
                        }
                    }
                    pick
                });
                app.auto.add(&format!("{prefix}.presets"), list.response.rect, "My Presets");
                pick = list.inner.flatten().or(pick);
            }
            if has_scratch {
                pick = row(app, ui, scratch).or(pick);
            }
            ui.separator();
            let save = ui.button(tr("Save Current View as Preset…"));
            app.auto.add(&format!("{prefix}.saveAs"), save.rect, "Save Current View as Preset…");
            if save.clicked() {
                pick = Some(MenuPick::SaveAs);
            }
            pick
        })?;
    let pick = shown.inner?;
    let run = match pick {
        MenuPick::View(v) => Some(("view.setPaneView", json!({"position": pos, "view": v.id()}))),
        MenuPick::Preset(id) => Some(("view.applyPreset", json!({"id": id, "position": pos}))),
        MenuPick::SaveAs => {
            crate::panels::view_presets::open_save(app, pos);
            None
        }
    };
    if let Some((cmd, params)) = run
        && let Err(e) = app.session.execute(cmd, params)
    {
        app.ui.status = e.to_string();
    }
    Some(pick)
}

/// The lock button's size, in points.
const LOCK: f32 = 16.0;

/// Where pane `pane`'s lock button sits: its top-right corner.
pub(super) fn lock_rect(pane: Rect) -> Rect {
    Rect::from_min_size(pos2(pane.max.x - 6.0 - LOCK, pane.min.y + 6.0), vec2(LOCK, LOCK))
}

/// Where the view button of an inactive pane sits: its top-left corner, as wide as the room left
/// of the lock allows (None when that is too little to read).
pub(super) fn selector_rect(pane: Rect) -> Option<Rect> {
    let w = (pane.width() - 6.0 - 6.0 - LOCK - 6.0).min(124.0);
    (w >= 40.0).then(|| Rect::from_min_size(pane.min + vec2(6.0, 6.0), vec2(w, 20.0)))
}

/// A padlock of `LOCK` points in `r`, drawn with shapes (closed when `locked`, shackle open
/// otherwise); click it to lock or unlock the view of layout position `pos` (`view.lock`).
/// Registers `viewer.pane.{pos}.lock`. True when it was clicked.
pub(crate) fn lock_button(app: &mut EffectcraftApp, ui: &mut egui::Ui, pos: usize, r: Rect, locked: bool) -> bool {
    use crate::i18n::tr;
    let t = app.tokens;
    let tip = if locked { tr("Unlock view") } else { tr("Lock view") };
    let resp = ui.interact(r, egui::Id::unique(("viewer-pane-lock", pos)), egui::Sense::click_and_drag()).on_hover_text(tip.to_string());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), tip));
    let p = ui.painter();
    p.rect_filled(r, 3.0, Color32::from_black_alpha(if resp.hovered() { 170 } else { 110 }));
    let ink = if locked { t.accent } else { Color32::from_white_alpha(220) };
    let stroke = Stroke::new(1.5, ink);
    let c = r.center();
    let body = Rect::from_center_size(c + vec2(0.0, 2.5), vec2(8.0, 6.0));
    p.rect_filled(body, 1.0, ink);
    // The shackle: a half circle over the body; unlocked it lifts and its right leg floats free.
    let lift = if locked { 0.0 } else { 2.0 };
    let top = pos2(c.x, body.min.y - lift);
    let arc: Vec<egui::Pos2> = (0..=8)
        .map(|i| {
            let a = std::f32::consts::PI * (1.0 + i as f32 / 8.0);
            top + vec2(2.75 * a.cos(), 2.75 * a.sin())
        })
        .collect();
    p.add(egui::Shape::line(arc, stroke));
    p.line_segment([pos2(c.x - 2.75, top.y), pos2(c.x - 2.75, body.min.y)], stroke);
    if locked {
        p.line_segment([pos2(c.x + 2.75, top.y), pos2(c.x + 2.75, body.min.y)], stroke);
    }
    app.auto.add_response(&format!("viewer.pane.{pos}.lock"), &resp, tip);
    let clicked = resp.clicked();
    if clicked && let Err(e) = app.session.execute("view.lock", json!({"position": pos})) {
        app.ui.status = e.to_string();
    }
    clicked
}

/// What a text button beside the lock does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CornerAction {
    /// Name the pane's Custom view and keep it as a preset.
    SaveAs,
    /// Store the changed angle of the pane's preset.
    Save,
}

impl CornerAction {
    fn label(self) -> &'static str {
        match self {
            CornerAction::SaveAs => "Save as Preset\u{2026}",
            CornerAction::Save => "Save",
        }
    }
    fn id(self) -> &'static str {
        match self {
            CornerAction::SaveAs => "saveAs",
            CornerAction::Save => "save",
        }
    }
}

/// The text button the pane at `pos` shows on its top right, left of the lock, for `current`:
/// "Save as Preset…" on a Custom view, "Save" on a preset that was moved; none otherwise. Its
/// rectangle is none when the pane is too narrow to hold it beside the lock (and the view
/// button, with `selector`).
fn corner_action(app: &EffectcraftApp, ctx: &egui::Context, pane: Rect, current: View3D, selector: bool) -> Option<(CornerAction, Rect)> {
    let views = app.session.active_comp_id().and_then(|c| app.session.state.views3d.get(&c))?;
    let action = match current {
        View3D::Scratch(_) => CornerAction::SaveAs,
        v if views.is_changed(v) => CornerAction::Save,
        _ => return None,
    };
    let text = crate::i18n::tr(action.label());
    let w = ctx.fonts_mut(|f| f.layout_no_wrap(text.to_string(), crate::theme::Tokens::ui(11.0), Color32::WHITE).size().x) + 12.0;
    let lock = lock_rect(pane);
    let r = Rect::from_min_size(pos2(lock.min.x - 4.0 - w, lock.min.y), vec2(w, LOCK));
    let left = selector_rect(pane).map_or(pane.min.x + 6.0, |s| s.max.x + 4.0);
    (r.min.x >= if selector { left } else { pane.min.x + 6.0 }).then_some((action, r))
}

/// The rectangle of the pane's Save / Save as Preset button, for the corner list that
/// `pre_activate` skips.
pub(super) fn corner_action_rect(app: &EffectcraftApp, ctx: &egui::Context, pane: Rect, current: View3D, selector: bool) -> Option<Rect> {
    corner_action(app, ctx, pane, current, selector).map(|(_, r)| r)
}

fn corner_action_button(app: &mut EffectcraftApp, ui: &mut egui::Ui, pos: usize, pane: Rect, current: View3D, selector: bool) {
    let Some((action, r)) = corner_action(app, ui.ctx(), pane, current, selector) else { return };
    let text = crate::i18n::tr(action.label());
    let resp = ui.interact(r, egui::Id::unique(("viewer-pane-corner-action", pos)), egui::Sense::click_and_drag());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), text));
    let p = ui.painter();
    p.rect_filled(r, 3.0, Color32::from_black_alpha(if resp.hovered() { 170 } else { 110 }));
    p.text(r.center(), egui::Align2::CENTER_CENTER, text, crate::theme::Tokens::ui(11.0), Color32::from_white_alpha(230));
    app.auto.add_response(&format!("viewer.pane.{pos}.{}", action.id()), &resp, text);
    if !resp.clicked() {
        return;
    }
    match action {
        CornerAction::SaveAs => crate::panels::view_presets::open_save(app, pos),
        CornerAction::Save => {
            if let Err(e) = app.session.execute("view.updatePreset", json!({"position": pos})) {
                app.ui.status = e.to_string();
            }
        }
    }
}

/// The corner controls of the pane at layout position `pos` in `pane`, showing `current`: its
/// lock on the top right (with "Save as Preset…" or "Save" left of it when they apply), and, with `selector`, its view button (`viewer.pane.{pos}.view`, menu
/// `viewer.pane.{pos}.menu`) on the top left. Only what fits inside the pane is drawn and
/// registered. Returns what the menu picked.
pub(super) fn pane_corners(app: &mut EffectcraftApp, ui: &mut egui::Ui, pos: usize, pane: Rect, current: View3D, selector: bool) -> Option<MenuPick> {
    let ctx = ui.ctx().clone();
    let views = app.session.active_comp_id().and_then(|c| app.session.state.views3d.get(&c).cloned()).unwrap_or_default();
    if pane.width() >= LOCK + 12.0 && pane.height() >= LOCK + 12.0 {
        lock_button(app, ui, pos, lock_rect(pane), views.is_locked(current));
        corner_action_button(app, ui, pos, pane, current, selector);
    }
    let r = selector.then(|| selector_rect(pane)).flatten()?;
    let prefix = format!("viewer.pane.{pos}.menu");
    let label = super::view3d_label(app, current);
    let response = crate::widgets::dropdown(ui, r, &label, &app.tokens, egui::Id::unique(("viewer-pane-view", pos)));
    if response.clicked() {
        toggle_menu(&ctx, &prefix);
    }
    app.auto.add_response(&format!("viewer.pane.{pos}.view"), &response, "View of pane");
    view_menu(app, ui, &prefix, r, current, pos)
}

/// The active pane's lock, drawn after the viewer's own input so it stays on top there.
pub(super) fn active_corners(app: &mut EffectcraftApp, ui: &mut egui::Ui, cid: ItemId) {
    if !app.session.project.comp(cid).is_some_and(|c| c.has_3d()) {
        return;
    }
    let Some(shown) = published(ui.ctx()).filter(|s| s.comp == cid.0 && s.pass == ui.ctx().cumulative_pass_nr()) else { return };
    let Some(&(pos, r, _)) = shown.panes.iter().find(|(pos, ..)| *pos == shown.active) else { return };
    let view = app.session.state.views3d.get(&cid).map_or_else(|| Views3D::default().view_at(pos), |v| v.view_at(pos));
    pane_corners(app, ui, pos, r, view, false);
}

/// The active pane's thin accent border while the layout shows more than one pane. Drawn last,
/// over the pane's picture and overlays.
pub(super) fn active_border(app: &EffectcraftApp, ctx: &egui::Context, painter: &egui::Painter) {
    let Some(shown) = published(ctx).filter(|s| s.panes.len() > 1) else { return };
    if let Some((_, r, _)) = shown.panes.iter().find(|(pos, ..)| *pos == shown.active) {
        painter.rect_stroke(*r, 0.0, Stroke::new(1.5, app.tokens.accent), StrokeKind::Inside);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_rects_place_each_position() {
        let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(102.0, 52.0));
        assert_eq!(layout_rects(full, 1, &[2]), vec![(2, full)], "one view fills the viewer, whatever position is active");
        let two = layout_rects(full, 2, &[0, 3]);
        assert_eq!(two, vec![(0, Rect::from_min_max(pos2(0.0, 0.0), pos2(50.0, 52.0))), (3, Rect::from_min_max(pos2(52.0, 0.0), pos2(102.0, 52.0)))]);
        let four = layout_rects(full, 4, &[0, 1, 2, 3]);
        let want = [
            Rect::from_min_max(pos2(0.0, 0.0), pos2(50.0, 25.0)),
            Rect::from_min_max(pos2(52.0, 0.0), pos2(102.0, 25.0)),
            Rect::from_min_max(pos2(0.0, 27.0), pos2(50.0, 52.0)),
            Rect::from_min_max(pos2(52.0, 27.0), pos2(102.0, 52.0)),
        ];
        assert_eq!(four, want.iter().copied().enumerate().collect::<Vec<_>>());
    }

    #[test]
    fn fit_map_fits_with_a_margin_then_follows_the_frame() {
        let area = Rect::from_min_size(pos2(10.0, 20.0), vec2(840.0, 400.0));
        let (map, fit) = fit_map(area, [640.0, 360.0], PaneFrame::default(), false, 1.0);
        assert_eq!(fit, 1.0, "(400 - 40) / 360");
        assert_eq!((map.zoom, map.origin), (1.0, pos2(110.0, 40.0)), "centred");
        let (map, _) = fit_map(area, [640.0, 360.0], PaneFrame { zoom: Some(0.5), pan: [3.1, -7.0] }, false, 2.0);
        assert_eq!((map.zoom, map.origin), (0.5, pos2(273.0, 123.0)), "the frame's zoom and pan, on the pixel grid");
        assert_eq!(fit_map(area, [640.0, 360.0], PaneFrame::default(), true, 2.0).1, 0.5, "Fit up to 100% stops at 100%");
    }
}
