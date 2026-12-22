//! File ▸ Craft Link: a FilmCraft sequence as footage of this project, and this project's
//! compositions as footage of a FilmCraft timeline, with no render in between (a dynamic link).
//!
//! A linked item is a small `.craftlink` file ([`craft_link::LinkFile`]) that imports like any
//! media file; its frames come from the other application, run as a helper with no window
//! ([`craft_link::client`]). These commands only talk to the helper for the list of sequences;
//! the footage itself is read by the importer the host installs.
//!
//! - `link.listTargets`: the sequences of a FilmCraft project.
//! - `link.importSequence`: one link file per chosen sequence, imported as footage (one undo step).
//! - `link.editOriginal`: open the linked project in FilmCraft.
//! - `link.exportLinkFile`: a link file for one of this project's compositions, for FilmCraft.
//! - `link.copyComposition`: link files for the chosen compositions; the frontend puts the files
//!   on the system clipboard (Edit ▸ Copy as Craft Link, Copy in the Project panel).
//! - `link.status`: whether FilmCraft answers as a helper.

use std::path::{Path, PathBuf};

use craft_link::proto::OPEN_TARGET_ENV;
use craft_link::{App, LinkFile, Stamp, TargetInfo};
use effectcraft_project::{ItemId, ItemKind, LayerSource};
use serde_json::{Value, json};

use super::{CommandSpec, always, b_p, bad, comp_id, str_p};
use crate::{EngineError, Result, Session, cmd, query};

const LIST: &str = "link.listTargets";
const IMPORT: &str = "link.importSequence";
const EDIT: &str = "link.editOriginal";
const EXPORT: &str = "link.exportLinkFile";
const COPY: &str = "link.copyComposition";

/// The folder link files are written to, beside a project file.
const FOLDER: &str = "Craft Link";
/// A link file is a few hundred bytes; the shared crate reads no more than this either.
const MAX_LINK_FILE: u64 = 64 * 1024;
/// The most sequences one import links (each is a file written and a footage item).
const MAX_TARGETS: usize = 500;

fn link_error(e: craft_link::LinkError) -> EngineError {
    EngineError::Other(e.to_string())
}

/// `path` as the session's file services make it absolute (against the working folder).
fn absolute(s: &Session, path: &str) -> PathBuf {
    PathBuf::from(s.services.full_path(path).unwrap_or_else(|| path.to_string()))
}

/// `path` as text for the file services: a path that is not valid text is refused, never
/// changed into another one.
fn text<'a>(path: &'a Path, cmd: &str) -> Result<&'a str> {
    path.to_str().ok_or_else(|| bad(cmd, "the path is not valid text"))
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| path.to_string_lossy().to_string())
}

fn has_project_extension(path: &Path, app: App) -> bool {
    path.extension().and_then(std::ffi::OsStr::to_str).is_some_and(|e| e.eq_ignore_ascii_case(app.project_extension()))
}

/// `project` (or `path`, the key a file dialog fills): the FilmCraft project file, as an absolute
/// path of a file that is there.
fn project_p(s: &Session, p: &Value, cmd: &str) -> Result<PathBuf> {
    let given = str_p(p, "project")
        .or_else(|| str_p(p, "path"))
        .filter(|x| !x.is_empty())
        .ok_or_else(|| bad(cmd, "missing `project` (the path of a FilmCraft project file, .fcproj)"))?;
    let full = absolute(s, given);
    let shown = text(&full, cmd)?;
    if !s.services.exists(shown) || s.services.is_dir(shown) {
        return Err(bad(cmd, format!("there is no project file at {shown}")));
    }
    if !has_project_extension(&full, App::Filmcraft) {
        return Err(bad(cmd, format!("{shown} is not a FilmCraft project (.{})", App::Filmcraft.project_extension())));
    }
    Ok(full)
}

/// Ask FilmCraft (the helper, started when needed) for the sequences of `project`. Can take
/// seconds the first time: no session is needed, so it also runs on a job's thread.
fn open_project(project: &Path) -> Result<(Stamp, Vec<TargetInfo>)> {
    let client = craft_link::client::shared(App::Filmcraft).map_err(link_error)?;
    client.open(project).map_err(link_error)
}

fn listing(project: &Path, stamp: Stamp, targets: &[TargetInfo]) -> Result<Value> {
    let failed = |e: serde_json::Error| EngineError::Other(format!("cannot report the sequences: {e}"));
    let n = targets.len();
    Ok(json!({
        "app": App::Filmcraft.display_name(),
        "project": project.to_string_lossy(),
        "stamp": serde_json::to_value(stamp).map_err(failed)?,
        "targets": serde_json::to_value(targets).map_err(failed)?,
        "toast": format!("{n} sequence{} in {}", if n == 1 { "" } else { "s" }, file_name(project)),
    }))
}

/// The sequences of a FilmCraft project. With `background` the helper is asked on a job's thread
/// (the window stays live) and the list is the job's result.
fn list_targets(s: &mut Session, p: &Value) -> Result<Value> {
    let project = project_p(s, p, LIST)?;
    if b_p(p, "background").unwrap_or(false) {
        let label = format!("Reading {}", file_name(&project));
        return s.spawn_task("craftLink", label, false, move |ctl| {
            ctl.message("Asking FilmCraft for the sequences");
            let (stamp, targets) = open_project(&project).map_err(|e| e.to_string())?;
            let list = listing(&project, stamp, &targets).map_err(|e| e.to_string())?;
            let apply: crate::jobs::Apply = Box::new(move |_: &mut Session| Ok(list));
            Ok(apply)
        });
    }
    let (stamp, targets) = open_project(&project)?;
    let mut list = listing(&project, stamp, &targets)?;
    // The summary line is for a finished job; a direct answer needs none.
    if let Some(o) = list.as_object_mut() {
        o.remove("toast");
    }
    Ok(list)
}

/// `targets` (or one `target`): the chosen sequences, by id (else by name); without either,
/// every sequence.
fn chosen<'a>(all: &'a [TargetInfo], p: &Value) -> Result<Vec<&'a TargetInfo>> {
    let one: Vec<Value>;
    let wanted = match (p.get("targets"), p.get("target")) {
        (Some(Value::Array(a)), _) => a,
        (None | Some(Value::Null), None | Some(Value::Null)) => return Ok(all.iter().collect()),
        (None | Some(Value::Null), Some(v)) => {
            one = vec![v.clone()];
            &one
        }
        (Some(_), _) => return Err(bad(IMPORT, "targets: a list of sequence ids (link.listTargets lists them)")),
    };
    if wanted.is_empty() {
        return Err(bad(IMPORT, "targets: no sequence chosen"));
    }
    let mut out: Vec<&TargetInfo> = vec![];
    for v in wanted {
        let key = match v {
            Value::String(x) => x.clone(),
            Value::Number(n) => n.to_string(),
            other => return Err(bad(IMPORT, format!("targets: a sequence id, not {other}"))),
        };
        let found = all
            .iter()
            .find(|t| t.id == key)
            .or_else(|| all.iter().find(|t| t.name == key))
            .ok_or_else(|| bad(IMPORT, format!("the project has no sequence {key} (link.listTargets lists them)")))?;
        if !out.iter().any(|t| t.id == found.id) {
            out.push(found);
        }
    }
    Ok(out)
}

/// Where link files go: a folder `Craft Link` beside the open project file. An unsaved project
/// has no folder, so beside the linked project then.
fn link_folder(s: &Session, linked: &Path) -> PathBuf {
    let base = match &s.path {
        Some(own) => absolute(s, own),
        None => linked.to_path_buf(),
    };
    match base.parent().filter(|d| !d.as_os_str().is_empty()) {
        Some(dir) => dir.join(FOLDER),
        None => PathBuf::from(FOLDER),
    }
}

/// Read a link file through the session's file services, with the shared crate's checks
/// (version, a project and a target named).
fn read_link(s: &Session, path: &Path) -> std::result::Result<LinkFile, String> {
    let shown = path.to_str().ok_or_else(|| "the link file's path is not valid text".to_string())?;
    let bytes = s.services.read_file_bounded(shown, MAX_LINK_FILE).map_err(|e| format!("cannot read the link file {shown}: {e}"))?;
    LinkFile::parse(&bytes).map_err(|e| format!("{shown}: {e}"))
}

/// Write a link file through the session's file services (which create its folder).
fn write_link(s: &Session, link: &LinkFile, path: &Path, cmd: &str) -> Result<()> {
    let shown = text(path, cmd)?;
    // The same text `LinkFile::write` gives: pretty JSON and a line end.
    let mut json = serde_json::to_string_pretty(link).map_err(|e| EngineError::Other(format!("cannot write {shown}: {e}")))?;
    json.push('\n');
    // The same link again (a sequence imported twice): a rewrite would read as a change on disk.
    if s.services.read_file_bounded(shown, MAX_LINK_FILE).is_ok_and(|old| old == json.as_bytes()) {
        return Ok(());
    }
    s.services.store_file(shown, json.as_bytes()).map_err(|e| EngineError::Other(format!("cannot write {shown}: {e}")))
}

/// The path and content of the link file for `target` of `project` in `folder`. A file already
/// there is written again when it is this same link; when it is another one (two sequences of
/// one name), the new file gets a number.
fn place(s: &Session, folder: &Path, app: App, project: &Path, target: &str, name: &str, taken: &[PathBuf]) -> Result<(PathBuf, LinkFile)> {
    let first = craft_link::linkfile::file_name_for(project, name);
    let stem = Path::new(&first).file_stem().map(|x| x.to_string_lossy().to_string()).unwrap_or_else(|| "Link".to_string());
    for n in 1..=99u32 {
        let file = if n == 1 { first.clone() } else { format!("{stem} {n}.{}", craft_link::proto::LINK_EXTENSION) };
        let path = folder.join(&file);
        if taken.contains(&path) {
            continue;
        }
        let link = LinkFile::new_for(app, project, &path, target, name);
        let free = match path.to_str() {
            Some(shown) if s.services.exists(shown) => {
                read_link(s, &path).is_ok_and(|old| old.app == link.app && old.target == link.target && old.project_path(&path) == link.project_path(&path))
            }
            _ => true,
        };
        if free {
            return Ok((path, link));
        }
    }
    Err(EngineError::Other(format!("there are too many link files named {first} in {}", folder.display())))
}

/// The footage item of this project that already is the link file `link_file`.
fn item_of(s: &Session, link_file: &Path) -> Option<ItemId> {
    s.project
        .items
        .values()
        .find(|i| matches!(&i.kind, ItemKind::Footage(f) if !f.path.is_empty() && s.stored_path(&f.path).is_ok_and(|x| x.as_path() == link_file)))
        .map(|i| i.id)
}

/// The link files one import wrote: every one, the ones to import, the footage items that
/// already are one of them, and the files to import that were not there before (a failed import
/// takes those back).
#[derive(Default)]
struct Written {
    files: Vec<String>,
    new_files: Vec<String>,
    existing: Vec<u64>,
    created: Vec<PathBuf>,
}

/// Write the link file of each of `picked` into `folder`; what was written before a failure is
/// in `out` too.
fn write_links(s: &Session, folder: &Path, project: &Path, picked: &[&TargetInfo], out: &mut Written) -> Result<()> {
    let mut taken: Vec<PathBuf> = vec![];
    for t in picked {
        let (path, link) = place(s, folder, App::Filmcraft, project, &t.id, &t.name, &taken)?;
        let shown = text(&path, IMPORT)?.to_string();
        let was_there = s.services.exists(&shown);
        write_link(s, &link, &path, IMPORT)?;
        match item_of(s, &path) {
            // The link file of an item the project already holds (written again when it had gone
            // missing) is that item's: a failed import never takes it back.
            Some(id) => out.existing.push(id.0),
            None => {
                if !was_there {
                    out.created.push(path.clone());
                }
                out.new_files.push(shown.clone());
            }
        }
        out.files.push(shown);
        taken.push(path);
    }
    Ok(())
}

/// Take back link files this import made that did not become footage (and the folder, when the
/// import made it and nothing else is in it), so a failed import leaves nothing behind.
fn discard(files: &[PathBuf], folder: Option<&Path>) {
    for path in files {
        let _ = std::fs::remove_file(path);
    }
    // Only a folder this import wrote into (so one the session may write to). Fails, as it should,
    // when anything is left in it.
    if let Some(folder) = folder.filter(|_| !files.is_empty()) {
        let _ = std::fs::remove_dir(folder);
    }
}

/// Write one link file per chosen sequence and import them as footage, in one undo step. A
/// sequence this project already links is not imported twice: its item is selected again.
fn link_sequences(s: &mut Session, project: &Path, targets: &[TargetInfo], p: &Value) -> Result<Value> {
    if targets.is_empty() {
        return Err(bad(IMPORT, format!("{} has no sequences", file_name(project))));
    }
    let picked = chosen(targets, p)?;
    // The list comes from another process: it does not decide how many files are written.
    if picked.len() > MAX_TARGETS {
        return Err(bad(IMPORT, format!("{} sequences are too many to link at once (at most {MAX_TARGETS}): name some in `targets`", picked.len())));
    }
    let beside_linked = s.path.is_none();
    let folder = link_folder(s, project);
    let made_folder = folder.to_str().is_some_and(|x| !s.services.is_dir(x));
    let own_folder = made_folder.then_some(folder.as_path());
    let mut w = Written::default();
    if let Err(e) = write_links(s, &folder, project, &picked, &mut w) {
        discard(&w.created, own_folder);
        return Err(e);
    }
    // The existing import path: probes each link file as footage and adds them in one edit.
    let imported = if w.new_files.is_empty() {
        Ok(json!({"items": [], "comps": [], "errors": [], "warnings": []}))
    } else {
        super::file::import(s, &json!({"paths": w.new_files}))
    };
    let mut r = match imported {
        Ok(r) => r,
        Err(e) => {
            discard(&w.created, own_folder);
            return Err(e);
        }
    };
    let made: Vec<u64> = r.get("items").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_u64).collect();
    let errors: Vec<String> = r.get("errors").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
    // The import names the file in front of each error (`<path>: <why>`).
    let failed = |path: &Path| {
        let Some(shown) = path.to_str() else { return false };
        errors.iter().any(|e| e.strip_prefix(shown).is_some_and(|rest| rest.starts_with(": ")))
    };
    if made.is_empty() {
        discard(&w.created, own_folder);
    } else {
        let lost: Vec<PathBuf> = w.created.iter().filter(|path| failed(path.as_path())).cloned().collect();
        discard(&lost, None);
    }
    if made.is_empty() && w.existing.is_empty() {
        let why = if errors.is_empty() { "no footage was made".to_string() } else { errors.join("; ") };
        return Err(EngineError::Other(format!("the FilmCraft sequences could not be imported: {why}")));
    }
    if !w.existing.is_empty() {
        s.state.project_selection = w.existing.iter().chain(made.iter()).map(|i| ItemId(*i)).collect();
    }
    let n = made.len() + w.existing.len();
    let mut toast = format!("Linked {n} FilmCraft sequence{} from {}", if n == 1 { "" } else { "s" }, file_name(project));
    if !errors.is_empty() {
        toast = format!("{toast}. {}", errors.join("; "));
    }
    r["project"] = json!(project.to_string_lossy());
    r["folder"] = json!(folder.to_string_lossy());
    r["files"] = json!(w.files);
    r["existing"] = json!(w.existing);
    r["besideLinkedProject"] = json!(beside_linked);
    r["toast"] = json!(toast);
    Ok(r)
}

/// File ▸ Craft Link ▸ Import FilmCraft Sequence. With `background` (the menu) FilmCraft is asked
/// on a job's thread and the import is applied when it answers.
fn import_sequence(s: &mut Session, p: &Value) -> Result<Value> {
    let project = project_p(s, p, IMPORT)?;
    if b_p(p, "background").unwrap_or(false) {
        let label = format!("Linking {}", file_name(&project));
        let p = p.clone();
        return s.spawn_task("craftLink", label, false, move |ctl| {
            ctl.message("Asking FilmCraft for the sequences");
            let (_, targets) = open_project(&project).map_err(|e| e.to_string())?;
            let apply: crate::jobs::Apply = Box::new(move |s: &mut Session| link_sequences(s, &project, &targets, &p));
            Ok(apply)
        });
    }
    let (_, targets) = open_project(&project)?;
    let r = link_sequences(s, &project, &targets, p)?;
    if let Some(toast) = r.get("toast").and_then(Value::as_str) {
        s.toast(toast.to_string());
    }
    Ok(r)
}

/// The link file behind footage item `item`, when it is Craft Link footage.
fn link_footage(s: &Session, item: ItemId) -> Option<PathBuf> {
    let ItemKind::Footage(f) = &s.project.item(item)?.kind else { return None };
    if f.path.is_empty() {
        return None;
    }
    let path = s.stored_path(&f.path).ok()?;
    craft_link::linkfile::is_link_file(&path).then_some(path)
}

/// The first Craft Link footage among the sources of the selected layers, then among the
/// selected project items: the item and its link file.
pub(crate) fn selected_link(s: &Session) -> Option<(ItemId, PathBuf)> {
    let comp = s.active_comp();
    let of_layers = s.state.selected_layers.iter().filter_map(|l| comp?.layer(*l)).filter_map(|l| match l.source {
        LayerSource::Footage { item } => Some(item),
        _ => None,
    });
    of_layers.chain(s.state.project_selection.iter().copied()).find_map(|item| link_footage(s, item).map(|path| (item, path)))
}

/// The command that opens `project` in the application `bundle` and names the sequence to show,
/// `target`, in [`OPEN_TARGET_ENV`]. Always set, so that a value this application was itself
/// started with is not passed on. Nothing of a link file reaches the program name: the bundle
/// comes from [`craft_link::locate::app_bundle`]; the project and the target are one argument each.
fn open_command(bundle: &Path, project: &Path, target: &str) -> std::process::Command {
    let mut command = std::process::Command::new("/usr/bin/open");
    command.env(OPEN_TARGET_ENV, target);
    command.arg("-n").arg("--env").arg(format!("{OPEN_TARGET_ENV}={target}")).arg("-a").arg(bundle).arg("--args").arg(project);
    command
}

/// Run [`open_command`].
fn open_in_app(bundle: &Path, project: &Path, target: &str) -> std::result::Result<(), String> {
    use std::process::Stdio;
    let status = open_command(bundle, project, target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("cannot start {}: {e}", bundle.display()))?;
    if status.success() { Ok(()) } else { Err(format!("{} could not be started ({status})", bundle.display())) }
}

/// File ▸ Craft Link ▸ Edit Original: open the project of the selected linked sequence in
/// FilmCraft. A change saved there shows here without another import.
pub(crate) fn edit_original(s: &mut Session, p: &Value) -> Result<Value> {
    let (item, link_file) = match p.get("item").filter(|v| !v.is_null()) {
        Some(v) => {
            let id = v.as_u64().or_else(|| v.as_str().and_then(|x| x.parse().ok())).map(ItemId).ok_or_else(|| bad(EDIT, "item: a project item id"))?;
            let path = link_footage(s, id).ok_or_else(|| bad(EDIT, format!("item {} is not Craft Link footage", id.0)))?;
            (id, path)
        }
        None => selected_link(s).ok_or_else(|| bad(EDIT, "select a linked FilmCraft sequence first (a Craft Link footage item or a layer of one)"))?,
    };
    let link = read_link(s, &link_file).map_err(|e| bad(EDIT, e))?;
    let app = link.app;
    if app != App::Filmcraft {
        return Err(bad(EDIT, format!("this link names an {} project: open it with File ▸ Open Project", app.display_name())));
    }
    let project = link.project_path(&link_file);
    let shown = text(&project, EDIT)?.to_string();
    if !project.is_absolute() || !s.services.exists(&shown) || s.services.is_dir(&shown) {
        return Err(bad(EDIT, format!("the linked project {shown} is missing")));
    }
    if !has_project_extension(&project, app) {
        return Err(bad(EDIT, format!("{shown} is not a {} project (.{})", app.display_name(), app.project_extension())));
    }
    let bundle = craft_link::locate::app_bundle(app).ok_or_else(|| {
        let name = app.display_name();
        EngineError::Other(format!("{name} was not found on this computer, so Edit Original cannot open it; open {shown} in {name} yourself"))
    })?;
    open_in_app(&bundle, &project, &link.target).map_err(EngineError::Other)?;
    s.toast(format!("Opening {} in {}", file_name(&project), app.display_name()));
    Ok(json!({
        "item": item.0,
        "app": app.display_name(),
        "bundle": bundle.to_string_lossy(),
        "project": shown,
        "target": link.target,
        "name": link.name,
    }))
}

/// The composition a link file is exported for: `comp`, else the active one, else the first
/// composition selected in the Project panel.
fn export_comp(s: &Session, p: &Value) -> Result<ItemId> {
    if p.get("comp").is_some_and(|v| !v.is_null()) || s.active_comp_id().is_some() {
        return comp_id(s, p);
    }
    s.state.project_selection.iter().copied().find(|id| s.project.comp(*id).is_some()).ok_or(EngineError::NoComp)
}

/// File ▸ Craft Link ▸ Export Composition Link: a link file for one composition of this project,
/// which FilmCraft imports as footage. FilmCraft reads the saved project file, so an unsaved
/// project is refused.
fn export_link_file(s: &mut Session, p: &Value) -> Result<Value> {
    let own = s.path.clone().ok_or_else(|| bad(EXPORT, "save the project first: FilmCraft reads the composition from the saved project file"))?;
    let cid = export_comp(s, p)?;
    let name = s.project.item(cid).map(|i| i.name.clone()).unwrap_or_default();
    let project = absolute(s, &own);
    let target = cid.0.to_string();
    let (path, link) = match str_p(p, "path").filter(|x| !x.is_empty()) {
        Some(given) => {
            let mut path = absolute(s, given);
            if path.to_str().is_some_and(|x| s.services.is_dir(x)) {
                path = path.join(craft_link::linkfile::file_name_for(&project, &name));
            } else if !craft_link::linkfile::is_link_file(&path) {
                let mut with_extension = path.into_os_string();
                with_extension.push(".");
                with_extension.push(craft_link::proto::LINK_EXTENSION);
                path = PathBuf::from(with_extension);
            }
            let link = LinkFile::new_for(App::Effectcraft, &project, &path, &target, &name);
            (path, link)
        }
        None => place(s, &link_folder(s, &project), App::Effectcraft, &project, &target, &name, &[])?,
    };
    write_link(s, &link, &path, EXPORT)?;
    let unsaved_changes = s.is_dirty();
    let shown = path.to_string_lossy().to_string();
    s.toast(if unsaved_changes {
        format!("Wrote {shown}. Save the project: FilmCraft shows “{name}” as it was last saved")
    } else {
        format!("Wrote {shown}: import it in FilmCraft to place “{name}” in a timeline")
    });
    Ok(json!({
        "path": shown,
        "project": project.to_string_lossy(),
        "comp": cid.0,
        "target": target,
        "name": name,
        "unsavedChanges": unsaved_changes,
    }))
}

/// The compositions `link.copyComposition` copies: `comps` (or `items`), by id or name, else the
/// compositions selected in the Project panel; each once, in the order given.
fn copy_comps(s: &Session, p: &Value) -> Result<Vec<ItemId>> {
    let one = p.get("comp").filter(|v| !v.is_null()).map(|v| Value::Array(vec![v.clone()]));
    let given = p.get("comps").filter(|v| !v.is_null()).or_else(|| p.get("items").filter(|v| !v.is_null())).or(one.as_ref());
    let picked: Vec<ItemId> = match given {
        Some(Value::Array(list)) => {
            let mut out = Vec::with_capacity(list.len());
            for v in list {
                if !(v.is_u64() || v.is_string()) {
                    return Err(bad(COPY, format!("comps: a composition id or name, not {v}")));
                }
                out.push(comp_id(s, &json!({ "comp": v }))?);
            }
            out
        }
        Some(_) => return Err(bad(COPY, "comps: a list of composition ids")),
        None => s.state.project_selection.iter().copied().filter(|id| s.project.comp(*id).is_some()).collect(),
    };
    let mut once: Vec<ItemId> = Vec::with_capacity(picked.len());
    for id in picked {
        if !once.contains(&id) {
            once.push(id);
        }
    }
    if once.is_empty() {
        return Err(bad(COPY, "select one or more compositions in the Project panel first"));
    }
    if once.len() > MAX_TARGETS {
        return Err(bad(COPY, format!("{} compositions are too many to copy at once (at most {MAX_TARGETS})", once.len())));
    }
    Ok(once)
}

/// Edit ▸ Copy as Craft Link (and Copy in the Project panel): one link file per composition in
/// the folder `Craft Link` beside the project file, the same file again when the same composition
/// is copied again. The engine has no clipboard: the frontend puts `files` on the system's.
/// FilmCraft opens the saved project file, so an unsaved project is refused.
fn copy_composition(s: &mut Session, p: &Value) -> Result<Value> {
    // A plain sentence for the status line, not a parameter error: nothing was wrong with the call.
    let own = s.path.clone().ok_or_else(|| EngineError::Other("Save the project first: FilmCraft opens the saved file".into()))?;
    let comps = copy_comps(s, p)?;
    let project = absolute(s, &own);
    let folder = link_folder(s, &project);
    let mut taken: Vec<PathBuf> = Vec::with_capacity(comps.len());
    let mut files: Vec<String> = Vec::with_capacity(comps.len());
    let mut names: Vec<String> = Vec::with_capacity(comps.len());
    for cid in &comps {
        let name = s.project.item(*cid).map(|i| i.name.clone()).unwrap_or_default();
        let (path, link) = place(s, &folder, App::Effectcraft, &project, &cid.0.to_string(), &name, &taken)?;
        write_link(s, &link, &path, COPY)?;
        files.push(text(&path, COPY)?.to_string());
        names.push(name);
        taken.push(path);
    }
    Ok(json!({
        "files": files,
        "comps": comps.iter().map(|c| c.0).collect::<Vec<_>>(),
        "names": names,
        "folder": folder.to_string_lossy(),
        "project": project.to_string_lossy(),
        "unsavedChanges": s.is_dirty(),
    }))
}

fn has_comp_selected(s: &Session) -> std::result::Result<(), String> {
    if s.state.project_selection.iter().any(|id| s.project.comp(*id).is_some()) {
        Ok(())
    } else {
        Err("select one or more compositions in the Project panel first".into())
    }
}

/// Whether FilmCraft is there and answers as a helper: `found` (a binary to start), then `ready`
/// with its `protocol` and `version` when it answered. Starts the helper when it is not running.
fn status(_: &mut Session, _: &Value) -> Result<Value> {
    let app = App::Filmcraft;
    let expected = craft_link::proto::PROTOCOL;
    let helper = match craft_link::locate::find(app) {
        Ok(h) => h,
        Err(e) => {
            return Ok(json!({
                "app": app.display_name(),
                "found": false,
                "ready": false,
                "protocol": null,
                "version": null,
                "expectedProtocol": expected,
                "error": e.to_string(),
            }));
        }
    };
    let mut out = json!({
        "app": app.display_name(),
        "found": true,
        "ready": false,
        "program": helper.program.to_string_lossy(),
        "args": helper.args,
        "protocol": null,
        "version": null,
        "expectedProtocol": expected,
        "error": null,
    });
    match craft_link::client::shared(app).and_then(|c| c.hello()) {
        Ok((protocol, version)) => {
            out["ready"] = json!(true);
            out["protocol"] = json!(protocol);
            out["version"] = json!(version);
        }
        Err(e) => out["error"] = json!(e.to_string()),
    }
    Ok(out)
}

fn has_link_selected(s: &Session) -> std::result::Result<(), String> {
    if selected_link(s).is_some() { Ok(()) } else { Err("select a linked FilmCraft sequence first".into()) }
}

fn can_export(s: &Session) -> std::result::Result<(), String> {
    if s.path.is_none() {
        return Err("save the project first".into());
    }
    if s.active_comp_id().is_some() || s.state.project_selection.iter().any(|id| s.project.comp(*id).is_some()) {
        Ok(())
    } else {
        Err("open or select a composition first".into())
    }
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        query!(
            "link.listTargets",
            "List FilmCraft Sequences",
            "{project|path (.fcproj), background?} → {app, project, stamp: {size, mtimeNs}, targets: [{id, name, width, height, frameRate: {num, den}, frames, hasAlpha, audio?: {sampleRate, channels}}]}; starts FilmCraft as a helper with no window; with `background` a job whose result is that",
            list_targets
        ),
        cmd!(
            "link.importSequence",
            "Import FilmCraft Sequence...",
            ["File", "Craft Link"],
            None,
            "{project|path (.fcproj), targets?: [sequence id or name; default every sequence], target? (one of them), background?} — writes one .craftlink file per sequence into a folder `Craft Link` beside this project's file (beside the FilmCraft project when this project is unsaved) and imports them as footage in one undo step; returns {items, existing, files, folder, project, besideLinkedProject, errors, warnings}",
            always,
            import_sequence
        ),
        cmd!(
            "link.editOriginal",
            "Edit Original in FilmCraft",
            ["File", "Craft Link"],
            None,
            "{item?} — opens the project of the linked sequence (the item, else the selected Craft Link footage or layer) in FilmCraft; returns {item, app, bundle, project, target, name}",
            has_link_selected,
            edit_original
        ),
        cmd!(
            "link.exportLinkFile",
            "Export Composition Link...",
            ["File", "Craft Link"],
            None,
            "{comp?, path?} — writes a .craftlink file for the composition (default: the active one) that FilmCraft imports as footage; `path`: the file or a folder, default the folder `Craft Link` beside the project file; the project must be saved; returns {path, project, comp, target, name, unsavedChanges}",
            can_export,
            export_link_file
        ),
        cmd!(
            "link.copyComposition",
            "Copy as Craft Link",
            ["Edit"],
            None,
            "{comps?: [composition id or name; default the compositions selected in the Project panel], items? (the same; names them with nothing selected)} — writes one .craftlink file per composition into the folder `Craft Link` beside the saved project file (the same file when copied again) for the frontend to put on the system clipboard; the project must be saved; returns {files, comps, names, folder, project, unsavedChanges}",
            has_comp_selected,
            copy_composition
        ),
        query!(
            "link.status",
            "Craft Link Status",
            "{} → {app, found, ready, program?, args?, protocol, version, expectedProtocol, error}; starts FilmCraft as a helper with no window to ask its version",
            status
        ),
    ]
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use super::*;

    /// Built only, never run: nothing is started.
    #[test]
    fn edit_original_names_the_linked_sequence_to_the_other_application() {
        let project = Path::new("/films/film.fcproj");
        let command = open_command(Path::new("/Applications/Other.app"), project, "seq-7");
        let set = command.get_envs().find(|(name, _)| *name == OsStr::new(OPEN_TARGET_ENV)).and_then(|(_, value)| value);
        assert_eq!(set, Some(OsStr::new("seq-7")), "replaces whatever this application inherited");
        let args: Vec<_> = command.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        // Everything after `--args` goes to the application, not to `open`.
        let rest = args.iter().position(|a| a == "--args").expect("--args");
        assert!(args[..rest].contains(&format!("{OPEN_TARGET_ENV}=seq-7")), "{args:?}");
        assert_eq!(args[rest + 1..], [project.to_string_lossy().into_owned()]);
    }

    fn target(id: &str, name: &str) -> TargetInfo {
        TargetInfo {
            id: id.into(),
            name: name.into(),
            width: 1920,
            height: 1080,
            frame_rate: craft_link::Rate { num: 25, den: 1 },
            frames: 100,
            has_alpha: false,
            audio: None,
        }
    }

    #[test]
    fn targets_are_chosen_by_id_before_name_and_once() {
        // A sequence named like another one's id: the id wins.
        let all = [target("7", "Intro"), target("12", "7"), target("30", "Outro")];
        let ids = |p: Value| chosen(&all, &p).map(|v| v.iter().map(|t| t.id.clone()).collect::<Vec<_>>());
        assert_eq!(ids(json!({})).unwrap().len(), all.len());
        assert_eq!(ids(json!({"targets": ["7", 7, "Outro"]})).unwrap(), ["7", "30"]);
        assert!(ids(json!({"targets": ["Missing"]})).is_err());
        assert!(ids(json!({"targets": []})).is_err());
        assert_eq!(ids(json!({"target": 12})).unwrap(), ["12"]);
    }

    /// A saved session in a fresh folder with compositions named `names`; their ids.
    fn saved(names: &[&str]) -> (tempfile::TempDir, Session, Vec<u64>) {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Session::new();
        let ids = names
            .iter()
            .map(|n| s.execute("comp.new", json!({"name": n, "width": 16, "height": 9, "duration": 1, "open": false})).unwrap()["comp"].as_u64().unwrap())
            .collect();
        s.path = Some(dir.path().join("Shot.ecproj").to_string_lossy().to_string());
        (dir, s, ids)
    }

    fn files(r: &Value) -> Vec<PathBuf> {
        r["files"].as_array().unwrap().iter().map(|f| PathBuf::from(f.as_str().unwrap())).collect()
    }

    #[test]
    fn copying_writes_one_link_file_per_composition_beside_the_project() {
        let (dir, mut s, ids) = saved(&["Main", "Intro"]);
        s.state.project_selection = ids.iter().map(|i| ItemId(*i)).collect();
        let r = s.execute(COPY, json!({})).unwrap();
        let written = files(&r);
        assert_eq!(written.len(), 2);
        for (path, id) in written.iter().zip(&ids) {
            assert!(path.starts_with(dir.path().join(FOLDER)), "{}", path.display());
            let link = LinkFile::parse(&std::fs::read(path).unwrap()).unwrap();
            assert_eq!(link.app, App::Effectcraft);
            assert_eq!(link.target, id.to_string());
            assert_eq!(link.project_path(path), dir.path().join("Shot.ecproj"));
        }
        assert_ne!(written[0], written[1]);
    }

    #[test]
    fn the_same_composition_copied_twice_is_the_same_file() {
        let (dir, mut s, ids) = saved(&["Main", "Main"]);
        // `items` names them without a Project selection (the dispatcher's explicit target).
        let first = files(&s.execute(COPY, json!({"items": [ids[0]]})).unwrap());
        let again = files(&copy_composition(&mut s, &json!({"comps": [ids[0], ids[0]]})).unwrap());
        assert_eq!(first, again);
        // Another composition of the same name gets a file of its own.
        let other = files(&copy_composition(&mut s, &json!({"comps": [ids[1]]})).unwrap());
        assert_ne!(other, first);
        assert_eq!(std::fs::read_dir(dir.path().join(FOLDER)).unwrap().count(), 2);
    }

    /// A rewrite would read as a changed file, and have the sequence asked for again.
    #[test]
    fn a_sequence_imported_twice_leaves_its_link_file_alone() {
        struct Probe;
        impl crate::Importer for Probe {
            fn probe(&self, path: &str) -> std::result::Result<effectcraft_project::Footage, String> {
                Ok(effectcraft_project::Footage { path: path.into(), ..Default::default() })
            }
        }
        let (dir, mut s, _) = saved(&[]);
        s.importer = Some(std::sync::Arc::new(Probe));
        let project = dir.path().join("Edit.fcproj");
        let link = |s: &mut Session| files(&link_sequences(s, &project, &[target("7", "Cut")], &json!({})).unwrap()).remove(0);
        let written = link(&mut s);
        let modified = |p: &Path| std::fs::metadata(p).unwrap().modified().unwrap();
        let first = modified(&written);
        std::thread::sleep(std::time::Duration::from_millis(30));
        assert_eq!(link(&mut s), written);
        assert_eq!(modified(&written), first);
    }

    #[test]
    fn copying_needs_a_saved_project_and_a_composition() {
        let mut s = Session::new();
        let id = s.execute("comp.new", json!({"name": "Main", "width": 16, "height": 9, "duration": 1})).unwrap()["comp"].as_u64().unwrap();
        let e = copy_composition(&mut s, &json!({"comps": [id]})).unwrap_err();
        assert!(e.to_string().contains("Save the project first"), "{e}");
        let (_dir, mut s, _) = saved(&["Main"]);
        // (A new composition is selected in the Project panel.)
        s.state.project_selection = Default::default();
        assert!(s.execute(COPY, json!({})).is_err(), "nothing selected");
        assert!(copy_composition(&mut s, &json!({"comps": [999]})).is_err());
        assert!(copy_composition(&mut s, &json!({"comps": [true]})).is_err());
    }

    #[test]
    fn an_unsaved_project_exports_no_link_file() {
        let mut s = Session::new();
        let e = export_link_file(&mut s, &json!({})).unwrap_err();
        assert!(e.to_string().contains("save the project first"));
    }
}
