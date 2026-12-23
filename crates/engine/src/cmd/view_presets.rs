//! Per-view locks and saved 3D view presets (Settings ▸ 3D ▸ View Presets). A lock is a viewer
//! input check, so these commands never block `camera.*` or `view.*`. Presets live in the
//! settings, relative to the comp, so one lands on the same angle in any comp size. Several
//! running copies of the app share that file, so it is read again before presets are used.

use std::collections::BTreeSet;

use effectcraft_render::three_d::View3D;
use effectcraft_render::three_d::camera::{ViewCam, Views3D, default_view_cam};
use effectcraft_time::Tick;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::three_d::{active_view_cam, switch_view_at, view_target, views};
use super::{CommandSpec, always, b_p, bad, comp_id, has_comp, str_p};
use crate::prefs::{PREFS_FILE, Prefs, ThreeD};
use crate::{EngineError, Result, Session, cmd, query};

/// A saved view: camera in units of `u` (the default camera's zoom for the comp width) around
/// the comp centre.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ViewPreset {
    pub id: u32,
    pub name: String,
    pub eye: [f64; 3],
    pub poi: [f64; 3],
    pub down: [f64; 3],
    pub zoom: f64,
    pub ortho: bool,
}

impl ViewPreset {
    /// Longest preset name kept.
    pub const MAX_NAME: usize = 128;

    /// A name and a camera that can be shown (a hand-edited settings file can hold anything):
    /// finite numbers, a positive zoom, the eye apart from the point of interest, and a
    /// screen-down that is not zero and not along the line of sight (that would leave the
    /// picture's roll undefined).
    pub fn is_valid(&self) -> bool {
        use effectcraft_geom::Vec3;
        let finite = |v: &[f64; 3]| v.iter().all(|x| x.is_finite());
        let sight = Vec3::from(self.poi) - Vec3::from(self.eye);
        let down = Vec3::from(self.down);
        // The sine of the angle between the line of sight and screen-down.
        let across = sight.cross(down).length() / (sight.length() * down.length());
        !self.name.trim().is_empty()
            && self.name.chars().count() <= Self::MAX_NAME
            && finite(&self.eye)
            && finite(&self.poi)
            && finite(&self.down)
            && sight.length() > 1e-9
            && down.length() > 1e-9
            && across > 1e-6
            && self.zoom.is_finite()
            && self.zoom > 0.0
    }
}

fn unit(w: f64) -> f64 {
    effectcraft_geom::default_camera_zoom(w)
}

/// The preset's camera in a comp of `w` x `h`.
pub fn preset_cam(p: &ViewPreset, w: f64, h: f64) -> ViewCam {
    let u = unit(w);
    let c = [w / 2.0, h / 2.0, 0.0];
    let at = |v: [f64; 3]| [c[0] + v[0] * u, c[1] + v[1] * u, c[2] + v[2] * u];
    let cam = ViewCam { eye: at(p.eye), poi: at(p.poi), down: p.down, zoom: if p.ortho { p.zoom } else { p.zoom * u }, ortho: p.ortho };
    // Within the limits of a view camera, as every camera a comp keeps.
    cam.limited().unwrap_or_else(|| default_view_cam(View3D::Default, w, h))
}

/// Store `c` (a camera in a comp of `w` x `h`) as a preset.
pub fn preset_from_cam(id: u32, name: &str, c: &ViewCam, w: f64, h: f64) -> ViewPreset {
    let u = unit(w);
    let ctr = [w / 2.0, h / 2.0, 0.0];
    let rel = |v: [f64; 3]| [(v[0] - ctr[0]) / u, (v[1] - ctr[1]) / u, (v[2] - ctr[2]) / u];
    ViewPreset { id, name: name.to_string(), eye: rel(c.eye), poi: rel(c.poi), down: c.down, zoom: if c.ortho { c.zoom } else { c.zoom / u }, ortho: c.ortho }
}

fn comp_wh(s: &Session, cid: effectcraft_project::ItemId) -> Result<(f64, f64)> {
    let comp = s.project.comp(cid).ok_or(EngineError::NoComp)?;
    Ok((comp.width as f64, comp.height as f64))
}

fn id_p(p: &Value, cmd: &str) -> Result<u32> {
    p.get("id").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()).ok_or_else(|| bad(cmd, "missing `id`"))
}

/// A trimmed, non-empty name of at most [`ViewPreset::MAX_NAME`] characters.
fn name_p<'a>(p: &'a Value, cmd: &str) -> Result<&'a str> {
    let name = str_p(p, "name").map(str::trim).unwrap_or("");
    if name.is_empty() {
        return Err(bad(cmd, "name the preset"));
    }
    if name.chars().count() > ViewPreset::MAX_NAME {
        return Err(bad(cmd, format!("a preset name has at most {} characters", ViewPreset::MAX_NAME)));
    }
    Ok(name)
}

/// Refuse a preset the settings would not keep ([`ViewPreset::is_valid`]).
fn check_preset(p: &ViewPreset, cmd: &str) -> Result<()> {
    if p.is_valid() { Ok(()) } else { Err(bad(cmd, "this view can't be saved as a preset: its camera has no direction that can be shown")) }
}

/// Store the settings a command changed: `change` copies them from the settings in use into the
/// ones in the settings file. Only they change there: the other settings stay as last saved, since
/// an open Settings dialog may hold changes not confirmed yet (its Cancel takes them back). With
/// no settings file yet, none was ever saved: the others are written as the defaults a start
/// without the file loads.
fn save_settings(s: &mut Session, change: fn(&mut Prefs, &Prefs)) {
    if let Some(c) = &s.config {
        let mut saved = c.read(PREFS_FILE).map_or_else(Prefs::default, |t| Prefs::from_json(&t));
        change(&mut saved, &s.prefs);
        if let Err(e) = c.write(PREFS_FILE, &saved.to_json()) {
            log::warn!("saving the 3D view settings: {e}");
        }
    }
    s.prefs_revision += 1;
}

/// The 3D settings in settings file text `text`, when its presets can be read.
fn saved_three_d(text: &str) -> Option<ThreeD> {
    // (`Prefs::from_json` gives the defaults, no presets, for what it can't read)
    let parses = serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| v.get("threeD").cloned())
        .is_some_and(|page| page.get("viewPresets").is_some_and(Value::is_array) && serde_json::from_value::<ThreeD>(page).is_ok());
    parses.then(|| Prefs::from_json(text).three_d)
}

/// Give `prefs` the preset list of settings file text `text`, and the larger next preset id.
/// Nothing changes when its presets can't be read. True when something changed.
pub(crate) fn take_saved_presets(prefs: &mut Prefs, text: &str) -> bool {
    let Some(saved) = saved_three_d(text) else { return false };
    let now = &mut prefs.three_d;
    let next = now.view_preset_next_id.max(saved.view_preset_next_id);
    let changed = now.view_presets != saved.view_presets || now.view_preset_next_id != next;
    now.view_presets = saved.view_presets;
    now.view_preset_next_id = next;
    changed
}

/// Take the preset list and the next preset id from the settings file: another running copy of
/// the app may have saved, renamed or deleted presets since this one read it. The other settings
/// stay as they are, and so do the presets when there is no file or its presets don't parse.
/// A changed list shows in the views at once: a pane on a preset deleted there goes to Default,
/// or keeps the angle it moved to as its Custom view ([`keep_moved_view`]), and a replaced angle
/// is taken over.
fn reload_presets(s: &mut Session) {
    let Some(text) = s.config.as_ref().and_then(|c| c.read(PREFS_FILE)) else { return };
    if take_saved_presets(&mut s.prefs, &text) {
        s.prefs_revision += 1;
        drop_unlisted_presets(s);
        fit_bases_to_comps(s);
    }
}

/// Whether the settings file holds a preset called `name`. It joins this copy's list, so the Save
/// as Preset dialog offers Replace. No view changes and no preset leaves the list: the next
/// [`reload_presets`] does that.
fn list_saved_preset(s: &mut Session, name: &str) -> bool {
    let Some(text) = s.config.as_ref().and_then(|c| c.read(PREFS_FILE)) else { return false };
    let mut saved = s.prefs.clone();
    take_saved_presets(&mut saved, &text);
    let Some(preset) = saved.three_d.view_presets.into_iter().find(|p| p.name == name) else { return false };
    let id = preset.id;
    match find(s, id) {
        Some(i) => s.prefs.three_d.view_presets[i] = preset,
        None => s.prefs.three_d.view_presets.push(preset),
    }
    s.prefs_revision += 1;
    refresh_preset(s, id);
    true
}

/// Store the presets (and the next preset id).
fn save_presets(s: &mut Session) {
    save_settings(s, |saved, now| {
        saved.three_d.view_presets = now.three_d.view_presets.clone();
        saved.three_d.view_preset_next_id = saved.three_d.view_preset_next_id.max(now.three_d.view_preset_next_id);
    });
}

fn find(s: &Session, id: u32) -> Option<usize> {
    s.prefs.three_d.view_presets.iter().position(|v| v.id == id)
}

fn lock(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "view.lock";
    let cid = comp_id(s, p)?;
    let v = match str_p(p, "view") {
        Some(id) => View3D::from_id(id).ok_or_else(|| bad(CMD, format!("unknown view `{id}`")))?,
        None => view_target(s, cid, p, CMD)?.1,
    };
    let vs = views(s, cid);
    let on = b_p(p, "value").unwrap_or(!vs.is_locked(v));
    vs.set_locked(v, on);
    Ok(json!({"view": v.id(), "locked": on}))
}

/// The toolbar's Axes switch: which axes the X/Y/Z hold-key lock and the move arrows follow.
fn axis_space(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "view.axisSpace";
    let cur = s.prefs.three_d.axis_space.clone();
    let v = match str_p(p, "value") {
        Some(v @ ("world" | "object")) => v.to_string(),
        Some(v) => return Err(bad(CMD, format!("unknown axis space `{v}`: use `world` or `object`"))),
        None => (if cur == "object" { "world" } else { "object" }).to_string(),
    };
    if v != cur {
        s.prefs.three_d.axis_space = v.clone();
        save_settings(s, |saved, now| saved.three_d.axis_space.clone_from(&now.three_d.axis_space));
    }
    Ok(json!({"axisSpace": v}))
}

/// The toolbar's Gizmo switch: whether a selected 3D layer's gizmo moves, rotates or scales it.
fn gizmo_mode(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "view.gizmoMode";
    const MODES: [&str; 3] = ["move", "rotate", "scale"];
    let cur = s.prefs.three_d.gizmo_mode.clone();
    let v = match p.get("value") {
        // Without a value: the next one, move, rotate, scale, move…
        None | Some(Value::Null) => {
            // (`all` is no step of the round: the round starts again at move.)
            let next = MODES.iter().position(|m| *m == cur).map_or(0, |at| (at + 1) % MODES.len());
            MODES.get(next).copied().unwrap_or("move").to_string()
        }
        Some(Value::String(v)) if MODES.contains(&v.as_str()) || v == "all" => v.clone(),
        Some(Value::String(v)) => return Err(bad(CMD, format!("unknown gizmo mode `{v}`: use `move`, `rotate`, `scale` or `all`"))),
        // (A value that is not text, a number say, is not "no value" either.)
        Some(v) => return Err(bad(CMD, format!("unknown gizmo mode {v}: use `move`, `rotate`, `scale` or `all`"))),
    };
    if v != cur {
        s.prefs.three_d.gizmo_mode = v.clone();
        save_settings(s, |saved, now| saved.three_d.gizmo_mode.clone_from(&now.three_d.gizmo_mode));
    }
    Ok(json!({"gizmoMode": v}))
}

/// Preset `id` has a new angle: every comp that has the preset takes it, fitted to its own size.
/// A view the user moved stays where it was put. (A comp out of the project now is refitted when
/// it comes back: [`fit_bases_to_comps`].)
fn refresh_preset(s: &mut Session, id: u32) {
    let Some(preset) = find(s, id).and_then(|i| s.prefs.three_d.view_presets.get(i)).cloned() else { return };
    let v = View3D::Preset(id);
    for (cid, vs) in &mut s.state.views3d {
        if !vs.bases.contains_key(&v) && !(0..4).any(|pos| vs.view_at(pos) == v) {
            continue;
        }
        let Some(comp) = s.project.comp(*cid) else { continue };
        // A view camera equal to the old angle is no move, so it takes the new one too.
        if vs.cams.get(&v).is_some_and(|c| vs.bases.get(&v) == Some(c)) {
            vs.cams.remove(&v);
        }
        vs.bases.insert(v, preset_cam(&preset, comp.width as f64, comp.height as f64));
    }
}

/// Give preset `id`'s view in comp `cid` its saved angle `cam`, wherever it is shown.
fn reset_preset(s: &mut Session, cid: effectcraft_project::ItemId, id: u32, cam: ViewCam) {
    let v = View3D::Preset(id);
    let vs = views(s, cid);
    vs.bases.insert(v, cam);
    vs.cams.remove(&v);
}

/// Picking view `v` of comp `cid` by command (`view.set3DView`, `view.setPaneView`) shows a preset
/// at its saved angle, as its menu row does (`view.applyPreset`): a move of its view is dropped. A
/// comp keeps one camera per view, so every pane showing the preset follows. Any other view, and a
/// preset the settings no longer hold, is left as it is.
pub(super) fn pick(s: &mut Session, cid: effectcraft_project::ItemId, v: View3D) {
    let View3D::Preset(id) = v else { return };
    reload_presets(s);
    let (Some(i), Ok((w, h))) = (find(s, id), comp_wh(s, cid)) else { return };
    let cam = preset_cam(&s.prefs.three_d.view_presets[i], w, h);
    reset_preset(s, cid, id, cam);
}

/// The project changed: each comp's preset angles (`Views3D::bases`) are the presets' cameras at
/// the size the comp has now. A base is built for one comp size, and a comp changes size in
/// several ways (Composition Settings, Scale Composition, a crop, undo and redo), so this runs
/// with every project change ([`Session::bump`]), and when another running copy of the app
/// saved a new angle ([`reload_presets`]). A moved view (`Views3D::cams`) stays where it
/// was put, like a moved built-in view, and so does the start of a pane's Custom view.
pub(crate) fn fit_bases_to_comps(s: &mut Session) {
    for (cid, vs) in s.state.views3d.iter_mut().filter(|(_, vs)| !vs.bases.is_empty()) {
        let Some(comp) = s.project.comp(*cid) else { continue };
        let (w, h) = (comp.width as f64, comp.height as f64);
        for (v, base) in &mut vs.bases {
            if let View3D::Preset(id) = v
                && let Some(preset) = s.prefs.three_d.view_presets.iter().find(|p| p.id == *id)
            {
                // A view camera equal to the preset's angle is no move (`Views3D::is_changed`), so
                // it follows the comp too (`view.set3DViewCamera` naming only the view writes one).
                if vs.cams.get(v) == Some(&*base) {
                    vs.cams.remove(v);
                }
                *base = preset_cam(preset, w, h);
            }
        }
    }
}

/// Show preset `id` at `pos`, going to its saved angle.
fn show_preset(s: &mut Session, cid: effectcraft_project::ItemId, pos: usize, id: u32, cam: ViewCam) {
    reset_preset(s, cid, id, cam);
    switch_view_at(s, cid, pos, View3D::Preset(id));
}

fn apply_preset(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "view.applyPreset";
    let cid = comp_id(s, p)?;
    let id = id_p(p, CMD)?;
    reload_presets(s);
    let i = find(s, id).ok_or_else(|| bad(CMD, format!("no view preset {id}")))?;
    let (w, h) = comp_wh(s, cid)?;
    let cam = preset_cam(&s.prefs.three_d.view_presets[i], w, h);
    let (pos, _) = view_target(s, cid, p, CMD)?;
    show_preset(s, cid, pos, id, cam);
    Ok(json!({"view": View3D::Preset(id).id(), "position": pos}))
}

fn save_preset(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "view.savePreset";
    let cid = comp_id(s, p)?;
    let name = name_p(p, CMD)?;
    let replace = b_p(p, "replace").unwrap_or(false);
    let (w, h) = comp_wh(s, cid)?;
    let (pos, shown) = view_target(s, cid, p, CMD)?;
    let cam = if shown == View3D::ActiveCamera {
        let t = s.state.times.get(&cid).copied().unwrap_or(Tick::ZERO);
        active_view_cam(s, cid, pos, t)?
    } else {
        views(s, cid).cam(shown, w, h)
    };
    // A refused save takes nothing off the screen: the angle is there for the Replace that
    // follows. So a name another running copy has saved is refused before the reload.
    if !replace && list_saved_preset(s, name) {
        return Err(bad(CMD, format!("a preset named “{name}” exists")));
    }
    // A session without a settings store holds none of a project's presets and drops none.
    let held = matches!(shown, View3D::Preset(old) if find(s, old).is_some());
    reload_presets(s);
    // The pane's preset was deleted by another running copy: the reload took the pane off it.
    let dropped = held && matches!(shown, View3D::Preset(old) if find(s, old).is_none());
    let existing = s.prefs.three_d.view_presets.iter().position(|v| v.name == name);
    let id = match existing {
        Some(_) if !replace => return Err(bad(CMD, format!("a preset named “{name}” exists"))),
        Some(i) => {
            let id = s.prefs.three_d.view_presets[i].id;
            let preset = preset_from_cam(id, name, &cam, w, h);
            check_preset(&preset, CMD)?;
            s.prefs.three_d.view_presets[i] = preset;
            id
        }
        None => {
            // Never an id a preset had before: views in other comps and projects name it, also
            // presets a session without the settings does not hold.
            let highest = s.prefs.three_d.view_presets.iter().map(|v| v.id).max().unwrap_or(0).max(highest_named_preset(s));
            let id = s.prefs.three_d.view_preset_next_id.max(highest.saturating_add(1));
            let next = id.checked_add(1).ok_or_else(|| bad(CMD, "no preset id is left"))?;
            let preset = preset_from_cam(id, name, &cam, w, h);
            check_preset(&preset, CMD)?;
            s.prefs.three_d.view_presets.push(preset);
            s.prefs.three_d.view_preset_next_id = next;
            id
        }
    };
    refresh_preset(s, id);
    // `bases` holds the camera as the setting will give it back, so the pane starts unchanged.
    let saved = find(s, id).map(|i| preset_cam(&s.prefs.three_d.view_presets[i], w, h)).unwrap_or(cam);
    // The pane goes on to show the preset when it showed a Custom view ("Save as Preset…"), this
    // preset (saved over itself) or a preset the reload dropped; on the Active Camera, a built-in
    // view or a Custom View 1-3 it keeps showing that.
    if matches!(shown, View3D::Scratch(_)) || shown == View3D::Preset(id) || dropped {
        show_preset(s, cid, pos, id, saved);
    } else {
        reset_preset(s, cid, id, saved);
    }
    save_presets(s);
    Ok(json!({"id": id}))
}

fn update_preset(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "view.updatePreset";
    let cid = comp_id(s, p)?;
    let (w, h) = comp_wh(s, cid)?;
    let (_, shown) = view_target(s, cid, p, CMD)?;
    let View3D::Preset(id) = shown else {
        return Err(bad(CMD, "the view is not a saved preset"));
    };
    reload_presets(s);
    let i = find(s, id).ok_or_else(|| bad(CMD, format!("no view preset {id}")))?;
    let cam = views(s, cid).cam(shown, w, h);
    let name = s.prefs.three_d.view_presets[i].name.clone();
    let preset = preset_from_cam(id, &name, &cam, w, h);
    check_preset(&preset, CMD)?;
    s.prefs.three_d.view_presets[i] = preset;
    refresh_preset(s, id);
    let vs = views(s, cid);
    vs.bases.insert(shown, cam);
    vs.cams.remove(&shown);
    save_presets(s);
    Ok(json!({"id": id}))
}

fn rename_preset(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "view.renamePreset";
    let id = id_p(p, CMD)?;
    let name = name_p(p, CMD)?;
    reload_presets(s);
    let i = find(s, id).ok_or_else(|| bad(CMD, format!("no view preset {id}")))?;
    if s.prefs.three_d.view_presets.iter().any(|v| v.id != id && v.name == name) {
        return Err(bad(CMD, format!("a preset named “{name}” exists")));
    }
    s.prefs.three_d.view_presets[i].name = name.to_string();
    save_presets(s);
    Ok(Value::Null)
}

/// Take preset `id` out of a comp's views: a pane on it shows Default, and what was kept for the
/// preset's view (its cameras, its lock) goes.
fn drop_preset(vs: &mut Views3D, id: u32) {
    let v = View3D::Preset(id);
    for pos in 0..4 {
        if vs.view_at(pos) == v {
            vs.set_view_at(pos, View3D::Default);
        }
    }
    if vs.last == v {
        vs.last = View3D::Default;
    }
    vs.cams.remove(&v);
    vs.bases.remove(&v);
    vs.locks.remove(&v);
}

/// For a preset that is gone without this copy's user deleting it (another running copy did),
/// before [`drop_preset`]: a pane that had moved its view keeps that angle in its own Custom view,
/// as an orbit would give it. A locked Custom view is never written over: that pane goes to
/// Default.
fn keep_moved_view(vs: &mut Views3D, id: u32) {
    let v = View3D::Preset(id);
    if !vs.is_changed(v) {
        return;
    }
    let Some(cam) = vs.cams.get(&v).copied() else { return };
    for pos in 0..4 {
        let own = View3D::Scratch(pos as u8);
        if vs.view_at(pos) == v && !vs.is_locked(own) {
            vs.bases.insert(own, cam);
            vs.cams.insert(own, cam);
            vs.set_view_at(pos, own);
        }
    }
}

/// The highest preset id the views of the open project name (0: none).
fn highest_named_preset(s: &Session) -> u32 {
    s.state
        .views3d
        .values()
        .chain(s.state.views3d_parked.values())
        .flat_map(|vs| vs.panes.iter().chain([&vs.current, &vs.last]).chain(vs.cams.keys()).chain(vs.bases.keys()).chain(vs.locks.keys()))
        .filter_map(|v| match v {
            View3D::Preset(id) => Some(*id),
            _ => None,
        })
        .max()
        .unwrap_or(0)
}

/// [`drop_preset`] for every preset a comp's views name and the settings no longer hold: views
/// read from a file can name one deleted since.
pub(crate) fn drop_missing_presets(s: &mut Session) {
    reload_presets(s);
    // Also when the settings file changed nothing, or there is none.
    drop_unlisted_presets(s);
}

/// [`drop_preset`] for every preset that views name and the list in use does not hold, the views
/// set aside for comps that are out of the project now included. A moved view stays on screen
/// ([`keep_moved_view`]).
fn drop_unlisted_presets(s: &mut Session) {
    let presets = &s.prefs.three_d.view_presets;
    for vs in s.state.views3d.values_mut().chain(s.state.views3d_parked.values_mut()) {
        let missing: BTreeSet<u32> = (0..4)
            .map(|pos| vs.view_at(pos))
            .chain([vs.last])
            .chain(vs.cams.keys().chain(vs.bases.keys()).chain(vs.locks.keys()).copied())
            .filter_map(|v| match v {
                View3D::Preset(id) if !presets.iter().any(|p| p.id == id) => Some(id),
                _ => None,
            })
            .collect();
        for id in missing {
            keep_moved_view(vs, id);
            drop_preset(vs, id);
        }
    }
}

fn delete_preset(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "view.deletePreset";
    let id = id_p(p, CMD)?;
    reload_presets(s);
    let i = find(s, id).ok_or_else(|| bad(CMD, format!("no view preset {id}")))?;
    s.prefs.three_d.view_presets.remove(i);
    // Also the views set aside for comps that are out of the project now.
    for vs in s.state.views3d.values_mut().chain(s.state.views3d_parked.values_mut()) {
        drop_preset(vs, id);
    }
    save_presets(s);
    Ok(Value::Null)
}

fn list(s: &mut Session, _p: &Value) -> Result<Value> {
    reload_presets(s);
    Ok(json!(s.prefs.three_d.view_presets.iter().map(|v| json!({"id": v.id, "name": v.name})).collect::<Vec<_>>()))
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!("view.lock", "Lock 3D View", [], None, "{view?, position?: 0..3, value?: bool (toggles without it), comp?} → {view, locked}", has_comp, lock),
        cmd!("view.axisSpace", "Axes: World / Object", [], None, "{value?: \"world\"|\"object\" (toggles without it)} → {axisSpace}", always, axis_space),
        cmd!(
            "view.gizmoMode",
            "3D Gizmo: Move / Rotate / Scale",
            [],
            None,
            "{value?: \"move\"|\"rotate\"|\"scale\"|\"all\" (the next of the first three without it)} → {gizmoMode}",
            always,
            gizmo_mode
        ),
        cmd!("view.applyPreset", "Apply View Preset", [], None, "{id, position?: 0..3, comp?} → {view, position}", has_comp, apply_preset),
        cmd!("view.savePreset", "Save View Preset", [], None, "{name, position?: 0..3, replace?: bool, comp?} → {id}", has_comp, save_preset),
        cmd!("view.updatePreset", "Update View Preset", [], None, "{position?: 0..3, comp?} → {id}", has_comp, update_preset),
        cmd!("view.renamePreset", "Rename View Preset", [], None, "{id, name}", always, rename_preset),
        cmd!("view.deletePreset", "Delete View Preset", [], None, "{id}", always, delete_preset),
        query!("view.presets", "View Presets", "{} → [{id, name}] in saved order", list),
    ]
}
