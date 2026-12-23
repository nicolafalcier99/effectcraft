use super::navigate;
use super::tools::draw_rigs;
use super::{Align2, Color32, EffectcraftApp, EvalCtx, Rect, Sense, Stroke, StrokeKind, Tokens, View3D, multiview, pos2, three_d, vec2, vt};
use crate::frames::{FrameImage, FrameKey};
use effectcraft_engine::project::{ItemId, LayerId};

/// Lay out the panes of View ▸ Switch View Layout in `full`, draw the inactive ones and return
/// the active pane's rectangle, where the viewer's pipeline runs. In a comp with 3D layers an
/// inactive pane shows its view's picture, the camera and light wireframes and the selected
/// layers' outlines, anchor points and 3D gizmos (arrows, rotation rings, scale handles), and
/// takes the press that makes it active (`multiview`); in a 2D comp it is the picture alone.
pub(super) fn aux_views(
    app: &mut EffectcraftApp,
    ui: &mut egui::Ui,
    comp: &effectcraft_engine::project::Comp,
    cid: effectcraft_engine::project::ItemId,
    full: Rect,
    bg: Color32,
) -> Rect {
    let n = app.session.state.view_layout.max(1);
    let views = app.session.state.views3d.get(&cid).cloned().unwrap_or_default();
    let active = multiview::active_pos(app, cid);
    let mut panes = multiview::layout_rects(full, n, &multiview::shown_positions(app, cid, n));
    // The layout commands keep the active position among the shown ones; editor state set
    // directly may not: then the active pane shows alone rather than over hidden panes.
    if !panes.iter().any(|(pos, _)| *pos == active) {
        panes = vec![(active, full)];
    }
    let main = panes.iter().find(|(pos, _)| *pos == active).map_or(full, |(_, r)| *r);
    // A position with no side pane in this pass (the layout hides it, or it is the active one)
    // waits for no frame: it would never draw the frame it asked for, so never release it.
    let side: Vec<usize> = panes.iter().map(|(pos, _)| *pos).filter(|pos| *pos != active).collect();
    app.frames.retain_panes(&side);
    let ctx = ui.ctx().clone();
    // A switch of the active pane's view: nothing it asked for through the last one may show.
    let look = look_at(app, cid, active);
    let was: Option<ActiveLook> = ctx.data(|d| d.get_temp(active_look_id()));
    if was.is_some_and(|(c, pos, was)| c == cid.0 && pos == active && !look.follows(was)) {
        app.frames.viewer_switched();
    }
    ctx.data_mut(|d| d.insert_temp(active_look_id(), (cid.0, active, look)));
    // (a comp with no 3D layer has the one view)
    let label_of = |app: &EffectcraftApp, views: &three_d::Views3D, pos: usize| {
        if comp.has_3d() { super::pane_view_label(app, views, comp, pos) } else { crate::i18n::tr("Active Camera").to_string() }
    };
    for (pos, r) in &panes {
        let label = label_of(app, &views, *pos);
        app.auto.add(&format!("viewer.pane.{pos}"), *r, &label);
    }
    if panes.len() < 2 {
        multiview::close_idle_menus(&ctx, &[]);
        let mut corners = vec![];
        if comp.has_3d() {
            corners.push(multiview::lock_rect(main));
            corners.extend(multiview::corner_action_rect(app, &ctx, main, views.view_at(active), false));
        }
        multiview::publish(&ctx, cid, active, vec![(active, main)], corners);
        return main;
    }
    scroll_inactive(app, ui, comp, cid, &panes, active);
    // Navigation by scroll just now moved a pane's view.
    let views = app.session.state.views3d.get(&cid).cloned().unwrap_or_default();
    let p = ui.painter().clone();
    p.rect_filled(full, 0.0, Color32::from_black_alpha(200));
    let t = app.session.time();
    let (cw, ch) = (comp.width as f32, comp.height as f32);
    let ppp = ctx.pixels_per_point();
    let share = app.session.state.share_view_options;
    // The camera and light wireframes of each view (as in After Effects, where every view of the
    // layout shows them), evaluated on a snapshot of the project.
    let snap_project = app.session.project.clone();
    let snap_expr = app.session.expr.clone();
    let ectx = EvalCtx {
        project: &snap_project,
        comp_id: cid,
        comp,
        time: t,
        expr: snap_expr.as_deref(),
        footage: None,
        property_overrides: &[],
        media_overrides: &[],
        reads: None,
    };
    // Each pane asks for the active camera per 3D layer (outlines, gizmo arrows) and for every
    // camera's and light's frame (their outlines), and an expression-driven camera re-ran its
    // expressions each time; the snapshot stays as it is for this frame.
    let _camera_memo = three_d::CameraMemo::scope(&snap_project);
    let selected = app.session.state.selected_layers.clone();
    let mut shown = vec![(active, main)];
    let mut corners = vec![];
    let mut menus = vec![];
    for (pos, r) in panes.into_iter().filter(|(pos, _)| *pos != active) {
        let v = views.view_at(pos);
        p.rect_filled(r, 0.0, bg);
        // Framed as the pane will be when it is active, on the area the rulers leave it, so its
        // picture and layer controls stay put then. The rulers' strip stays empty here.
        let inner = vt::inset(app, r);
        let frame = app.ui.viewer.pane_frames.get(pos).copied().unwrap_or_default();
        let (map, _) = multiview::fit_map(inner, [cw, ch], frame, app.ui.viewer.fit_up_to_100, ppp);
        let cr = Rect::from_min_size(map.origin, vec2(cw * map.zoom, ch * map.zoom));
        let scale = pane_scale_in(comp.resolution, map.zoom * ppp);
        // The Active Camera pane looks through the camera layer picked for it, else the comp's own
        // camera; the others through their view camera. A picked layer goes to the renderer
        // (`RenderOpts::camera`), which evaluates it at each frame's own time, so a move of the
        // camera layer is an edit of the frame the pane shows, which it follows like any other;
        // `cam` is its state now, for the overlays.
        let through_active = v == View3D::ActiveCamera;
        let through = views.through_camera(comp, t, pos);
        let cam = match through {
            Some(l) => three_d::camera::layer_camera(&ectx, l),
            None if through_active => three_d::active_camera(&ectx),
            None => views.cam(v, comp.width as f64, comp.height as f64).state(),
        };
        let look = PaneLook::of(&views, comp, pos);
        let picked_camera = look.camera;
        // Rendered in the background, as a passive viewer's frame is: the pane draws its last
        // picture until the frame it asked for lands, and during an edit (a drag in the active
        // pane) or a navigation the newest completed revision or angle of it.
        let id = egui::Id::unique(("viewer-aux", pos));
        let mut pic: PanePicture = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
        let switched = pic.look.is_some_and(|was| !look.follows(was));
        if switched {
            // The frames the pane asked for through its last view stand in for none of this one's.
            app.frames.release_pane(pos);
            pic.other_view = true;
        }
        let mut changed = pic.look != Some(look);
        pic.look = Some(look);
        let drawn = pic.drawn.as_ref().map(|(k, _)| *k).filter(|k| k.comp == cid.0);
        let lens = crate::app::viewer_frames::PaneLens { view: (comp.has_3d() && !through_active).then_some(cam), camera: picked_camera };
        let (key, got) = app.pane_frame(cid, comp.frame_rate.frame_at(t), scale, lens, pos, drawn);
        if let Some((k, img)) = got
            && pane_step(k, drawn, pic.failed) == PaneStep::Convert
        {
            match pane_texture(app, &ctx, pos, img, pic.drawn.as_ref().map(|(_, tex)| tex)) {
                Some(tex) => {
                    // The frame it asked for: the pane holds it now, the cache need not keep it.
                    if k == key {
                        app.frames.release_pane(pos);
                    }
                    pic.drawn = Some((k, tex));
                    pic.other_view = false;
                }
                // Not tried again every UI frame: the next try is with another frame.
                None => pic.failed = Some(k),
            }
            changed = true;
        }
        // The frame drawn, asked for again at a later revision (an undo, an edit elsewhere): that
        // revision is the one it is now, the lower bound of the frames that may replace it.
        if let Some((k, _)) = pic.drawn.as_mut()
            && *k == key
            && k.revision < key.revision
        {
            k.revision = key.revision;
            changed = true;
        }
        // The picture is this view's after all: the pane was switched back, or to a view that
        // looks the same way (a Custom view saved as a preset).
        if pic.other_view && pic.drawn.as_ref().is_some_and(|(k, _)| k.comp == cid.0 && k.view == key.view) {
            pic.other_view = false;
            changed = true;
        }
        if changed {
            ctx.data_mut(|d| d.insert_temp(id, pic.clone()));
        }
        // Never another comp's frame (after a comp switch), as the active pane does, nor another
        // view's (the pane was switched from Top to Left and Left's frame is still rendering): a
        // press would act through Left's projection on Top's picture. The same view's earlier
        // revision (a drag) or angle (a swipe over the pane) stays until the next one lands.
        let drawn = pic.drawn.as_ref().filter(|(k, _)| k.comp == cid.0 && !pic.other_view);
        let pp = p.with_clip_rect(inner);
        let b = comp.background;
        pp.rect_filled(cr, 0.0, Color32::from_rgb((b[0] * 255.0) as u8, (b[1] * 255.0) as u8, (b[2] * 255.0) as u8));
        if let Some((_, tex)) = drawn {
            pp.image(tex.id(), cr, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
        pp.rect_stroke(cr, 0.0, Stroke::new(1.0, Color32::from_black_alpha(160)), StrokeKind::Outside);
        if share && app.ui.viewer.safe_margins {
            for k in [0.9, 0.8] {
                pp.rect_stroke(Rect::from_center_size(cr.center(), cr.size() * k), 0.0, Stroke::new(1.0, Color32::from_white_alpha(120)), StrokeKind::Middle);
            }
        }
        if comp.has_3d() {
            draw_rigs(app, &pp, &map, &ectx, &selected, cam, through.map(|l| l.id), Some(&v.id()), None);
            multiview::draw_selection(app, &pp, &map, &ectx, pos, (!through_active || picked_camera.is_some()).then_some(cam));
        }
        let label = label_of(app, &views, pos);
        p.text(r.left_bottom() + vec2(8.0, -8.0), Align2::LEFT_BOTTOM, &label, Tokens::ui(11.0), Color32::from_white_alpha(200));
        app.auto.add(&format!("viewer.view.{}", v.id()), r, &label);
        // In a comp with 3D layers the pane takes a press, which `multiview::pre_activate` then
        // hands to it as the active pane in the same pass. Registered before the corner
        // controls, which stay on top and take their own presses. A comp with no 3D layer keeps
        // its side panes passive pictures, as before.
        if comp.has_3d() {
            // (no Tab stop, unlike the viewer itself: the keys act in the active pane)
            ui.interact(r, multiview::input_id(pos), Sense::CLICK | Sense::DRAG);
            corners.extend(multiview::selector_rect(r));
            corners.push(multiview::lock_rect(r));
            // The rulers' strips (empty here): a press there is a ruler's once the pane is
            // active, so it does not activate the pane.
            corners.extend([Rect::from_min_max(r.min, pos2(r.max.x, inner.min.y)), Rect::from_min_max(pos2(r.min.x, inner.min.y), pos2(inner.min.x, r.max.y))]);
            corners.extend(multiview::corner_action_rect(app, &ctx, r, v, true));
            menus.push(pos);
            // A pick of the menu is carried out there (`view.setPaneView`).
            multiview::pane_corners(app, ui, pos, r, v, true);
        }
        shown.push((pos, r));
    }
    if comp.has_3d() {
        corners.push(multiview::lock_rect(main));
        corners.extend(multiview::corner_action_rect(app, &ctx, main, views.view_at(active), false));
    }
    // A menu is drawn only for an inactive pane: the others close, or they would stay open.
    multiview::close_idle_menus(&ctx, &menus);
    multiview::publish(&ctx, cid, active, shown, corners);
    main
}

/// The wheel, a pinch or a swipe over an inactive pane moves that pane's view, without making it
/// active (After Effects + Blender keys, `navigate::scroll_nav`). A locked view, a 2D comp, the
/// "EffectCraft" setting, a popup over the pane and a wheel that scrubs frames leave it alone.
fn scroll_inactive(
    app: &mut EffectcraftApp,
    ui: &egui::Ui,
    comp: &effectcraft_engine::project::Comp,
    cid: effectcraft_engine::project::ItemId,
    panes: &[(usize, Rect)],
    active: usize,
) {
    if !comp.has_3d() || !ui.is_enabled() {
        return;
    }
    let ctx = ui.ctx().clone();
    let Some(at) = ctx.input(|i| i.pointer.hover_pos()) else { return };
    let Some((pos, r)) = panes.iter().copied().find(|(pos, r)| *pos != active && r.contains(at)) else { return };
    if ctx.layer_id_at(at) != Some(ui.layer_id()) {
        return;
    }
    let scroll = crate::panels::viewer_scroll(&ctx);
    if super::wheel_scrub_frames(&ctx, app.session.prefs.general.viewer_wheel_scrubbing, &scroll).is_some() {
        return;
    }
    let frame = app.ui.viewer.pane_frames.get(pos).copied().unwrap_or_default();
    let (map, _) = multiview::fit_map(vt::inset(app, r), [comp.width as f32, comp.height as f32], frame, app.ui.viewer.fit_up_to_100, ctx.pixels_per_point());
    navigate::scroll_nav(app, cid, pos, &scroll, map.zoom);
}

/// A pane of comp `cid` became active: the pane that was active, a side pane now, starts with
/// the frame it showed (its own view's) as its picture until its draft lands, rather than with an
/// empty frame or a picture from the last time it was a side pane. The viewer keeps no texture of
/// that frame: the newly active pane's frame comes in a texture of its own, its side-pane picture
/// standing in meanwhile (`multiview::stand_in`). A half-float frame (the display pass draws it)
/// is not handed over, nor a frame of a region (the region of interest, the Extended Viewer's
/// area), also one turned off while its frame is still on screen: a side pane draws the whole
/// comp. Only a frame the viewer showed as the whole comp's is handed over. Without a hand-over
/// the pane keeps its last side picture only while that is still its view's ([`note_left`]).
pub(super) fn hand_over(app: &mut EffectcraftApp, ctx: &egui::Context, cid: ItemId) {
    let active = multiview::active_pos(app, cid);
    // The pane that was active in the last pass and is not in this one. It may have shown no
    // frame of its own, so it need not be the one whose frame is on screen.
    let last: Option<ActiveLook> = ctx.data(|d| d.get_temp(active_look_id()));
    let left = last.filter(|(c, pos, _)| *c == cid.0 && *pos != active).map(|(_, pos, _)| pos);
    let handed = hand_frame_over(app, ctx, cid);
    if let Some(pos) = left.filter(|pos| handed != Some(*pos)) {
        note_left(app, ctx, cid, pos);
    }
}

/// Make the frame on screen the picture of the pane that showed it, a side pane now. The position
/// of that pane, or `None` when its frame cannot be handed over (see [`hand_over`]).
fn hand_frame_over(app: &mut EffectcraftApp, ctx: &egui::Context, cid: ItemId) -> Option<usize> {
    let (comp, old) = app.ui.viewer.shown_for?;
    let shown = multiview::shown_positions(app, cid, app.session.state.view_layout.max(1));
    if comp != cid.0 || old == multiview::active_pos(app, cid) || !shown.contains(&old) {
        return None;
    }
    let (on_screen, key) = app.viewer_shown?;
    if app.ui.viewer.shown_region != Some((key, None)) {
        return None;
    }
    let tex = match (&app.viewer_native, &app.viewer_tex) {
        (Some((id, k, _)), _) if on_screen == Some(*id) && *k == key => app.viewer_native.take().map(|(id, _, f)| PaneTex::Gpu { id, _frame: f }),
        (_, Some(t)) if on_screen == Some(t.handle.id()) && t.key == key => app.viewer_tex.take().map(|t| PaneTex::Cpu(t.handle)),
        _ => None,
    };
    let tex = tex?;
    app.viewer_shown = None;
    app.viewer_shown_render_time = None;
    app.viewer_image = None;
    let id = egui::Id::unique(("viewer-aux", old));
    let mut pic: PanePicture = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
    if let Some((_, prev)) = pic.drawn.replace((key, tex)) {
        free_native(app, Some(&prev));
    }
    pic.failed = None;
    let look = look_at(app, cid, old);
    // (the pane was switched, and the frame on screen was still its last view's)
    pic.other_view = !ctx.data(|d| d.get_temp::<ShownLook>(shown_look_id())).is_some_and(|s| s.pos == old && s.key == key && look.follows(s.look));
    pic.look = Some(look);
    ctx.data_mut(|d| d.insert_temp(id, pic));
    Some(old)
}

/// The side pane at layout position `pos` of comp `cid` was active until now and gets no frame
/// handed over. Its record dates from before: bring it to the view the pane has now, or a
/// navigation made while it was active would pass for one of the side pane, and a picture of the
/// view it left would stand in for this one.
fn note_left(app: &EffectcraftApp, ctx: &egui::Context, cid: ItemId, pos: usize) {
    let id = egui::Id::unique(("viewer-aux", pos));
    let Some(mut pic) = ctx.data(|d| d.get_temp::<PanePicture>(id)) else { return };
    let look = look_at(app, cid, pos);
    // (the view of the frames the side pane asks for)
    let view = crate::app::viewer_frames::view_key(look.cam.map(|c| c.state()), look.camera);
    pic.other_view = pic.drawn.as_ref().is_none_or(|(k, _)| k.view != view);
    pic.look = Some(look);
    ctx.data_mut(|d| d.insert_temp(id, pic));
}

/// The cache key of the frame the side pane at layout position `pos` draws of comp `cid` (for
/// tests).
#[doc(hidden)]
pub fn shown_frame_key(ctx: &egui::Context, cid: ItemId, pos: usize) -> Option<FrameKey> {
    let pic: PanePicture = ctx.data(|d| d.get_temp(egui::Id::unique(("viewer-aux", pos))))?;
    pic.drawn.map(|(k, _)| k).filter(|k| k.comp == cid.0)
}

/// The last picture the side pane at layout position `pos`, active now, drew of comp `cid` through
/// the view it has now, whatever the angle (None: none yet, or of another view).
pub(super) fn side_picture(app: &EffectcraftApp, ctx: &egui::Context, cid: ItemId, pos: usize) -> Option<egui::TextureId> {
    let pic: PanePicture = ctx.data(|d| d.get_temp(egui::Id::unique(("viewer-aux", pos))))?;
    let same = !pic.other_view && pic.look.is_some_and(|was| look_at(app, cid, pos).follows(was));
    let view = crate::app::viewer_frames::view_key(app.session.view_override(cid), app.session.view_camera_layer(cid));
    pic.drawn.filter(|(k, _)| k.comp == cid.0 && (same || k.view == view)).map(|(_, tex)| tex.id())
}

/// The view a pane shows by name: the 3D view and the camera layer picked for it. A navigation
/// moves the view's camera and keeps its name, or makes it the pane's own Custom view.
#[derive(Clone, Copy, PartialEq, Debug)]
struct PaneLook {
    view: View3D,
    camera: Option<LayerId>,
    /// Whether the comp has 3D layers: without them every view is the Active Camera's.
    has_3d: bool,
    /// The start camera and the camera of the position's Custom view: a navigation into that
    /// view sets them, a pick of the Custom row leaves them as they were.
    custom: [Option<three_d::ViewCam>; 2],
    /// The view camera of the view (None on the Active Camera view and without 3D layers).
    cam: Option<three_d::ViewCam>,
}

impl PaneLook {
    /// The view layout position `pos` of `comp` shows with the views `views`.
    fn of(views: &three_d::Views3D, comp: &effectcraft_engine::project::Comp, pos: usize) -> PaneLook {
        let view = views.view_at(pos);
        let has_3d = comp.has_3d();
        let camera = (has_3d && view == View3D::ActiveCamera).then(|| views.picked_camera(comp, pos)).flatten().map(|l| l.id);
        let scratch = View3D::Scratch(pos as u8);
        let cam = (has_3d && view != View3D::ActiveCamera).then(|| views.cam(view, comp.width as f64, comp.height as f64));
        PaneLook { view, camera, has_3d, custom: [views.bases.get(&scratch).copied(), views.cams.get(&scratch).copied()], cam }
    }

    /// Whether a picture made through `was` may stand in for this view while its own renders: the
    /// same view at an earlier angle, the one navigated into the pane's Custom view, or another
    /// view that looks the same way (a Custom view saved as a preset, whose camera can come back
    /// with its last digit changed).
    fn follows(self, was: PaneLook) -> bool {
        let same = (self.view, self.camera) == (was.view, was.camera);
        let navigated = matches!(self.view, View3D::Scratch(_)) && self.custom != was.custom;
        let alike = self.cam.zip(was.cam).is_some_and(|(a, b)| same_camera(a, b));
        self.has_3d == was.has_3d && (same || navigated || alike)
    }
}

/// Two view cameras that differ by rounding at most.
fn same_camera(a: three_d::ViewCam, b: three_d::ViewCam) -> bool {
    let near = |x: f64, y: f64| (x - y).abs() <= 1e-9 * x.abs().max(y.abs()).max(1.0);
    let all = |x: [f64; 3], y: [f64; 3]| x.into_iter().zip(y).all(|(x, y)| near(x, y));
    a.ortho == b.ortho && near(a.zoom, b.zoom) && all(a.eye, b.eye) && all(a.poi, b.poi) && all(a.down, b.down)
}

/// The view layout position `pos` of comp `cid` shows.
fn look_at(app: &EffectcraftApp, cid: ItemId, pos: usize) -> PaneLook {
    let views = app.session.state.views3d.get(&cid).cloned().unwrap_or_default();
    match app.session.project.comp(cid) {
        Some(comp) => PaneLook::of(&views, comp, pos),
        None => PaneLook { view: views.view_at(pos), camera: None, has_3d: false, custom: [None; 2], cam: None },
    }
}

/// The comp, the layout position and the view of the active pane, as last laid out.
type ActiveLook = (u64, usize, PaneLook);

fn active_look_id() -> egui::Id {
    egui::Id::unique("viewer-active-look")
}

/// The view the frame on screen in the active pane was made through.
#[derive(Clone, Copy)]
struct ShownLook {
    /// The layout position of the pane that showed it.
    pos: usize,
    key: FrameKey,
    look: PaneLook,
}

fn shown_look_id() -> egui::Id {
    egui::Id::unique("viewer-shown-look")
}

/// The active pane of comp `cid`, at layout position `pos`, shows frame `key`; `own`: through the
/// view it has now, not a frame of an earlier angle standing in. Kept for [`hand_over`].
pub(super) fn note_shown(app: &EffectcraftApp, ctx: &egui::Context, cid: ItemId, pos: usize, key: FrameKey, own: bool) {
    let look = look_at(app, cid, pos);
    ctx.data_mut(|d| {
        // (another pane's record says nothing about this one's frames)
        let was = d.get_temp::<ShownLook>(shown_look_id()).filter(|s| s.key.comp == key.comp && s.pos == pos).map(|s| s.look);
        // (an earlier angle asked for before the pane was switched is still its last view's)
        let look = was.filter(|was| !own && !look.follows(*was)).unwrap_or(look);
        d.insert_temp(shown_look_id(), ShownLook { pos, key, look });
    });
}

/// The render scale of a side pane drawn at `pixels` screen pixels per comp pixel: in eighths, so
/// resizing and a pinch on the pane reuse frames, in (0, 1] whatever the magnification, as a
/// passive viewer's.
fn pane_scale(pixels: f32) -> f64 {
    let eighths = (f64::from(pixels) * 8.0).ceil();
    // (a hostile magnification, NaN too, renders the smallest frame)
    if eighths.is_nan() { 1.0 / 8.0 } else { eighths.clamp(1.0, 8.0) / 8.0 }
}

/// The render scale of a side pane of a comp at Resolution `res`, drawn at `pixels` screen pixels
/// per comp pixel: what the pane's magnification needs (`pane_scale`), and with Half, Third,
/// Quarter or Custom never more than that Resolution, as the active pane (Half renders every pane
/// at half size at most). A pane never renders more pixels than it shows, so three small panes of
/// a comp at Full cost what they cost with Auto.
fn pane_scale_in(res: effectcraft_engine::project::Resolution, pixels: f32) -> f64 {
    let needed = pane_scale(pixels);
    if res.is_auto() { needed } else { needed.min(res.scale(1.0, 1.0)) }
}

/// What a side pane drew last: the frame's key and its texture, and the key of a frame it could
/// not show.
#[derive(Clone, Default)]
struct PanePicture {
    drawn: Option<(FrameKey, PaneTex)>,
    failed: Option<FrameKey>,
    /// The view the pane showed when it was last laid out.
    look: Option<PaneLook>,
    /// The picture is of a view the pane was switched away from since.
    other_view: bool,
}

/// A side pane's texture: pixels uploaded to egui, or a GPU frame registered as a native
/// egui-wgpu texture (no readback), the pane's registration updated in place.
#[derive(Clone)]
enum PaneTex {
    Cpu(egui::TextureHandle),
    /// The frame is held so its texture outlives the registration.
    Gpu {
        id: egui::TextureId,
        _frame: std::sync::Arc<effectcraft_gpu::DisplayFrame>,
    },
}

impl PaneTex {
    fn id(&self) -> egui::TextureId {
        match self {
            PaneTex::Cpu(h) => h.id(),
            PaneTex::Gpu { id, .. } => *id,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum PaneStep {
    /// Draw what the pane has.
    Keep,
    /// Make a texture of the new frame.
    Convert,
}

/// Whether a pane makes a texture of the frame `wanted`, which landed: not when it already drew
/// it (`drawn`) or could not show it before (`failed`: each frame is tried once).
fn pane_step(wanted: FrameKey, drawn: Option<FrameKey>, failed: Option<FrameKey>) -> PaneStep {
    if drawn == Some(wanted) || failed == Some(wanted) { PaneStep::Keep } else { PaneStep::Convert }
}

/// The texture of side pane `pos`'s frame `img`, after its last one, `old`: CPU frames are
/// uploaded (into the old texture when it has their size), GPU frames become native egui-wgpu
/// textures and are never read back. `None`: the frame cannot be shown (a GPU frame without
/// egui-wgpu's device).
fn pane_texture(app: &EffectcraftApp, ctx: &egui::Context, pos: usize, img: FrameImage, old: Option<&PaneTex>) -> Option<PaneTex> {
    let smooth = app.session.prefs.viewer_zoom_smooth();
    match crate::panels::viewers::cpu_passive_image(app, img, None) {
        FrameImage::Cpu(c) => {
            let max = crate::frames::max_texture_side(ctx);
            let opts = super::zoom_texture_options(smooth);
            let tex = match old {
                Some(PaneTex::Cpu(h)) if h.size() == crate::frames::fitted_size(c.size, max) => {
                    let mut h = h.clone();
                    h.set(crate::frames::fit_texture((*c).clone(), max), opts);
                    h
                }
                _ => {
                    // After a GPU frame: its native texture goes back to egui-wgpu.
                    free_native(app, old);
                    crate::frames::load_fitted(ctx, format!("viewer-aux-{pos}"), (*c).clone(), opts)
                }
            };
            Some(PaneTex::Cpu(tex))
        }
        FrameImage::Gpu(f) => {
            let rs = app.wgpu.as_ref()?;
            let view = f.texture.create_view(&Default::default());
            let sampler = || super::zoom_sampler(smooth);
            let mut ren = rs.renderer.write();
            let id = match old {
                // (a registration the renderer no longer has is made anew, not updated)
                Some(PaneTex::Gpu { id, .. }) if ren.texture(id).is_some() => {
                    ren.update_egui_texture_from_wgpu_texture_with_sampler_options(&rs.device, &view, sampler(), *id);
                    *id
                }
                _ => ren.register_native_texture_with_sampler_options(&rs.device, &view, sampler()),
            };
            Some(PaneTex::Gpu { id, _frame: f })
        }
        // (`cpu_passive_image` makes 8-bit pixels of half-float frames)
        FrameImage::CpuF16(_) => None,
    }
}

/// Give the native egui-wgpu texture of a side pane's GPU frame back to the renderer.
fn free_native(app: &EffectcraftApp, tex: Option<&PaneTex>) {
    if let (Some(PaneTex::Gpu { id, .. }), Some(rs)) = (tex, &app.wgpu) {
        rs.renderer.write().free_texture(id);
    }
}

/// View ▸ Split with New Locked Viewer: the locked viewer on the left of the Composition panel
/// (its comp and 3D view stay put whatever comp is active). Returns the main viewer's rectangle.
pub(super) fn locked_pane(app: &mut EffectcraftApp, ui: &mut egui::Ui, full: Rect, bg: Color32) -> Rect {
    let Some(lv) = app.session.state.locked_viewer else { return full };
    let Some(comp) = app.session.project.comp_arc(lv.comp) else { return full };
    let name = app.session.project.item(lv.comp).map(|i| i.name.clone()).unwrap_or_default();
    let gap = 2.0;
    let mid = full.center().x;
    let r = Rect::from_min_max(full.min, pos2(mid - gap / 2.0, full.max.y));
    let main = Rect::from_min_max(pos2(mid + gap / 2.0, full.min.y), full.max);
    let ctx = ui.ctx().clone();
    let p = ui.painter().clone();
    p.rect_filled(Rect::from_min_max(pos2(r.max.x, full.min.y), pos2(main.min.x, full.max.y)), 0.0, Color32::from_black_alpha(200));
    p.rect_filled(r, 0.0, bg);
    let (cw, ch) = (comp.width as f32, comp.height as f32);
    let fit = ((r.width() - 20.0) / cw).min((r.height() - 44.0) / ch).max(0.01);
    let cr = Rect::from_center_size(r.center(), vec2(cw * fit, ch * fit));
    let scale = (fit * ctx.pixels_per_point()).min(1.0) as f64;
    let t = app.session.time_of(lv.comp);
    let cam = (lv.view != View3D::ActiveCamera && comp.has_3d())
        .then(|| app.session.state.views3d.get(&lv.comp).cloned().unwrap_or_default().cam(lv.view, comp.width as f64, comp.height as f64).state());
    // The camera layer the viewer was split with, while it is still a camera layer of the comp.
    let camera = lv.camera.and_then(|id| comp.layer(id)).filter(|l| l.is_camera() && lv.view == View3D::ActiveCamera && comp.has_3d());
    let camera_id = camera.map(|l| l.id);
    let dc = effectcraft_engine::viewer::DisplayColor::of(&app.session);
    // The display conversion's inputs, keyed as in the main viewer's texture caches.
    let dc_key = format!("{cam:?}{camera_id:?}{}", crate::panels::viewer_tools::display_key(app, dc.is_some()));
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (app.session.revision, lv.comp.0, t.0, scale.to_bits(), dc_key).hash(&mut h);
        h.finish()
    };
    let id = egui::Id::unique("viewer-locked");
    let cached: Option<(u64, egui::TextureHandle)> = ctx.data(|d| d.get_temp(id));
    let tex = match cached {
        Some((k, tex)) if k == key => tex,
        _ => {
            let opts = effectcraft_engine::render::RenderOpts { scale, view: cam, camera: camera_id, ..Default::default() };
            let img = app.session.render(lv.comp, t, opts);
            let mut ci = crate::frames::to_color_image(&img);
            if let Some(dc) = dc {
                let mut px: Vec<[u8; 4]> = ci.pixels.iter().map(|c| c.to_array()).collect();
                dc.apply(&mut px);
                ci = egui::ColorImage::new(ci.size, px.into_iter().map(|a| Color32::from_rgba_premultiplied(a[0], a[1], a[2], a[3])).collect());
            }
            let tex = crate::frames::load_fitted(&ctx, "viewer-locked", ci, egui::TextureOptions::LINEAR);
            ctx.data_mut(|d| d.insert_temp(id, (key, tex.clone())));
            tex
        }
    };
    let b = comp.background;
    p.rect_filled(cr, 0.0, Color32::from_rgb((b[0] * 255.0) as u8, (b[1] * 255.0) as u8, (b[2] * 255.0) as u8));
    p.image(tex.id(), cr, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    p.rect_stroke(cr, 0.0, Stroke::new(1.0, Color32::from_black_alpha(160)), StrokeKind::Outside);
    // A camera is named by its layer, as written (not translated).
    let view_label = match camera {
        Some(l) => l.name.clone(),
        None if comp.has_3d() => super::view3d_label(app, lv.view),
        None => crate::i18n::tr("Active Camera").to_string(),
    };
    let label = crate::i18n::tr_args("Locked: {} — {}", &[&name, &view_label]);
    p.text(r.left_top() + vec2(8.0, 8.0), Align2::LEFT_TOP, &label, Tokens::ui(11.0), Color32::from_white_alpha(210));
    app.auto.add("viewer.locked", r, &label);
    // Close the locked viewer.
    let close = Rect::from_min_size(pos2(r.max.x - 26.0, r.min.y + 4.0), vec2(20.0, 20.0));
    let resp = ui.interact(close, egui::Id::unique("viewer-locked-close"), Sense::click());
    p.text(close.center(), Align2::CENTER_CENTER, "\u{00d7}", Tokens::ui(14.0), if resp.hovered() { Color32::WHITE } else { Color32::from_white_alpha(170) });
    app.auto.add("viewer.locked.close", close, "Close Locked Viewer");
    if resp.clicked() {
        let _ = app.session.execute("view.closeLockedViewer", serde_json::json!({}));
    }
    main
}

pub(crate) fn checker(p: &egui::Painter, r: Rect) {
    let s = 10.0;
    p.rect_filled(r, 0.0, Color32::from_gray(0xcc));
    let mut y = r.min.y;
    let mut row = 0;
    while y < r.max.y {
        let mut x = r.min.x + if row % 2 == 0 { 0.0 } else { s };
        while x < r.max.x {
            p.rect_filled(Rect::from_min_max(pos2(x, y), pos2((x + s).min(r.max.x), (y + s).min(r.max.y))), 0.0, Color32::from_gray(0x99));
            x += 2.0 * s;
        }
        y += s;
        row += 1;
    }
}

#[cfg(test)]
mod pane_tests {
    use super::*;

    fn key(frame: i64) -> FrameKey {
        FrameKey { revision: 1, content: 2, comp: 3, frame, scale: 1000, view: 5, opts: 6 }
    }

    /// A side pane renders in eighths of the comp's size (so resizing reuses frames), never past
    /// 100 % and never at zero, a negative or no scale (an agent's `ui.set {viewer: {zoom: -1}}`
    /// stored for a side pane rendered at -2).
    #[test]
    fn a_pane_renders_in_eighths_between_an_eighth_and_full_size() {
        assert_eq!([0.337, 0.79, 1.0, 5.0].map(pane_scale), [0.375, 0.875, 1.0, 1.0]);
        assert_eq!([0.0, -1.0, f32::NAN, f32::NEG_INFINITY].map(pane_scale), [0.125; 4]);
    }

    /// A comp at Half, Third or Quarter renders its side panes at that Resolution at most, as its
    /// active pane, and a pane never renders more pixels than it shows: a small pane of a comp at
    /// Full stays as cheap as with Auto. Auto follows the magnification.
    #[test]
    fn side_panes_render_at_the_comps_resolution_at_most() {
        use effectcraft_engine::project::Resolution;
        for res in [Resolution::Half, Resolution::Third, Resolution::Quarter, Resolution::Custom(5), Resolution::Full] {
            let n = f64::from(res.factor().unwrap_or(1));
            assert_eq!(pane_scale_in(res, 3.0), 1.0 / n, "a magnified pane: the comp's Resolution");
            for pixels in [0.1, 0.337, 0.9] {
                let scale = pane_scale_in(res, pixels);
                assert!(scale <= 1.0 / n && scale <= pane_scale(pixels), "{res:?} at {pixels}: {scale}");
                assert!(scale == 1.0 / n || scale == pane_scale(pixels), "one of the two limits");
            }
        }
        assert_eq!(pane_scale_in(Resolution::Auto, 0.337), pane_scale(0.337));
        assert!(pane_scale_in(Resolution::Half, 0.9) < pane_scale_in(Resolution::Auto, 0.9));
        assert_eq!(pane_scale_in(Resolution::Full, 0.337), pane_scale(0.337), "Full asks for no more than the pane shows");
    }

    /// While a pane's frame renders, a picture of another angle of the same view stands in, and one
    /// of the view navigated into the pane's Custom view; never one of a view it was switched from.
    #[test]
    fn only_a_picture_of_the_same_view_or_the_navigated_one_stands_in() {
        let look = |view: View3D| PaneLook { view, camera: None, has_3d: true, custom: [None; 2], cam: None };
        let moved = PaneLook { custom: [Some(three_d::Views3D::default().cam(View3D::Top, 640.0, 360.0)); 2], ..look(View3D::Scratch(0)) };
        assert!(look(View3D::Top).follows(look(View3D::Top)));
        assert!(moved.follows(look(View3D::Top)), "a swipe over the Top pane");
        assert!(!look(View3D::Scratch(0)).follows(look(View3D::Top)), "the Custom row picked: its camera did not move");
        assert!(!look(View3D::Left).follows(look(View3D::Top)));
        assert!(!look(View3D::Top).follows(moved));
        assert!(!PaneLook { has_3d: false, ..look(View3D::Top) }.follows(look(View3D::Top)), "the comp lost its 3D layers");
        let through = |id: u64| PaneLook { camera: Some(LayerId(id)), ..look(View3D::ActiveCamera) };
        assert!(!through(1).follows(through(2)), "another camera layer");
        assert!(!through(1).follows(look(View3D::ActiveCamera)));
    }

    #[test]
    fn a_new_frame_is_converted_once() {
        assert_eq!(pane_step(key(1), None, None), PaneStep::Convert);
        assert_eq!(pane_step(key(1), Some(key(0)), None), PaneStep::Convert);
        assert_eq!(pane_step(key(1), Some(key(1)), None), PaneStep::Keep);
    }

    #[test]
    fn a_frame_that_failed_is_not_tried_every_ui_frame() {
        assert_eq!(pane_step(key(1), Some(key(0)), Some(key(1))), PaneStep::Keep);
        // A different frame is tried again.
        assert_eq!(pane_step(key(2), Some(key(0)), Some(key(1))), PaneStep::Convert);
    }

    /// A side pane draws a GPU frame from its own texture, registered with egui-wgpu once and
    /// updated in place. When its frames move to the CPU, the registration goes back to
    /// egui-wgpu; it was kept until the window closed, one more each time. (The web build's frame
    /// cache holds GPU frames, and CPU ones while the viewer shows a channel, an exposure, a
    /// region of interest or the Extended Viewer, or for a frame the GPU cannot render.) Skips
    /// without a GPU compositor.
    #[test]
    fn a_pane_gives_its_gpu_texture_back_when_its_frames_move_to_the_cpu() {
        use eframe::wgpu;
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        if pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all())).is_empty() {
            eprintln!("no wgpu adapter: skipping");
            return;
        }
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(800.0, 600.0))
            .with_context_setup(crate::framework::install_headless)
            .wgpu()
            .build_eframe(|_| crate::EffectcraftApp::new(effectcraft_engine::Session::default()));
        // GPU frames come once the compositor (built on a worker thread) is attached to the
        // window's device.
        h.step();
        for _ in 0..3000 {
            if !h.state().gpu_initializing() {
                break;
            }
            h.step();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let Some(rs) = h.state().wgpu.clone() else {
            eprintln!("no GPU compositor on the window's device: skipping");
            return;
        };
        let gpu_frame = || {
            let texture = rs.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("side pane test frame"),
                size: wgpu::Extent3d { width: 4, height: 4, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            FrameImage::Gpu(std::sync::Arc::new(effectcraft_gpu::DisplayFrame { texture, width: 4, height: 4 }))
        };
        let registered = |id: egui::TextureId| rs.renderer.read().texture(&id).is_some();
        let ctx = h.ctx.clone();
        let app = h.state();
        let first = pane_texture(app, &ctx, 0, gpu_frame(), None).unwrap_or_else(|| panic!("a GPU frame is shown"));
        let PaneTex::Gpu { id, .. } = &first else { panic!("as a native texture") };
        let id = *id;
        assert!(registered(id));
        let next = pane_texture(app, &ctx, 0, gpu_frame(), Some(&first)).unwrap_or_else(|| panic!("the next GPU frame is shown"));
        assert_eq!(next.id(), id, "the next GPU frame updates the pane's registration");
        let cpu = FrameImage::Cpu(std::sync::Arc::new(egui::ColorImage::new([4, 4], vec![Color32::RED; 16])));
        let shown = pane_texture(app, &ctx, 0, cpu, Some(&next)).unwrap_or_else(|| panic!("a CPU frame is shown"));
        assert!(matches!(shown, PaneTex::Cpu(_)));
        assert!(!registered(id), "the GPU frame's registration went back to egui-wgpu");
    }
}
