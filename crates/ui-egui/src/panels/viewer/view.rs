use super::navigate;
use super::tools::draw_rigs;
use super::{Align2, Color32, EffectcraftApp, EvalCtx, Rect, Sense, Stroke, StrokeKind, Tokens, View3D, multiview, pos2, three_d, vec2, vt};
use crate::frames::FrameKey;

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
    let ctx = ui.ctx().clone();
    let label_of = |app: &EffectcraftApp, v: View3D| if comp.has_3d() { super::view3d_label(app, v) } else { crate::i18n::tr("Active Camera").to_string() };
    for (pos, r) in &panes {
        let label = label_of(app, views.view_at(*pos));
        app.auto.add(&format!("viewer.pane.{pos}"), *r, &label);
    }
    if panes.len() < 2 {
        // No side pane: the cache keeps no frame for one.
        app.frames.keep_panes(&[]);
        multiview::close_idle_menus(&ctx, &[]);
        let mut corners = vec![];
        if comp.has_3d() {
            corners.push(multiview::lock_rect(main));
            corners.extend(multiview::corner_action_rect(app, &ctx, main, views.view_at(active), false));
        }
        multiview::publish(&ctx, cid, active, vec![(active, main, None)], corners);
        return main;
    }
    // The frames the cache keeps for side panes are only these panes' (not the active pane's).
    app.frames.keep_panes(&panes.iter().map(|(pos, _)| *pos).filter(|pos| *pos != active).collect::<Vec<_>>());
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
    let mut shown = vec![(active, main, None)];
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
        // The Active Camera pane renders through the comp's own camera (as a 2D comp's panes do),
        // so a move of the camera layer is an edit of the frame it shows, which the pane follows
        // like any other; the others render through their view camera.
        let through_active = v == View3D::ActiveCamera;
        let cam = if through_active { three_d::active_camera(&ectx) } else { views.cam(v, comp.width as f64, comp.height as f64).state() };
        // Rendered in the background, as a passive viewer's frame is: the pane draws its last
        // picture until the frame it asked for lands, and during an edit (a drag in the active
        // pane) the newest completed revision of that frame.
        let id = egui::Id::unique(("viewer-aux", pos));
        let mut pic: PanePicture = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
        let drawn = pic.drawn.as_ref().map(|(k, _)| *k).filter(|k| k.comp == cid.0);
        let (key, got) = app.pane_frame(cid, comp.frame_rate.frame_at(t), scale, (comp.has_3d() && !through_active).then_some(cam), pos, drawn);
        let mut changed = false;
        if let Some((k, img)) = got
            && pane_step(k, drawn, pic.failed) == PaneStep::Convert
        {
            match pane_texture(app, &ctx, pos, img, pic.drawn.as_ref().map(|(_, t)| t)) {
                Some(t) => {
                    // The frame it asked for: the pane holds it now, the cache need not keep it.
                    if k == key {
                        app.frames.release_pane(pos);
                    }
                    // A GPU picture that a CPU frame replaces goes back to the renderer: its
                    // registration would hold a frame's texture for as long as the app runs (a GPU
                    // frame updates the registration in place and keeps its id).
                    let id = t.id();
                    if let Some((_, old)) = pic.drawn.replace((k, t))
                        && old.id() != id
                    {
                        free_native(app, &old);
                    }
                }
                // Not retried every UI frame: the next try waits for a different frame.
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
        if changed {
            ctx.data_mut(|d| d.insert_temp(id, pic.clone()));
        }
        // Never another comp's frame (after a comp switch), as the active pane does.
        let tex = pic.drawn.filter(|(k, _)| k.comp == cid.0).map(|(_, t)| t.id());
        let pp = p.with_clip_rect(inner);
        let b = comp.background;
        pp.rect_filled(cr, 0.0, Color32::from_rgb((b[0] * 255.0) as u8, (b[1] * 255.0) as u8, (b[2] * 255.0) as u8));
        if let Some(tex) = &tex {
            pp.image(*tex, cr, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
        pp.rect_stroke(cr, 0.0, Stroke::new(1.0, Color32::from_black_alpha(160)), StrokeKind::Outside);
        if share && app.ui.viewer.safe_margins {
            for k in [0.9, 0.8] {
                pp.rect_stroke(Rect::from_center_size(cr.center(), cr.size() * k), 0.0, Stroke::new(1.0, Color32::from_white_alpha(120)), StrokeKind::Middle);
            }
        }
        if comp.has_3d() {
            draw_rigs(app, &pp, &map, &ectx, &selected, cam, through_active, Some(&v.id()));
            multiview::draw_selection(app, &pp, &map, &ectx, pos, (!through_active).then_some(cam));
        }
        let label = label_of(app, v);
        p.text(r.left_bottom() + vec2(8.0, -8.0), Align2::LEFT_BOTTOM, &label, Tokens::ui(11.0), Color32::from_white_alpha(200));
        app.auto.add(&format!("viewer.view.{}", v.id()), r, &label);
        // In a comp with 3D layers the pane takes a press, which `multiview::pre_activate` then
        // hands to it as the active pane in the same pass. Registered before the corner
        // controls, which stay on top and take their own presses. A comp with no 3D layer keeps
        // its side panes passive pictures, as before.
        if comp.has_3d() {
            ui.interact(r, multiview::input_id(pos), Sense::click_and_drag());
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
        shown.push((pos, r, Some(map)));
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
/// area): a side pane draws the whole comp.
pub(super) fn hand_over(app: &mut EffectcraftApp, ctx: &egui::Context, cid: effectcraft_engine::project::ItemId) {
    let Some((comp, old)) = app.ui.viewer.shown_for else { return };
    let shown = multiview::shown_positions(app, cid, app.session.state.view_layout.max(1));
    if comp != cid.0 || old == multiview::active_pos(app, cid) || !shown.contains(&old) || app.viewer_region(cid).is_some() {
        return;
    }
    let Some((on_screen, key)) = app.viewer_shown else { return };
    let tex = match (&app.viewer_native, &app.viewer_tex) {
        (Some((id, k, _)), _) if on_screen == Some(*id) && *k == key => app.viewer_native.take().map(|(id, _, f)| PaneTex::Gpu(id, f)),
        (_, Some((h, k, _))) if on_screen == Some(h.id()) && *k == key => app.viewer_tex.take().map(|(h, _, _)| PaneTex::Cpu(h)),
        _ => None,
    };
    let Some(tex) = tex else { return };
    app.viewer_shown = None;
    app.viewer_image = None;
    let id = egui::Id::unique(("viewer-aux", old));
    let mut pic: PanePicture = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
    if let Some((_, prev)) = pic.drawn.replace((key, tex)) {
        free_native(app, &prev);
    }
    pic.failed = None;
    ctx.data_mut(|d| d.insert_temp(id, pic));
}

/// Give the native egui-wgpu texture of a side pane's GPU frame back to the renderer (CPU
/// textures go with their last handle).
fn free_native(app: &EffectcraftApp, tex: &PaneTex) {
    if let (PaneTex::Gpu(id, _), Some(rs)) = (tex, &app.wgpu) {
        rs.renderer.write().free_texture(id);
    }
}

/// The cache key of the frame the side pane at layout position `pos` draws of comp `cid` (for
/// tests).
#[doc(hidden)]
pub fn shown_frame_key(ctx: &egui::Context, cid: effectcraft_engine::project::ItemId, pos: usize) -> Option<FrameKey> {
    let pic: PanePicture = ctx.data(|d| d.get_temp(egui::Id::unique(("viewer-aux", pos))))?;
    pic.drawn.map(|(k, _)| k).filter(|k| k.comp == cid.0)
}

/// The last picture the side pane at layout position `pos` drew of comp `cid` (None: none yet).
pub(super) fn side_picture(ctx: &egui::Context, cid: effectcraft_engine::project::ItemId, pos: usize) -> Option<egui::TextureId> {
    let pic: PanePicture = ctx.data(|d| d.get_temp(egui::Id::unique(("viewer-aux", pos))))?;
    pic.drawn.filter(|(k, _)| k.comp == cid.0).map(|(_, tex)| tex.id())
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

/// What a side pane drew last: the frame's key and its texture, and the key of a frame that could not be shown.
#[derive(Clone, Default)]
struct PanePicture {
    drawn: Option<(FrameKey, PaneTex)>,
    failed: Option<FrameKey>,
}

/// A side pane's texture: pixels uploaded to egui, or a GPU frame registered as a native
/// egui-wgpu texture (no readback). The id of a GPU texture stays the pane's while it is updated.
#[derive(Clone)]
enum PaneTex {
    Cpu(egui::TextureHandle),
    /// The frame is held so its texture outlives the registration.
    Gpu(egui::TextureId, #[allow(dead_code)] std::sync::Arc<effectcraft_gpu::DisplayFrame>),
}

impl PaneTex {
    fn id(&self) -> egui::TextureId {
        match self {
            PaneTex::Cpu(h) => h.id(),
            PaneTex::Gpu(id, _) => *id,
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

/// Whether a pane makes a texture of the frame `wanted` now: when it landed, is not
/// drawn already (`drawn`) and did not fail to show before (`failed`: tried once per frame).
fn pane_step(wanted: FrameKey, drawn: Option<FrameKey>, failed: Option<FrameKey>) -> PaneStep {
    if drawn == Some(wanted) || failed == Some(wanted) { PaneStep::Keep } else { PaneStep::Convert }
}

/// The texture of a side pane's frame `img`; `old` is the pane's last texture (a GPU one is updated in place).
/// CPU frames are uploaded; GPU frames become native egui-wgpu textures, never read back.
fn pane_texture(app: &EffectcraftApp, ctx: &egui::Context, pos: usize, img: crate::frames::FrameImage, old: Option<&PaneTex>) -> Option<PaneTex> {
    use crate::frames::FrameImage;
    match crate::panels::viewers::cpu_passive_image(app, img, None) {
        FrameImage::Cpu(c) => Some(PaneTex::Cpu(crate::frames::load_fitted(ctx, format!("viewer-aux-{pos}"), (*c).clone(), super::zoom_texture_options(true)))),
        FrameImage::Gpu(f) => {
            let rs = app.wgpu.as_ref()?;
            let view = f.texture.create_view(&Default::default());
            let sampler = || super::zoom_sampler(true);
            let mut ren = rs.renderer.write();
            let id = match old {
                // (a registration the renderer no longer has is made anew: updating one panics)
                Some(PaneTex::Gpu(id, _)) if ren.texture(id).is_some() => {
                    ren.update_egui_texture_from_wgpu_texture_with_sampler_options(&rs.device, &view, sampler(), *id);
                    *id
                }
                _ => ren.register_native_texture_with_sampler_options(&rs.device, &view, sampler()),
            };
            Some(PaneTex::Gpu(id, f))
        }
        FrameImage::CpuF16(_) => None,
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
    let dc = effectcraft_engine::viewer::DisplayColor::of(&app.session);
    // The display conversion's inputs, keyed as in the main viewer's texture caches.
    let dc_key = format!("{cam:?}{}", crate::panels::viewer_tools::display_key(app, dc.is_some()));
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
            let opts = effectcraft_engine::render::RenderOpts { scale, view: cam, ..Default::default() };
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
    let label = crate::i18n::tr_args(
        "Locked: {} — {}",
        &[&name, &(if comp.has_3d() { super::view3d_label(app, lv.view) } else { crate::i18n::tr("Active Camera").to_string() })],
    );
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
}
