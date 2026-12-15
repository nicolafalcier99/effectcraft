//! Craft Link: compositions dragged OUT of the window, like an After Effects comp dragged from
//! the Project panel into Premiere Pro.
//!
//! A plain drag of comp item(s) in the Project panel behaves as before while the pointer stays in
//! the window. When the pointer leaves the window with the button still held, [`watch`] writes one
//! `.craftlink` file per comp (engine `link.copyComposition`, else `link.exportLinkFile` per comp)
//! and posts their paths as a request. The desktop app (which may talk to the window system) takes
//! the request with [`pending`] each frame and starts the system drag with those FILES, then calls
//! [`started`] or [`failed`]. FilmCraft (or Finder) receives the drop as files.
//!
//! The system drag takes the mouse from the window, so the window never sees the button go up:
//! [`release_after_drag`] (from the app's raw-input hook) adds that release once, so egui does not
//! keep a stuck press.
//!
//! The state lives in the egui context's temporary data, so tests drive it with a bare context.

use std::path::PathBuf;

use egui::{Context, Event, Id, PointerButton, Pos2, RawInput};
use serde_json::{Value, json};

use crate::EffectcraftApp;
use crate::panels::DragPayload;
use effectcraft_engine::project::{ItemId, ItemKind};

/// Where an outward drag is.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Phase {
    /// No drag out: the Project panel's own drag (if any) is still in the window.
    #[default]
    Idle,
    /// Link files written; waiting for the app to start the system drag.
    Pending(Vec<PathBuf>),
    /// The system drag runs; the window owes egui a button release.
    Started,
    /// Nothing to drag out this time (not a comp, or the files could not be written); back to
    /// [`Phase::Idle`] when the button goes up.
    Declined,
}

fn key() -> Id {
    Id::unique("craft_link_drag_out")
}

/// The current phase.
pub fn phase(ctx: &Context) -> Phase {
    ctx.data(|d| d.get_temp::<Phase>(key())).unwrap_or_default()
}

fn set_phase(ctx: &Context, phase: Phase) {
    ctx.data_mut(|d| d.insert_temp(key(), phase));
}

/// The files the app should drag out now, if a drag left the window.
pub fn pending(ctx: &Context) -> Option<Vec<PathBuf>> {
    match phase(ctx) {
        Phase::Pending(files) => Some(files),
        _ => None,
    }
}

/// The app started the system drag: the Project panel's own drag ends (nothing is dropped in
/// this window) and the next input gets the release the window will not see.
pub fn started(ctx: &Context) {
    egui::DragAndDrop::clear_payload(ctx);
    set_phase(ctx, Phase::Started);
}

/// The system drag could not start: the panel's drag goes on in the window; `error` is shown.
pub fn failed(app: &mut EffectcraftApp, ctx: &Context, error: &str) {
    app.ui.status = format!("Craft Link: cannot drag out of the window: {error}");
    set_phase(ctx, Phase::Declined);
}

/// Whether the pointer is out of `window` while the primary button is held (`latest`: the last
/// position egui knows; `hover`: none once the pointer left the window).
pub fn left_window(window: egui::Rect, primary_down: bool, latest: Option<Pos2>, hover: Option<Pos2>) -> bool {
    primary_down && (hover.is_none() || latest.is_some_and(|p| !window.contains(p)))
}

/// The compositions a drag of `dragged` carries: the selected comps when `dragged` is selected,
/// else `dragged` alone when it is a comp. Empty: not a comp drag.
pub fn comps_of_drag(app: &EffectcraftApp, dragged: ItemId) -> Vec<u64> {
    let project = &app.session.project;
    let is_comp = |i: &ItemId| project.item(*i).is_some_and(|it| matches!(it.kind, ItemKind::Comp(_)));
    let selection = &app.session.state.project_selection;
    if selection.contains(&dragged) {
        selection.iter().filter(|i| is_comp(i)).map(|i| i.0).collect()
    } else if is_comp(&dragged) {
        vec![dragged.0]
    } else {
        Vec::new()
    }
}

/// The paths of an answer: `files` (`link.copyComposition`) or `path` (`link.exportLinkFile`).
pub fn answer_paths(answer: &Value) -> Vec<PathBuf> {
    let mut paths = crate::craft_link_clipboard::paths_of(answer);
    if paths.is_empty()
        && let Some(p) = answer.get("path").and_then(Value::as_str)
    {
        paths.push(PathBuf::from(p));
    }
    paths
}

/// Write the link files for `comps`: one `link.copyComposition` call, else (that command missing
/// or refusing) `link.exportLinkFile` for each comp. Through the engine itself, not the menu path:
/// a drag must not put the files on the system clipboard (that is Copy's job). `items` names the
/// comps explicitly, so a dragged comp that is not selected is still copied.
fn write_link_files(app: &mut EffectcraftApp, comps: &[u64]) -> Result<Vec<PathBuf>, String> {
    if let Ok(answer) = app.session.execute("link.copyComposition", json!({"items": comps})) {
        let paths = answer_paths(&answer);
        if !paths.is_empty() {
            return Ok(paths);
        }
    }
    let mut paths = Vec::new();
    for comp in comps {
        let answer = app.session.execute("link.exportLinkFile", json!({"comp": comp})).map_err(|e| e.to_string())?;
        paths.extend(answer_paths(&answer));
    }
    if paths.is_empty() { Err("no link file was written".to_string()) } else { Ok(paths) }
}

/// Call once per frame from the Project panel: turns a comp drag that leaves the window into a
/// request for the app (see the module docs). Inside the window nothing changes.
pub(crate) fn watch(app: &mut EffectcraftApp, ctx: &Context) {
    let (primary_down, latest, hover) = ctx.input(|i| (i.pointer.primary_down(), i.pointer.latest_pos(), i.pointer.hover_pos()));
    let current = phase(ctx);
    if !primary_down {
        // The button went up: a drag that never left (or was declined) is over. `Started`
        // waits for its release in `release_after_drag`.
        if matches!(current, Phase::Pending(_) | Phase::Declined) {
            set_phase(ctx, Phase::Idle);
        }
        return;
    }
    if current != Phase::Idle {
        return;
    }
    let Some(dragged) = egui::DragAndDrop::payload::<DragPayload>(ctx).and_then(|p| match *p {
        DragPayload::Item(i) => Some(ItemId(i)),
        _ => None,
    }) else {
        return;
    };
    if !left_window(ctx.content_rect(), primary_down, latest, hover) {
        return;
    }
    let comps = comps_of_drag(app, dragged);
    if comps.is_empty() {
        set_phase(ctx, Phase::Declined);
        return;
    }
    match write_link_files(app, &comps) {
        Ok(files) => set_phase(ctx, Phase::Pending(files)),
        Err(e) => {
            app.ui.status = format!("Craft Link: {e}");
            set_phase(ctx, Phase::Declined);
        }
    }
}

/// From the app's raw-input hook: after the system drag started, give egui the button release
/// the window did not get (once), at the last pointer position.
pub fn release_after_drag(ctx: &Context, raw: &mut RawInput) {
    if phase(ctx) != Phase::Started {
        return;
    }
    let (pos, modifiers) = ctx.input(|i| (i.pointer.latest_pos().unwrap_or(Pos2::ZERO), i.modifiers));
    raw.events.push(Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers });
    raw.events.push(Event::PointerGone);
    set_phase(ctx, Phase::Idle);
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Rect, pos2};

    fn window() -> Rect {
        Rect::from_min_max(pos2(0.0, 0.0), pos2(800.0, 600.0))
    }

    #[test]
    fn inside_the_window_is_not_a_drag_out() {
        assert!(!left_window(window(), true, Some(pos2(10.0, 10.0)), Some(pos2(10.0, 10.0))));
    }

    #[test]
    fn outside_or_gone_with_the_button_held_is_a_drag_out() {
        assert!(left_window(window(), true, Some(pos2(-5.0, 10.0)), Some(pos2(-5.0, 10.0))));
        assert!(left_window(window(), true, Some(pos2(10.0, 10.0)), None));
    }

    #[test]
    fn without_the_button_it_is_never_a_drag_out() {
        assert!(!left_window(window(), false, Some(pos2(-5.0, 10.0)), None));
    }

    #[test]
    fn answer_paths_reads_files_then_path() {
        assert_eq!(answer_paths(&json!({"files": ["/a/x.craftlink", "/a/y.craftlink"]})).len(), 2);
        assert_eq!(answer_paths(&json!({"path": "/a/x.craftlink"})), vec![PathBuf::from("/a/x.craftlink")]);
        assert!(answer_paths(&json!({})).is_empty());
    }

    #[test]
    fn a_started_drag_releases_the_button_once() {
        let ctx = Context::default();
        egui::DragAndDrop::set_payload(&ctx, DragPayload::Item(7));
        set_phase(&ctx, Phase::Pending(vec![PathBuf::from("/a/x.craftlink")]));
        assert_eq!(pending(&ctx), Some(vec![PathBuf::from("/a/x.craftlink")]));
        started(&ctx);
        assert!(egui::DragAndDrop::payload::<DragPayload>(&ctx).is_none());
        assert!(pending(&ctx).is_none());
        let mut raw = RawInput::default();
        release_after_drag(&ctx, &mut raw);
        assert!(raw.events.iter().any(|e| matches!(e, Event::PointerButton { pressed: false, button: PointerButton::Primary, .. })));
        assert_eq!(phase(&ctx), Phase::Idle);
        let mut again = RawInput::default();
        release_after_drag(&ctx, &mut again);
        assert!(again.events.is_empty());
    }
}
