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
//! keep a stuck press. The hook speaks for the main window only: a drag that began in a floating
//! panel's own window has its press ended by [`watch`] in that window's next pass.
//!
//! The state lives in the egui context's temporary data, so tests drive it with a bare context.

use std::path::PathBuf;

use egui::{Context, Event, Id, PointerButton, Pos2, RawInput, ViewportId};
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
    /// Link files written; waiting for the app to start the system drag. With the window
    /// (viewport) the drag began in: that one holds the press.
    Pending(ViewportId, Vec<PathBuf>),
    /// The system drag runs; that window owes egui a button release.
    Started(ViewportId),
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
        Phase::Pending(_, files) => Some(files),
        _ => None,
    }
}

/// The app started the system drag: the Project panel's own drag ends (nothing is dropped in
/// this window) and the window the drag began in gets the release it will not see.
pub fn started(ctx: &Context) {
    let Phase::Pending(window, _) = phase(ctx) else {
        return;
    };
    egui::DragAndDrop::clear_payload(ctx);
    set_phase(ctx, Phase::Started(window));
    ctx.request_repaint_of(window);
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
    // A floating window's press: the raw-input hook speaks for the main window only.
    if let Phase::Started(window) = current
        && window != ViewportId::ROOT
    {
        if window == ctx.viewport_id() {
            ctx.input_mut(|i| i.pointer = Default::default());
            ctx.stop_dragging();
            set_phase(ctx, Phase::Idle);
        } else if ctx.input(|i| i.pointer.primary_pressed()) {
            // The panel has left that window since: a new press here starts over.
            set_phase(ctx, Phase::Idle);
        }
        return;
    }
    if !primary_down {
        // The button went up: a drag that never left (or was declined) is over. `Started`
        // waits for its release in `release_after_drag`.
        if matches!(current, Phase::Pending(..) | Phase::Declined) {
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
        Ok(files) => set_phase(ctx, Phase::Pending(ctx.viewport_id(), files)),
        Err(e) => {
            app.ui.status = format!("Craft Link: {e}");
            set_phase(ctx, Phase::Declined);
        }
    }
}

/// From the app's raw-input hook: after the system drag started, give egui the button release
/// the main window did not get (once), at the last pointer position. A drag from another window
/// adds nothing here ([`watch`] ends it there); if that window has closed, the drag is over.
pub fn release_after_drag(ctx: &Context, raw: &mut RawInput) {
    let Phase::Started(window) = phase(ctx) else {
        return;
    };
    if raw.viewport_id != ViewportId::ROOT {
        return;
    }
    if window != ViewportId::ROOT {
        if !raw.viewports.contains_key(&window) {
            set_phase(ctx, Phase::Idle);
        }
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
        set_phase(&ctx, Phase::Pending(ViewportId::ROOT, vec![PathBuf::from("/a/x.craftlink")]));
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

    /// The main window's input, with `others` open beside it.
    fn main_input(others: &[ViewportId]) -> RawInput {
        let mut raw = RawInput::default();
        for other in others {
            raw.viewports.insert(*other, egui::ViewportInfo { parent: Some(ViewportId::ROOT), ..Default::default() });
        }
        raw
    }

    /// One pass of the floating window `child`, with a widget that can be dragged and the
    /// Project panel's `watch`; the widget being dragged in it.
    fn child_pass(app: &mut EffectcraftApp, ctx: &Context, child: ViewportId, events: Vec<Event>) -> Option<Id> {
        let raw = RawInput { viewport_id: child, screen_rect: Some(window()), events, ..main_input(&[child]) };
        let mut dragged = None;
        ctx.run_ui(raw, |ui| {
            ui.interact(Rect::from_min_size(Pos2::ZERO, egui::vec2(100.0, 100.0)), Id::unique("grab"), egui::Sense::drag());
            watch(app, ui.ctx());
            dragged = ui.ctx().dragged_id();
        })
        .textures_delta
        .clear();
        dragged
    }

    #[test]
    fn a_drag_out_of_a_floating_window_ends_the_press_there() {
        let child = ViewportId::from_hash_of("floating");
        let mut app = EffectcraftApp::new(effectcraft_engine::Session::default());
        let ctx = Context::default();
        let down = |ctx: &Context| ctx.input_for(child, |i| i.pointer.primary_down());
        child_pass(&mut app, &ctx, child, vec![]);
        let pos = pos2(10.0, 10.0);
        let press = Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Default::default() };
        child_pass(&mut app, &ctx, child, vec![Event::PointerMoved(pos), press]);
        assert!(child_pass(&mut app, &ctx, child, vec![Event::PointerMoved(pos2(40.0, 40.0))]).is_some() && down(&ctx));
        set_phase(&ctx, Phase::Pending(child, vec![PathBuf::from("/a/x.craftlink")]));
        started(&ctx);

        let mut main = main_input(&[child]);
        release_after_drag(&ctx, &mut main);
        assert!(main.events.is_empty(), "the main window had no press");
        child_pass(&mut app, &ctx, child, vec![]);
        assert!(!down(&ctx));
        assert_eq!(phase(&ctx), Phase::Idle);
        assert!(child_pass(&mut app, &ctx, child, vec![]).is_none());

        // The window closed before its next pass.
        set_phase(&ctx, Phase::Started(child));
        let mut main = main_input(&[]);
        release_after_drag(&ctx, &mut main);
        assert!(main.events.is_empty());
        assert_eq!(phase(&ctx), Phase::Idle);
    }
}
