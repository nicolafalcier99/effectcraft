//! Craft Link coming in from outside the window: FilmCraft sequences dropped or pasted.
//!
//! - A `.craftlink` file dropped or pasted imports as linked footage (the import every media file
//!   takes); on a composition (its Timeline or its viewer) it also becomes a layer at the current
//!   time. Drops of these already go through `file.import` in `prefs_live::dropped_files`. From
//!   the Media Browser or File ▸ Import Recent they import in the background too
//!   ([`import_from_window`]).
//! - A FilmCraft project (`.fcproj`) dropped, pasted, or imported from the Media Browser or
//!   File ▸ Import Recent ([`import_from_window`]) opens Import FilmCraft Sequence
//!   (`panels::craft_link`) on it, so the user picks the sequences; dropped or pasted on a
//!   composition, the sequences picked also become layers of it at the current time
//!   (`link.placeLinked`) once the import is done (the dialog closes by itself). One project at a
//!   time: the dialog shows one.
//!
//! Paste (Cmd+V, Edit ▸ Paste) reads the system clipboard's FILES through
//! [`crate::craft_link_clipboard`]. The rule: when the system clipboard holds at least one
//! `.craftlink` or `.fcproj` file, Paste brings those in and the in-app clipboard (layers,
//! keyframes, effects) is not pasted; otherwise Paste does what it always did. A copy in the app
//! replaces the system clipboard with text (`menus::frontend`), so files found there were copied
//! after anything copied in the app: the newest copy wins, as for SVG markup. Where it lands
//! follows the focused panel: Timeline, Composition or an extra viewer = the active composition too; any other
//! panel = the Project panel only. Other files on the clipboard (a movie, a still) are left out
//! and the status line says how many. A link file to one of THIS app's compositions (what Copy in
//! the Project panel puts there) is left to the usual paste: it is not footage from FilmCraft.
//! Dropped, it is left out with a note, which tells a composition of the open project from one of
//! another EffectCraft project. Paste leaves the system clipboard alone behind a dialog, for
//! agents and control requests, and in the frame of an in-app copy ([`paste_if_allowed`]).

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::EffectcraftApp;
use crate::craft_link_clipboard::{FileClipboard, clipboard_files};
use crate::dock::PanelKind;

const PLACE: &str = "link.placeLinked";

/// Where linked sequences go besides the Project panel: a composition, at the current time.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Place {
    pub comp: u64,
    /// The point in the composition a drop on its viewer aimed at.
    pub position: Option<[f64; 2]>,
}

/// Whether the link file at `path` points at an EffectCraft composition (`"app": "effectcraft"`):
/// what Copy in this app's Project panel puts on the clipboard. Pasted back here it is not linked
/// footage (the composition is in a project already); the usual paste runs. A file that cannot be
/// read is not one: the import says what is wrong with it.
fn links_effectcraft(path: &Path) -> bool {
    own_app_link(path).is_some()
}

/// The content of the link file at `path`, when it points at an EffectCraft composition.
fn own_app_link(path: &Path) -> Option<Value> {
    use std::io::Read as _;
    // A pipe or a device named `x.craftlink` could block the frame: regular, small files only.
    if !std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() <= 64 * 1024) {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(64 * 1024).read_to_end(&mut bytes).ok()?;
    serde_json::from_slice::<Value>(&bytes).ok().filter(|v| v.get("app").and_then(Value::as_str).is_some_and(|a| a.eq_ignore_ascii_case("effectcraft")))
}

/// `path` with `.` and `..` worked out by name, as a link file's project path is read.
fn by_name(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// Whether `linked` (a link file's project) is the open project saved at `own`.
fn is_open_project(linked: &Path, own: Option<&str>) -> bool {
    let Some(own) = own.and_then(|p| std::path::absolute(p).ok()) else { return false };
    let (linked, own) = (by_name(linked), by_name(&own));
    // A link is a file from anywhere: a network path it names is not looked at.
    let network = linked.to_string_lossy().starts_with(r"\\") || linked.to_string_lossy().starts_with("//");
    linked == own || (!network && std::fs::canonicalize(&linked).ok().is_some_and(|l| std::fs::canonicalize(&own).ok() == Some(l)))
}

/// Take the Craft Link files to EffectCraft compositions out of a drop: how many point into the
/// open project (saved at `own`), and the projects the others point into.
pub fn take_own_links(paths: &mut Vec<String>, own: Option<&str>) -> (usize, Vec<String>) {
    let (mut here, mut elsewhere) = (0, Vec::new());
    paths.retain(|p| {
        let p = Path::new(p);
        if !crate::craft_link_clipboard::is_link_file(p) {
            return true;
        }
        let Some(link) = own_app_link(p) else { return true };
        let project = link.get("project").and_then(Value::as_str).unwrap_or_default();
        let project = p.parent().map_or_else(|| PathBuf::from(project), |dir| dir.join(project));
        if is_open_project(&project, own) {
            here += 1;
        } else {
            elsewhere.push(by_name(&project).to_string_lossy().into_owned());
        }
        false
    });
    (here, elsewhere)
}

/// Whether `path` names a FilmCraft project (`.fcproj`, any case).
pub fn is_filmcraft_project(path: &Path) -> bool {
    path.extension().and_then(std::ffi::OsStr::to_str).is_some_and(|e| e.eq_ignore_ascii_case("fcproj"))
}

/// The footage items a `link.importSequence` answer stands for: the ones it made, then the ones
/// the project already linked (`existing`), each once.
pub fn linked_items(result: &Value) -> Vec<u64> {
    let mut out: Vec<u64> = Vec::new();
    for key in ["items", "existing"] {
        for id in result.get(key).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_u64) {
            if !out.contains(&id) {
                out.push(id);
            }
        }
    }
    out
}

/// Open Import FilmCraft Sequence on `path`; `place` makes the sequences picked layers too.
pub fn open_for(app: &mut EffectcraftApp, path: &str, place: Option<Place>) {
    super::craft_link::open(app, path);
    app.dialog_state.craft_link.place = place;
}

/// The dialog is closing (`panels::craft_link::finish`): when it was opened for a composition and
/// its import came in whole, put what it linked into that composition.
pub fn place_after_import(app: &mut EffectcraftApp, ctx: &egui::Context, d: &super::craft_link::ImportState) {
    let Some(place) = &d.place else { return };
    if d.linked.is_empty() {
        return;
    }
    let mut params = json!({"comp": place.comp, "items": d.linked});
    if let Some(p) = place.position {
        params["position"] = json!(p);
    }
    match crate::menus::run_engine(app, ctx, PLACE, params) {
        Ok(r) => {
            let left: Vec<&str> = r.get("errors").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
            if !left.is_empty() {
                app.ui.status = crate::i18n::tr_args("Some linked sequences were not placed: {}", &[&left.join("; ")]);
            }
        }
        Err(e) => app.ui.status = crate::i18n::tr_args("The linked sequences were not placed: {}", &[&e]),
    }
}

/// Take the FilmCraft projects out of a drop's files (`rest`, absolute paths) and open the dialog
/// on the first; `place` is where its sequences go besides the Project panel. Returns what to say
/// about the ones left out.
pub fn take_filmcraft_drop(app: &mut EffectcraftApp, rest: &mut Vec<String>, place: Option<Place>) -> Vec<String> {
    let (projects, others): (Vec<String>, Vec<String>) = std::mem::take(rest).into_iter().partition(|p| is_filmcraft_project(Path::new(p)));
    *rest = others;
    open_first(app, &projects, place)
}

/// Media Browser ▸ Import and File ▸ Import Recent in the window: a FilmCraft project among the
/// files opens Import FilmCraft Sequence, as a drop does (the engine command alone would link every
/// sequence at once, on the interface thread); `addToComp` puts the sequences picked into the active
/// composition too. The other files run command `id` as usual. With no FilmCraft project but a
/// `.craftlink` file, the files import in the background ([`import_links`]). `None` with neither:
/// the command runs whole.
pub(crate) fn import_from_window(app: &mut EffectcraftApp, ctx: &egui::Context, id: &str, params: &Value) -> Option<Result<Value, String>> {
    let mut rest: Vec<String> = match params.get("paths").or_else(|| params.get("path")) {
        Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
        Some(Value::String(one)) => vec![one.clone()],
        // Import Recent names its file by index (the first without one).
        _ if id == "file.importRecent" => {
            let index = params.get("index").and_then(Value::as_u64).map_or(Some(0), |i| usize::try_from(i).ok());
            index.and_then(|i| app.session.prefs.recent_footage.get(i)).cloned().into_iter().collect()
        }
        _ => return None,
    };
    if !rest.iter().any(|p| is_filmcraft_project(Path::new(p))) {
        return import_links(app, ctx, id, params, &rest);
    }
    let add = params.get("addToComp").and_then(Value::as_bool).unwrap_or(false);
    let position = params.get("position").and_then(|v| serde_json::from_value(v.clone()).ok());
    let place = app.session.active_comp_id().filter(|_| add).map(|comp| Place { comp: comp.0, position });
    let notes = take_filmcraft_drop(app, &mut rest, place);
    let answer = if !rest.is_empty() {
        let mut others = params.clone();
        if let Some(o) = others.as_object_mut() {
            o.remove("path");
            o.insert("paths".into(), json!(rest));
        }
        crate::menus::invoke(app, ctx, id, others)
    } else if app.dialog == Some(crate::Dialog::CraftLinkImport) {
        Ok(json!({"dialog": "craftLinkImport"}))
    } else {
        Ok(Value::Null)
    };
    if !notes.is_empty() {
        app.ui.status = notes.join("; ");
    }
    Some(answer)
}

/// A link file the project does not hold yet is read by starting FilmCraft as a helper, which
/// takes seconds, and the engine commands behind Media Browser ▸ Import and Import Recent read it
/// before they return. With one among `paths` the files go to a background `file.import` instead,
/// as a paste does. `None` without one: command `id` runs as usual.
fn import_links(app: &mut EffectcraftApp, ctx: &egui::Context, id: &str, params: &Value, paths: &[String]) -> Option<Result<Value, String>> {
    if cfg!(target_arch = "wasm32") || !paths.iter().any(|p| crate::craft_link_clipboard::is_link_file(Path::new(p))) {
        return None;
    }
    let mut import = json!({"paths": paths, "background": true});
    // (Import Recent's `index` is the recent file's, not a layer's.)
    let browser = id == "mediaBrowser.import";
    let keys: &[&str] = if browser { &["addToComp", "index", "time", "position", "skipImported"] } else { &["skipImported"] };
    for key in keys {
        if let Some(value) = params.get(*key) {
            import[*key] = value.clone();
        }
    }
    if browser {
        // The Media Browser's own default: a numbered still brings its sequence.
        import["sequence"] = json!(params.get("sequence").and_then(Value::as_bool).unwrap_or(true));
    }
    Some(crate::menus::invoke(app, ctx, "file.import", import))
}

/// Open the dialog on the first of `projects`, unless another dialog is up. What to say about the
/// projects not opened.
fn open_first(app: &mut EffectcraftApp, projects: &[String], place: Option<Place>) -> Vec<String> {
    let Some(first) = projects.first() else { return Vec::new() };
    let mut notes = Vec::new();
    if app.dialog.is_some() {
        notes.push(crate::i18n::tr_args("Skipped {} FilmCraft project(s) while a dialog is open; bring them in again after it", &[&projects.len()]));
        return notes;
    }
    open_for(app, first, place);
    if projects.len() > 1 {
        notes.push(crate::i18n::tr_args("Only one FilmCraft project at a time; skipped {} more", &[&(projects.len() - 1)]));
    }
    notes
}

/// Where a drop lands besides the Project panel: the active composition when the files fell on
/// its Timeline (`over_timeline`) or its viewer (`viewer_point`, the point in the composition),
/// and the drop opens no project.
pub fn drop_place(app: &EffectcraftApp, over_timeline: bool, viewer_point: Option<[f64; 2]>, has_project: bool) -> Option<Place> {
    if has_project || !(over_timeline || viewer_point.is_some()) {
        return None;
    }
    let comp = app.session.active_comp_id()?.0;
    Some(Place { comp, position: if over_timeline { None } else { viewer_point } })
}

/// The drop place from the pointer, as `prefs_live::dropped_files` reads it: over the Timeline
/// panel (or handed over by a floating Timeline window), else over the viewer.
pub fn drop_place_at_pointer(app: &EffectcraftApp, ctx: &egui::Context, handed_by_a_floating_window: bool, has_project: bool) -> Option<Place> {
    let rect_of = |id: &str| {
        app.auto.elements.iter().find(|e| e.id == id).map(|e| egui::Rect::from_min_size(egui::pos2(e.rect[0], e.rect[1]), egui::vec2(e.rect[2], e.rect[3])))
    };
    let pointer = ctx.input(|i| i.pointer.hover_pos());
    let over_timeline = handed_by_a_floating_window || pointer.is_some_and(|p| rect_of("panel.Timeline").is_some_and(|r| r.contains(p)));
    let viewer_point = if over_timeline {
        None
    } else {
        pointer.filter(|p| rect_of("viewer.area").is_some_and(|v| v.contains(*p))).and_then(|p| super::viewer::screen_to_comp(ctx, p))
    };
    drop_place(app, over_timeline, viewer_point, has_project)
}

/// Where a paste lands besides the Project panel: the active composition when its Timeline or one
/// of its viewers has the focus.
pub fn paste_place(app: &EffectcraftApp) -> Option<Place> {
    if !matches!(app.ui.focused, PanelKind::Timeline | PanelKind::Composition | PanelKind::Viewer(_)) {
        return None;
    }
    Some(Place { comp: app.session.active_comp_id()?.0, position: None })
}

/// Whether `clipboard` holds what [`paste`] brings in: a Craft Link file that is not a link to
/// one of this app's compositions, or a FilmCraft project, with a full path.
pub fn has_pasteable(clipboard: &mut dyn FileClipboard) -> bool {
    let Ok((links, other)) = clipboard_files(clipboard) else { return false };
    links.iter().any(|p| p.is_absolute() && !links_effectcraft(p)) || other.iter().any(|p| p.is_absolute() && is_filmcraft_project(p))
}

thread_local! {
    /// The clipboard stamp last read and whether the clipboard held something to paste then.
    static PASTE_READY: std::cell::Cell<Option<(i64, bool)>> = const { std::cell::Cell::new(None) };
}

/// Whether Edit ▸ Paste has Craft Link files or FilmCraft projects to bring in (so the item is
/// enabled). This matters for the key: with only FILES on the clipboard the window sends no paste
/// event for Cmd+V (egui-winit makes one from clipboard text only), so Cmd+V reaches the paste
/// only as the native menu's key equivalent, which a disabled item lets through. The clipboard is
/// read again only when the host's stamp ([`crate::hooks::Hooks::clipboard_stamp`]) changes;
/// without a stamp, `false`.
pub fn paste_ready(app: &EffectcraftApp) -> bool {
    paste_ready_with(app, crate::craft_link_clipboard::app_clipboard)
}

/// [`paste_ready`] with the clipboard opened by `open` (when the stamp changed).
pub fn paste_ready_with(app: &EffectcraftApp, open: impl FnOnce() -> Box<dyn FileClipboard>) -> bool {
    // Behind an open dialog nothing is brought in.
    if app.session.state.text_edit.is_some() || super::precomp::modal_open(app) {
        return false;
    }
    let Some(stamp) = app.hooks.clipboard_stamp.as_ref().map(|f| f()) else { return false };
    if let Some((seen, ready)) = PASTE_READY.with(std::cell::Cell::get)
        && seen == stamp
    {
        return ready;
    }
    let ready = has_pasteable(&mut *open());
    PASTE_READY.with(|c| c.set(Some((stamp, ready))));
    ready
}

/// Set in the context while a control request runs Paste: the system clipboard is not read.
pub(crate) fn in_app_only() -> egui::Id {
    egui::Id::unique("craft-link-paste-in-app-only")
}

/// [`paste`] when this Paste may read the system clipboard at all (`open`ed only then). `None`
/// while text is edited or a dialog is open, for an agent's request or input and a control
/// request, and in the frame of an in-app copy, which the system clipboard does not hold yet.
pub(crate) fn paste_if_allowed(app: &mut EffectcraftApp, ctx: &egui::Context, open: impl FnOnce() -> Box<dyn FileClipboard>) -> Option<Result<Value, String>> {
    if app.session.state.text_edit.is_some()
        || app.session.command_gate.is_some()
        || ctx.data(|d| d.get_temp::<bool>(in_app_only())).unwrap_or(false)
        || app.clipboard_copy_frame == Some(ctx.cumulative_frame_nr())
        || super::precomp::modal_open(app)
    {
        return None;
    }
    paste(app, ctx, &mut *open())
}

/// Edit ▸ Paste with Craft Link files or FilmCraft projects on `clipboard` (see the module's
/// rule). `None` when it holds neither (or cannot be read): the usual paste runs.
pub fn paste(app: &mut EffectcraftApp, ctx: &egui::Context, clipboard: &mut dyn FileClipboard) -> Option<Result<Value, String>> {
    let (links, other) = clipboard_files(clipboard).ok()?;
    let (projects, rest): (Vec<PathBuf>, Vec<PathBuf>) = other.into_iter().partition(|p| is_filmcraft_project(p));
    // Only files with a full path can be imported.
    let usable = |list: Vec<PathBuf>| -> Vec<String> { list.into_iter().filter(|p| p.is_absolute()).map(|p| p.to_string_lossy().into_owned()).collect() };
    let links: Vec<PathBuf> = links.into_iter().filter(|p| !links_effectcraft(p)).collect();
    let (links, projects) = (usable(links), usable(projects));
    if links.is_empty() && projects.is_empty() {
        return None;
    }
    let place = paste_place(app);
    let mut notes = Vec::new();
    if !rest.is_empty() {
        notes.push(crate::i18n::tr_args("Pasted only the Craft Link files; skipped {} other file(s)", &[&rest.len()]));
    }
    let mut answer = Ok(Value::Null);
    if !links.is_empty() {
        let params = json!({"paths": links, "addToComp": place.is_some(), "background": true});
        answer = crate::menus::invoke(app, ctx, "file.import", params);
    }
    notes.extend(open_first(app, &projects, place));
    if !projects.is_empty() && app.dialog == Some(crate::Dialog::CraftLinkImport) && answer.as_ref().is_ok_and(Value::is_null) {
        answer = Ok(json!({"dialog": "craftLinkImport"}));
    }
    if !notes.is_empty() {
        app.ui.status = notes.join("; ");
    }
    Some(answer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::craft_link_clipboard::FakeClipboard;

    fn app_with_comp() -> (EffectcraftApp, u64) {
        let mut s = effectcraft_engine::Session::default();
        s.execute("comp.new", json!({"name": "Main", "width": 64, "height": 36, "duration": 2})).unwrap();
        let comp = s.active_comp_id().unwrap().0;
        (EffectcraftApp::new(s), comp)
    }

    fn clip(paths: &[&str]) -> FakeClipboard {
        FakeClipboard { paths: paths.iter().map(PathBuf::from).collect(), ..FakeClipboard::default() }
    }

    #[test]
    fn a_dropped_filmcraft_project_opens_the_dialog_and_leaves_the_other_files_to_the_import() {
        let (mut app, comp) = app_with_comp();
        let mut rest = vec!["/m/Edit.FCPROJ".to_string(), "/m/clip.mov".to_string(), "/m/Seq.craftlink".to_string(), "/m/Other.fcproj".to_string()];
        let place = drop_place(&app, true, None, false);
        let notes = take_filmcraft_drop(&mut app, &mut rest, place);
        assert_eq!(rest, ["/m/clip.mov", "/m/Seq.craftlink"], "media and link files still import as a drop");
        assert_eq!(app.dialog, Some(crate::Dialog::CraftLinkImport));
        assert_eq!(app.dialog_state.craft_link.path, "/m/Edit.FCPROJ");
        assert_eq!(app.dialog_state.craft_link.place, Some(Place { comp, position: None }));
        assert_eq!(notes.len(), 1, "the second project is said to be skipped");

        // While a dialog is up, a dropped project waits: it is not swapped in under the user.
        let mut again = vec!["/m/Third.fcproj".to_string()];
        assert!(!take_filmcraft_drop(&mut app, &mut again, None).is_empty());
        assert_eq!(app.dialog_state.craft_link.path, "/m/Edit.FCPROJ");
    }

    #[test]
    fn a_drop_lands_in_a_composition_only_on_its_timeline_or_viewer_and_without_a_project() {
        let (app, comp) = app_with_comp();
        assert_eq!(drop_place(&app, false, None, false), None, "the Project panel or elsewhere");
        assert_eq!(drop_place(&app, false, Some([10.0, 5.0]), false), Some(Place { comp, position: Some([10.0, 5.0]) }));
        assert_eq!(drop_place(&app, true, None, true), None, "a project in the drop changes the composition");
        let empty = EffectcraftApp::new(effectcraft_engine::Session::default());
        assert_eq!(drop_place(&empty, true, None, false), None, "no composition open");
    }

    #[test]
    fn paste_takes_link_files_from_the_clipboard_and_leaves_anything_else_to_the_usual_paste() {
        let (mut app, comp) = app_with_comp();
        let ctx = egui::Context::default();
        assert!(paste(&mut app, &ctx, &mut FakeClipboard::default()).is_none(), "no files: the in-app clipboard pastes");
        assert!(paste(&mut app, &ctx, &mut clip(&["/m/clip.mov"])).is_none(), "other files only: the usual paste");
        assert!(paste(&mut app, &ctx, &mut clip(&["relative.fcproj"])).is_none(), "a file without a full path cannot be imported");
        let mut failing = FakeClipboard { fail: Some("busy".into()), ..FakeClipboard::default() };
        assert!(paste(&mut app, &ctx, &mut failing).is_none(), "a clipboard that cannot be read does not block Paste");
        assert!(app.dialog.is_none());

        app.ui.focused = PanelKind::Timeline;
        let r = paste(&mut app, &ctx, &mut clip(&["/m/Edit.fcproj", "/m/still.png"])).expect("a FilmCraft project takes the paste");
        assert_eq!(r, Ok(json!({"dialog": "craftLinkImport"})));
        assert_eq!(app.dialog_state.craft_link.place, Some(Place { comp, position: None }), "pasted in the Timeline: layers too");
        assert!(!app.ui.status.is_empty(), "the skipped still is said");
    }

    /// Cmd+V with only files on the clipboard comes as the menu's key equivalent, so Edit ▸ Paste
    /// is enabled while the clipboard holds a FilmCraft link, in the Project panel too; the
    /// clipboard is read again only when its stamp changes.
    #[test]
    fn paste_is_enabled_while_the_clipboard_holds_filmcraft_links() {
        let (mut app, _) = app_with_comp();
        let paste = effectcraft_engine::menus::MenuEntry {
            label: "Paste".into(),
            command: "edit.paste".into(),
            params: Value::Null,
            shortcut: None,
            alt_shortcuts: vec![],
        };
        let dir = tempfile::tempdir().unwrap();
        let fc = dir.path().join("Edit - Cut.craftlink");
        std::fs::write(&fc, br#"{"craftLink":1,"app":"filmcraft","project":"Edit.fcproj","target":"1","name":"Cut"}"#).unwrap();
        let fc = fc.to_string_lossy().into_owned();
        let with = |paths: Vec<String>| move || -> Box<dyn FileClipboard> { Box::new(clip(&paths.iter().map(String::as_str).collect::<Vec<_>>())) };
        // No stamp from the host: never read.
        assert!(!paste_ready_with(&app, || panic!("read without a stamp")));
        let stamp = std::rc::Rc::new(std::cell::Cell::new(1_i64));
        let shared = stamp.clone();
        app.hooks.clipboard_stamp = Some(Box::new(move || shared.get()));
        assert!(paste_ready_with(&app, with(vec![fc.clone()])));
        assert!(paste_ready_with(&app, || panic!("read again with the same stamp")));
        stamp.set(2);
        assert!(!paste_ready_with(&app, with(vec!["/a/clip.mov".into()])));
        stamp.set(3);
        assert!(paste_ready_with(&app, with(vec![dir.path().join("Edit.fcproj").to_string_lossy().into_owned()])));
        // The menu entry follows it, in the Project panel too, where Paste is otherwise off.
        app.ui.focused = PanelKind::Project;
        assert!(crate::menus::entry_enabled(&app, &paste));
        stamp.set(4);
        PASTE_READY.with(|c| c.set(Some((4, false))));
        assert!(!crate::menus::entry_enabled(&app, &paste));
    }

    #[test]
    fn a_paste_in_the_project_panel_only_links() {
        let (mut app, _) = app_with_comp();
        app.ui.focused = PanelKind::Project;
        assert_eq!(paste_place(&app), None);
        let ctx = egui::Context::default();
        assert!(paste(&mut app, &ctx, &mut clip(&["/m/Edit.fcproj"])).is_some());
        assert_eq!(app.dialog_state.craft_link.place, None);
        // Link files take the paste too (they import as footage), whatever the import then says.
        app.dialog = None;
        assert!(paste(&mut app, &ctx, &mut clip(&["/m/Craft Link/Edit - Main.craftlink"])).is_some());
    }

    #[test]
    fn a_paste_with_an_extra_viewer_focused_lands_in_the_composition() {
        let (mut app, comp) = app_with_comp();
        app.ui.focused = PanelKind::Viewer(1);
        assert_eq!(paste_place(&app), Some(Place { comp, position: None }));
    }

    #[test]
    fn a_filmcraft_project_from_import_recent_or_the_media_browser_lists_its_sequences_first() {
        let ctx = egui::Context::default();
        for (id, params) in [("file.importRecent", json!({"index": 0})), ("mediaBrowser.import", json!({"paths": ["/m/Edit.fcproj"], "addToComp": true}))] {
            let (mut app, comp) = app_with_comp();
            app.session.prefs.recent_footage = vec!["/m/Edit.fcproj".into()];
            let items = app.session.project.items.len();
            assert_eq!(crate::menus::invoke(&mut app, &ctx, id, params), Ok(json!({"dialog": "craftLinkImport"})), "{id}");
            assert_eq!(app.dialog_state.craft_link.path, "/m/Edit.fcproj");
            assert_eq!(app.session.project.items.len(), items, "nothing is added before the choice");
            assert_eq!(app.dialog_state.craft_link.place, (id == "mediaBrowser.import").then_some(Place { comp, position: None }));
        }
    }

    #[test]
    fn a_link_file_from_import_recent_or_the_media_browser_is_read_in_the_background() {
        use std::sync::{Arc, Mutex};
        use std::thread::ThreadId;

        #[derive(Default)]
        struct Probes(Mutex<Vec<ThreadId>>);
        impl effectcraft_engine::Importer for Probes {
            fn probe(&self, path: &str) -> Result<effectcraft_project::Footage, String> {
                self.0.lock().unwrap().push(std::thread::current().id());
                let kind = effectcraft_project::FootageKind::Video;
                Ok(effectcraft_project::Footage { path: path.into(), kind, width: 32, height: 18, has_video: true, ..Default::default() })
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("Edit - Main.craftlink");
        std::fs::write(&link, br#"{"craftLink":1,"app":"filmcraft","project":"Edit.fcproj","target":"1","name":"Main"}"#).unwrap();
        let link = link.to_string_lossy().into_owned();
        let ctx = egui::Context::default();
        for (id, params) in [("file.importRecent", json!({"index": 0})), ("mediaBrowser.import", json!({"paths": [link.clone()], "addToComp": true}))] {
            let (mut app, _) = app_with_comp();
            let probes = Arc::new(Probes::default());
            app.session.importer = Some(probes.clone());
            app.session.prefs.recent_footage = vec![link.clone()];
            let answer = crate::menus::invoke(&mut app, &ctx, id, params).unwrap();
            assert!(answer.get("job").is_some(), "{id}: {answer}");
            app.session.execute("jobs.wait", json!({})).unwrap();
            let threads = probes.0.lock().unwrap();
            assert!(!threads.is_empty() && !threads.contains(&std::thread::current().id()), "{id}: {threads:?}");
        }
    }

    #[test]
    fn a_link_to_one_of_this_apps_compositions_is_left_to_the_usual_paste() {
        let dir = std::env::temp_dir().join(format!("craft-link-in-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let own = dir.join("Graphics - Intro.craftlink");
        std::fs::write(&own, r#"{"craftLink":1,"app":"effectcraft","project":"../Graphics.ecproj","target":"12","name":"Intro"}"#).unwrap();
        let film = dir.join("Edit - Main.craftlink");
        std::fs::write(&film, r#"{"craftLink":1,"app":"filmcraft","project":"../Edit.fcproj","target":"1","name":"Main"}"#).unwrap();
        assert!(links_effectcraft(&own) && !links_effectcraft(&film));
        assert!(!links_effectcraft(&dir.join("missing.craftlink")), "unreadable: the import says why");
        let (mut app, _) = app_with_comp();
        let ctx = egui::Context::default();
        let mut c = FakeClipboard { paths: vec![own.clone()], ..FakeClipboard::default() };
        assert!(paste(&mut app, &ctx, &mut c).is_none());
        // Dropped, it is taken out of the drop; the FilmCraft link and other files stay.
        let mut dropped = vec![own.to_string_lossy().into_owned(), film.to_string_lossy().into_owned(), "/a/clip.mov".to_string()];
        let project = dir.parent().expect("the temporary folder").join("Graphics.ecproj");
        assert_eq!(take_own_links(&mut dropped, project.to_str()), (1, vec![]));
        assert_eq!(dropped.len(), 2);
        assert!(!dropped.iter().any(|p| p.contains("Graphics - Intro")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_link_into_another_project_is_told_apart_from_one_into_the_open_project() {
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("Other - Intro.craftlink");
        std::fs::write(&link, r#"{"craftLink":1,"app":"effectcraft","project":"Other.ecproj","target":"12","name":"Intro"}"#).unwrap();
        let link = link.to_string_lossy().into_owned();
        let own = dir.path().join("Mine.ecproj");
        for own in [None, own.to_str()] {
            let mut dropped = vec![link.clone()];
            let (here, elsewhere) = take_own_links(&mut dropped, own);
            assert_eq!(here, 0, "not in the open project");
            assert!(matches!(elsewhere.as_slice(), [one] if one.ends_with("Other.ecproj")), "{elsewhere:?}");
            assert!(dropped.is_empty());
        }
        assert_eq!(take_own_links(&mut vec![link], dir.path().join("Other.ecproj").to_str()), (1, vec![]));
    }

    #[test]
    fn paste_keeps_off_the_system_clipboard_when_it_may_not_read_it() {
        let (mut app, _) = app_with_comp();
        let ctx = egui::Context::default();
        let unread = || -> Box<dyn FileClipboard> { panic!("the clipboard was read") };

        app.clipboard_copy_frame = Some(ctx.cumulative_frame_nr());
        assert!(paste_if_allowed(&mut app, &ctx, unread).is_none(), "a copy of this frame is not on the clipboard yet");
        app.clipboard_copy_frame = None;

        app.session.command_gate = Some(std::sync::Arc::new(|_: &mut effectcraft_engine::Session, _: &str, _: &Value| Ok(())));
        assert!(paste_if_allowed(&mut app, &ctx, unread).is_none(), "an agent's paste");
        app.session.command_gate = None;

        ctx.data_mut(|d| d.insert_temp(in_app_only(), true));
        assert!(paste_if_allowed(&mut app, &ctx, unread).is_none(), "a control request");
        ctx.data_mut(|d| d.remove_temp::<bool>(in_app_only()));

        app.hooks.clipboard_stamp = Some(Box::new(|| 7_000));
        app.dialog = Some(crate::Dialog::CraftLinkImport);
        assert!(paste_if_allowed(&mut app, &ctx, unread).is_none(), "a dialog is open");
        assert!(!paste_ready_with(&app, unread), "nor is Paste offered behind it");
        app.dialog = None;

        let fc = || -> Box<dyn FileClipboard> { Box::new(clip(&["/m/Edit.fcproj"])) };
        assert!(paste_if_allowed(&mut app, &ctx, fc).is_some(), "the premise: otherwise the project is brought in");
    }

    #[test]
    fn an_agent_is_not_shown_the_sequences_of_a_project_outside_its_folders() {
        let (mut app, _) = app_with_comp();
        let ctx = egui::Context::default();
        app.session.command_gate = Some(std::sync::Arc::new(
            |_: &mut effectcraft_engine::Session, id: &str, _: &Value| {
                if id == "link.listTargets" { Err("outside the agent's folders".to_string()) } else { Ok(()) }
            },
        ));
        assert!(crate::menus::invoke(&mut app, &ctx, "link.importSequence", json!({"project": "/m/Edit.fcproj"})).is_err());
        assert!(app.dialog.is_none(), "no dialog lists it");
    }

    #[test]
    fn the_items_to_place_are_the_new_and_the_already_linked_once_each() {
        assert_eq!(linked_items(&json!({"items": [4, 5], "existing": [2, 4]})), [4, 5, 2]);
        assert!(linked_items(&json!({"errors": ["x"]})).is_empty());
    }

    #[test]
    fn a_finished_import_for_a_composition_places_its_sequences_and_one_without_a_place_does_not() {
        let (mut app, comp) = app_with_comp();
        app.session.execute("comp.new", json!({"name": "Linked", "width": 64, "height": 36, "duration": 2})).unwrap();
        let linked = app.session.active_comp_id().unwrap().0;
        app.session.execute("comp.open", json!({"comp": comp})).unwrap();
        let ctx = egui::Context::default();
        let layers = |app: &EffectcraftApp| app.session.project.comp(effectcraft_engine::project::ItemId(comp)).map_or(0, |c| c.layers.len());
        let mut d = super::super::craft_link::ImportState { linked: vec![linked], ..Default::default() };
        place_after_import(&mut app, &ctx, &d);
        assert_eq!(layers(&app), 0, "opened from the Project panel: footage only");
        d.place = Some(Place { comp, position: None });
        place_after_import(&mut app, &ctx, &d);
        assert_eq!(layers(&app), 1);
    }
}
