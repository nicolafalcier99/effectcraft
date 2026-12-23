//! File menu.

use effectcraft_color::Label;
use effectcraft_project::{Footage, FootageKind, ItemId, ItemKind, LayerSource, Project};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;

use super::{CommandSpec, always, b_p, bad, inexact_decimal_hint, str_p, uint_p, whole_u64};
use crate::doc_path::StoredPaths;
use crate::sequence::{SequenceOptions, Source};
use crate::{EngineError, Result, Session, cmd};

fn has_path(s: &Session) -> std::result::Result<(), String> {
    if s.path.is_some() { Ok(()) } else { Err("the project has not been saved yet".into()) }
}

fn new_project(s: &mut Session, _: &Value) -> Result<Value> {
    // Settings ▸ Project ▸ New Project Loads Template: open the template as an untitled project.
    let tpl = s.prefs.project.template_path.trim().to_string();
    if s.prefs.project.use_template && !tpl.is_empty() {
        // the bytes and the document they came from, observed together (a link may change)
        let (bytes, document, _) = read_document(s, &tpl, &format!("cannot read the new project template {tpl}"))?;
        let text = String::from_utf8(bytes).map_err(|_| EngineError::Other("the new project template is not a project file".into()))?;
        let mut proj = Project::from_json(&text)?;
        crate::doc_path::resolve_footage(&mut proj, Some(&document));
        s.replace_project(proj, None);
        s.stored_paths.add(&s.project, Some(&document));
        s.update_sentinel();
        return Ok(json!({"template": tpl}));
    }
    s.replace_project(Project::default(), None);
    s.update_sentinel();
    Ok(Value::Null)
}

fn demo(s: &mut Session, _: &Value) -> Result<Value> {
    let p = crate::demo::demo_project();
    s.replace_project(p, None);
    if let Some(id) = s.project.items.values().find(|i| i.name == crate::demo::MAIN_COMP).map(|i| i.id) {
        s.open_comp(id);
    }
    Ok(json!({"comp": s.state.active_comp.map(|c| c.0)}))
}

/// The bytes of the project file at `path`, the document its relative footage is taken from
/// ([`crate::doc_path::document_of`]) and the file's stamp, as one observation. If another process
/// writes the project while we read, this retries instead of recording that later stamp as the
/// identity of the bytes we loaded — otherwise the watcher would miss the external edit. The link
/// at `path` is resolved once per attempt and the bytes and the stamp are those of the file it led
/// to, read by that name: a link pointed elsewhere during the read (even to another file and back)
/// can't give the bytes of one file and the footage folder of another. `cannot_read` starts the
/// error when the file can't be read. File ▸ Open, the New Project template and Import Project all
/// read this way.
pub(crate) fn read_document(s: &Session, path: &str, cannot_read: &str) -> Result<(Vec<u8>, String, Option<(u64, u128)>)> {
    let mut attempts = 0;
    loop {
        let document = crate::doc_path::document_of(path).map_err(|e| EngineError::Other(format!("cannot read {path}: {e}")))?;
        let before = s.services.stamp(&document);
        let bytes = s.services.read_file(&document).map_err(|e| EngineError::Other(format!("{cannot_read}: {e}")))?;
        let after = s.services.stamp(&document);
        if before == after {
            return Ok((bytes, document, after));
        }
        attempts += 1;
        if attempts == 3 {
            return Err(EngineError::Other(format!("{path} changed while opening; try again")));
        }
    }
}

pub(crate) fn open(s: &mut Session, p: &Value) -> Result<Value> {
    let path = str_p(p, "path").ok_or_else(|| bad("file.open", "missing `path`"))?;
    let (bytes, document, stamp) = read_document(s, path, &format!("cannot read {path}"))?;
    let text = String::from_utf8(bytes).map_err(|_| EngineError::Other("not a text project file".into()))?;
    // XML copies (File ▸ Save a Copy As XML…) open like the JSON project.
    let text = if crate::xml_project::is_xml(&text) { crate::xml_project::from_xml(&text).map_err(EngineError::Other)? } else { text };
    let (mut proj, mut repaired) =
        Project::from_json_repaired(&text).map_err(|e| EngineError::Other(format!("{path} is not a project EffectCraft can open: {e}")))?;
    // Footage saved with a relative path (imported by the CLI or an agent as `clip.mp4`, or
    // written by hand) is found next to the project file, as After Effects looks for footage
    // relative to the project (#652).
    let refused = crate::doc_path::resolve_footage(&mut proj, Some(&document));
    s.replace_project(proj, Some(path.to_string()));
    // The stamp belongs to the bytes just read, not to whatever the file holds now.
    s.project_stamp = stamp;
    // and the file they came from, for a Save after a link at `path` was pointed elsewhere
    s.project_document = Some((path.to_string(), document.clone()));
    s.stored_paths.add(&s.project, Some(&document));
    repaired.extend(s.restore_view(&effectcraft_project::saved_view(&text)));
    s.recall_view_setup(path);
    s.note_project_path(path);
    // Values past the limits (a corrupt or hostile file) were brought within them (#788).
    if !repaired.is_empty() {
        let more = repaired.len().saturating_sub(3);
        let shown = repaired.iter().take(3).cloned().collect::<Vec<_>>().join("; ");
        let more = if more > 0 { format!(" and {more} more") } else { String::new() };
        s.toast(format!("This project had values outside EffectCraft's limits, corrected when it opened: {shown}{more}."));
    }
    if let Some((_, first, why)) = refused.first() {
        let n = refused.len();
        s.toast(format!("{n} footage item{} marked missing: {}.", if n == 1 { "" } else { "s" }, crate::doc_path::refusal(first, *why)));
    }
    // Written by a newer EffectCraft: what this version doesn't know would be lost on saving.
    let saved_by = effectcraft_project::saved_by(&text);
    if let Some(v) = saved_by.as_deref().filter(|v| effectcraft_project::is_newer_version(v, effectcraft_project::APP_VERSION)) {
        s.toast(format!(
            "This project was saved by EffectCraft {v}, newer than this version ({}). Settings this version doesn't know are lost if you save it.",
            effectcraft_project::APP_VERSION
        ));
    }
    // Lazy open: footage is checked in the background (Progress panel), not before the
    // project shows.
    if s.check_footage_on_open {
        crate::footage_check::start(s, None, false)?;
    }
    Ok(json!({"path": path, "savedBy": saved_by, "repaired": repaired}))
}

/// The project file's text for `path`: `.ecproj` JSON, or XML for `.ecprojx` / `.xml` (a
/// project opened from an XML copy saves as XML again). Fails, writing nothing, when the project
/// wouldn't read back.
pub(crate) fn file_text(s: &Session, path: &str) -> Result<String> {
    let compact = s.prefs.project.compact_project_files && !crate::xml_project::is_xml_path(path);
    let json = s.project.to_file_json_with_view(&s.saved_view(), compact)?;
    if crate::xml_project::is_xml_path(path) { crate::xml_project::to_xml(&json).map_err(EngineError::Other) } else { Ok(json) }
}

/// Write the project to `path`. `in_place` is Save, which writes the project back where it came
/// from: when `path` is the one it was opened from or last saved to, and its links now lead to
/// another file than then, the save is refused and nothing is written. Save As, Increment and
/// Save write the path they were given wherever it leads. When a link is pointed elsewhere while
/// the project is written, the save is an error that names the file it went to, and the project
/// stays unsaved.
fn save_to(s: &mut Session, path: &str, in_place: bool) -> Result<Value> {
    // A save through a symlink replaces the file it points to, so the link stays (#2873). Only
    // project saves follow links: settings, auto-saves and caches are files EffectCraft makes.
    let cannot = |e: &dyn std::fmt::Display| EngineError::Other(format!("cannot write {path}: {e}"));
    let target = crate::config::follow_links(std::path::Path::new(path)).map_err(|e| cannot(&e))?;
    let document = crate::doc_path::document_at(path, Some(target.clone())).map_err(|e| cannot(&e))?;
    if in_place && let Some((_, was)) = s.project_document.as_ref().filter(|(at, was)| at == path && *was != document) {
        return Err(cannot(&format!(
            "it now leads to {document}, not to {was}, the file this project was opened from or last saved to; use Save As to write it there"
        )));
    }
    let target = target.to_str().ok_or_else(|| cannot(&"the symbolic link points to a path that isn't valid Unicode"))?;
    // The format follows the file written, not the link: a link named `.ecproj` to an XML project
    // keeps that file XML.
    let json = file_text(s, target)?;
    s.services.write_project(target, json.as_bytes()).map_err(|e| cannot(&e))?;
    // The link may have been pointed elsewhere since it was followed: the project is then in
    // `document`, but `path` no longer opens it. That is no save the person can rely on, so the
    // project stays unsaved (still marked changed, path and recorded file as they were) and they
    // are told where it went.
    if crate::doc_path::document_of(path).ok().as_deref() != Some(document.as_str()) {
        return Err(EngineError::Other(format!(
            "{path} was pointed at another file while it was being saved: the project is in {document}, which {path} no longer opens; use Save As to choose where to keep it"
        )));
    }
    s.path = Some(path.to_string());
    s.project_document = Some((path.to_string(), document));
    // Only trust the stamp if the file still holds exactly what we wrote. If another process
    // wrote it between our write and this check, leave the stamp unset: the watcher must treat
    // that newer file as an external edit, not as our already-loaded save.
    let stamp = s.services.stamp(path);
    let ours = stamp.is_some_and(|(len, _)| len as usize == json.len())
        && s.services.read_file(path).map(|bytes| bytes.as_slice() == json.as_bytes()).unwrap_or(false);
    s.project_stamp = ours.then_some(stamp).flatten();
    // An unverified write never becomes a baseline. The watcher will report the first stamp it
    // sees for this path as an external edit, so a later Save cannot silently overwrite it.
    s.project_stamp_unverified = !ours;
    s.mark_saved();
    s.note_project_path(path);
    s.toast(format!("Saved {path}"));
    Ok(json!({"path": path, "bytes": json.len()}))
}

fn save(s: &mut Session, p: &Value) -> Result<Value> {
    let path = str_p(p, "path").map(str::to_string).or_else(|| s.path.clone()).ok_or_else(|| bad("file.save", "no path: use file.saveAs {path}"))?;
    save_to(s, &path, true)
}

fn save_as(s: &mut Session, p: &Value) -> Result<Value> {
    let path = str_p(p, "path").ok_or_else(|| bad("file.saveAs", "missing `path`"))?;
    save_to(s, path, false)
}

fn increment_save(s: &mut Session, _: &Value) -> Result<Value> {
    let cur = s.path.clone().ok_or_else(|| bad("file.incrementAndSave", "save the project first"))?;
    // After Effects: `Intro.aep` → `Intro 2.aep` → `Intro 3.aep`.
    // A name is taken by any entry there, not only a file: a link (even to nothing, or to
    // something that isn't a regular file) is not a free name, since the save would follow it.
    let taken = |p: &str| {
        let p = std::path::Path::new(p);
        s.file_ops().is_file(p) || std::fs::symlink_metadata(p).is_ok()
    };
    let next = crate::autosave::increment_path(&cur, taken);
    save_to(s, &next, false)
}

fn revert(s: &mut Session, _: &Value) -> Result<Value> {
    let path = s.path.clone().ok_or_else(|| bad("file.revert", "not saved"))?;
    s.reverting = true;
    let r = open(s, &json!({"path": path}));
    s.reverting = false;
    r
}

/// File ▸ Import; with `addToComp` (files dropped on the Timeline or the Composition viewer) they
/// also become layers of the active comp ([`add_to_comp`]); with `newComp` (the empty viewer's
/// New Composition From Footage) they become one new composition instead ([`new_comp`]).
///
/// With `background` (files dropped on the window or picked in the Import dialog) the files are
/// probed on a background thread, so decoding a slow video doesn't freeze the app: the job shows
/// the file being read and how many are left (Window ▸ Progress, `jobs.list`), then adds them in
/// one undo step, selects them and reports how many arrived ("Imported 3 items"). Files the
/// project holds already (`skipImported`) that need a new look are read by the same job, which
/// starts for them alone too.
fn import_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    // A position that cannot be read is refused before anything is imported. `newComp` comes
    // first and never reads it ([`finish_import`]).
    if b_p(p, "addToComp").unwrap_or(false) && !b_p(p, "newComp").unwrap_or(false) {
        super::layer::index_p(p, "file.import")?;
    }
    let target = s.active_comp_id();
    let background = b_p(p, "background").unwrap_or(false);
    let mut pending = prepare_import(s, p, background)?;
    if background && (!pending.sources.is_empty() || pending.reread.is_some()) {
        let sources = std::mem::take(&mut pending.sources);
        let reread = pending.reread.take();
        let new = sources.len();
        let total = new + reread.as_ref().map_or(0, crate::footage_reload::HeldReads::len);
        let label = match sources.first() {
            Some(one) if new == 1 => format!("Importing {}", one.name()),
            Some(_) => format!("Importing {new} files"),
            None => "Checking files already in the project".to_string(),
        };
        let p = p.clone();
        let immediate_errors = pending.errors.clone();
        let immediate_already = pending.already.clone();
        let immediate_into_comp = into_comp(&p);
        // Compositions made during preparation stay when the job is canceled, so their notes are
        // shown now and returned in both results. The window keeps one notice at a time and shows
        // its first line, so they go in one notice led by a summary, and the finished job's toast
        // repeats them.
        let immediate_warnings = std::mem::take(&mut pending.warnings);
        let notes = match immediate_warnings.as_slice() {
            [] => String::new(),
            [one] => one.clone(),
            [first, rest @ ..] => format!("{first} (and {} more)\n{}", rest.len(), immediate_warnings.join("\n")),
        };
        if !notes.is_empty() {
            s.events.push(crate::Event::Toast { message: notes.clone(), error: false });
        }
        let job_warnings = immediate_warnings.clone();
        let mut result = s.spawn_task("import", label, false, move |ctl| {
            let mut probed = Vec::with_capacity(new);
            for (k, src) in sources.iter().enumerate() {
                ctl.message(format!("{} ({} of {total})", src.name(), k + 1));
                if !ctl.progress(k as u64, total as u64) {
                    return Err(crate::render_queue::CANCELLED.into());
                }
                probed.push(Some(pending.prober.probe(src)));
            }
            // Held files, with the stamps taken ahead of each read.
            let answers = match &reread {
                Some(reads) => {
                    let services = pending.prober.services.clone();
                    let mut k = new;
                    let answers =
                        reads.read(pending.prober.importer.as_deref(), services.as_ref(), &|path| data_footage(services.as_ref(), path), &mut |path| {
                            ctl.message(format!("{} ({} of {total})", crate::sequence::file_name(path), k + 1));
                            let go = ctl.progress(k as u64, total as u64);
                            k += 1;
                            go
                        });
                    Some(answers.ok_or_else(|| crate::render_queue::CANCELLED.to_string())?)
                }
                None => None,
            };
            ctl.progress(total as u64, total as u64);
            let apply: crate::jobs::Apply = Box::new(move |s: &mut Session| {
                // Ahead of the import's undo step, so undoing it keeps what was read.
                if let (Some(reads), Some(answers)) = (&reread, &answers)
                    && crate::footage_reload::apply_held(s, reads, answers)?
                {
                    s.events.push(crate::Event::PurgeCaches);
                }
                drop_changed_held(s, &mut pending);
                skip_landed(s, &mut pending, &p, &sources, &mut probed);
                let made = pending.comps.len() + probed.iter().flatten().filter(|r| r.is_ok()).count();
                let held = pending.already.len();
                let mut r = add_footage(s, pending, probed)?;
                if let Some(w) = r.get_mut("warnings").and_then(Value::as_array_mut) {
                    w.splice(0..0, job_warnings.into_iter().map(Value::from));
                }
                finish_import(s, &mut r, target, &p);
                let mut toast = if made == 0 && held > 0 {
                    format!("{held} file{} already in the project", if held == 1 { "" } else { "s" })
                } else {
                    format!("Imported {made} item{}", if made == 1 { "" } else { "s" })
                };
                let errors: Vec<&str> = r["errors"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                match errors.as_slice() {
                    [] => {}
                    [one] => toast = format!("{toast}. {one}"),
                    [first, rest @ ..] => toast = format!("{toast}. {first} (and {} more)\n{}", rest.len(), errors.join("\n")),
                }
                if !notes.is_empty() {
                    toast = if errors.is_empty() { format!("{toast}. {notes}") } else { format!("{toast}\n{notes}") };
                }
                r["toast"] = json!(toast);
                Ok(r)
            });
            Ok(apply)
        })?;
        // Preparation can reject layered files before the remaining footage needs probing.
        // Report those failures now as well as in the eventual job result.
        if result["started"] == true {
            result["errors"] = json!(immediate_errors);
            result["warnings"] = json!(immediate_warnings);
            if !immediate_already.is_empty() {
                result["alreadyImported"] = json!(immediate_already);
                if immediate_into_comp {
                    result["intoComp"] = json!(true);
                }
            }
        }
        return Ok(result);
    }
    let probed = pending.sources.iter().map(|src| Some(pending.prober.probe(src))).collect();
    let mut r = add_footage(s, pending, probed)?;
    finish_import(s, &mut r, target, p);
    Ok(r)
}

/// After an import (its result `r`): with `newComp`, the new items become one new composition;
/// otherwise with `addToComp`, layers of `target`. What couldn't be added joins the result's errors.
fn finish_import(s: &mut Session, r: &mut Value, target: Option<ItemId>, p: &Value) {
    if r.get("alreadyImported").is_some() && into_comp(p) {
        r["intoComp"] = json!(true);
    }
    let errors = if b_p(p, "newComp").unwrap_or(false) { new_comp(s, r) } else { add_to_comp(s, r, target, p) };
    if !errors.is_empty()
        && let Some(e) = r.get_mut("errors").and_then(Value::as_array_mut)
    {
        e.extend(errors.into_iter().map(Value::from));
    }
}

/// Whether an import works on a composition (`addToComp` or `newComp`). Its result then says
/// `intoComp` beside the held files, so a frontend showing them leaves the focus where it is.
fn into_comp(p: &Value) -> bool {
    b_p(p, "addToComp").unwrap_or(false) || b_p(p, "newComp").unwrap_or(false)
}

/// With `addToComp`, put what an import (its result `r`) made into `target`, the comp that was
/// active before it, one layer under the other, at the drop's `time`, `index` and `position`
/// (as in `layer.addItem`): the comps of layered files (their layers' footage stays in the
/// Project panel) and the other footage. `target` stays open. Returns what couldn't be added.
pub(crate) fn add_to_comp(s: &mut Session, r: &Value, target: Option<ItemId>, p: &Value) -> Vec<String> {
    let Some(cid) = target.filter(|_| p.get("addToComp").and_then(Value::as_bool).unwrap_or(false)) else { return vec![] };
    let add = imported(s, r);
    let mut errors = vec![];
    for (k, item) in add.into_iter().enumerate() {
        let mut params = json!({"comp": cid.0, "item": item, "time": p.get("time"), "position": p.get("position")});
        // A value that is not a whole number goes on as written, for `layer.addItem` to refuse.
        if let Some(v) = p.get("index").filter(|v| !v.is_null()) {
            params["index"] = whole_u64(v).map_or_else(|| v.clone(), |i| json!(i.saturating_add(k as u64)));
        }
        if let Err(e) = s.execute("layer.addItem", params) {
            errors.push(e.to_string());
        }
    }
    if s.active_comp_id() != Some(cid) {
        s.open_comp(cid);
    }
    errors
}

/// What an import (its result `r`) made that belongs in a comp: the comps of layered files
/// (their layers' footage, in their precomps too, stays in the Project panel), then the other items,
/// without those comps again or the files' folders. With files the project held already, `order`
/// lists the other items as the files were picked, the items holding those in their places.
fn imported(s: &Session, r: &Value) -> Vec<u64> {
    let ids = |k: &str| r.get(k).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_u64).collect::<Vec<u64>>();
    let comps = ids("comps");
    let mut in_comps = std::collections::HashSet::new();
    let mut todo = comps.clone();
    while let Some(c) = todo.pop() {
        for l in s.project.comp(ItemId(c)).into_iter().flat_map(|c| c.layers.iter()) {
            match l.source {
                LayerSource::Comp { item } if in_comps.insert(item.0) => todo.push(item.0),
                LayerSource::Footage { item } | LayerSource::Solid { item } => {
                    in_comps.insert(item.0);
                }
                _ => {}
            }
        }
    }
    // files the project held already (`skipImported`) go into the comp as the items holding them
    let footage = ids(if r.get("order").is_some() { "order" } else { "items" });
    let rest = footage.into_iter().filter(|i| !in_comps.contains(i) && !comps.contains(i) && !s.project.item(ItemId(*i)).is_some_and(|it| it.is_folder()));
    comps.iter().copied().chain(rest).collect()
}

/// With `newComp`, make one composition of the footage and solids an import (its result `r`)
/// made, as New Comp from Selection does with `single` (first item on top, its settings). A comp
/// the import made (a layered file) already is the composition, so it stays out, as does data
/// footage; none left, no new comp. Returns what went wrong.
fn new_comp(s: &mut Session, r: &Value) -> Vec<String> {
    let items: Vec<ItemId> = imported(s, r)
        .into_iter()
        .map(ItemId)
        .filter(|i| {
            s.project.item(*i).is_some_and(|it| match &it.kind {
                ItemKind::Footage(f) => f.kind != FootageKind::Data,
                ItemKind::Solid(_) => true,
                ItemKind::Comp(_) | ItemKind::Folder => false,
            })
        })
        .collect();
    if items.is_empty() {
        return vec![];
    }
    s.state.project_selection = items;
    match s.execute("file.newCompFromSelection", json!({"single": true})) {
        Ok(_) => vec![],
        Err(e) => vec![e.to_string()],
    }
}

/// File ▸ Import, all in one go (scripts and commands built on it); see [`import_cmd`].
pub(crate) fn import(s: &mut Session, p: &Value) -> Result<Value> {
    let pending = prepare_import(s, p, false)?;
    let probed = pending.sources.iter().map(|src| Some(pending.prober.probe(src))).collect();
    add_footage(s, pending, probed)
}

/// Another import may have brought a file in while this background one read it: with
/// `skipImported` it is held now, so it is left out of `probed` (the answers for `sources`) and
/// named with the files held from the start.
fn skip_landed(s: &Session, pending: &mut PendingImport, p: &Value, sources: &[Source], probed: &mut [Option<std::result::Result<Probed, String>>]) {
    let layer = p.get("layer").is_some_and(|l| !l.is_null());
    if !b_p(p, "skipImported").unwrap_or(false) || layer {
        return;
    }
    let mut index = HeldFootage::new(&s.project, &s.stored_paths);
    for (k, (src, answer)) in sources.iter().zip(probed).enumerate() {
        if let Some(item) = index.find(src, pending.prober.page) {
            pending.already.push(held_row(s, src, item));
            pending.held.push((k, item));
            pending.picked.push(src.clone());
            *answer = None;
        }
    }
}

/// The project can change while a background import reads its files: a held file whose item is gone
/// or reads another file by now is an error that names it, and the item is not used for it.
fn drop_changed_held(s: &Session, pending: &mut PendingImport) {
    let held = std::mem::take(&mut pending.held);
    let picked = std::mem::take(&mut pending.picked);
    let rows = std::mem::take(&mut pending.already);
    for ((at, src), row) in held.into_iter().zip(picked).zip(rows) {
        // the same rules as when it was picked, over its item alone
        let (k, item) = at;
        if HeldFootage::of(s.project.item(item).into_iter(), &s.stored_paths).find(&src, pending.prober.page).is_some() {
            pending.held.push((k, item));
            pending.picked.push(src);
            pending.already.push(row);
        } else {
            pending.errors.push(format!("{}: the project item holding it was deleted or changed during the import; import it again", src.path()));
        }
    }
}

/// How `alreadyImported` names the file `src` and the item holding it.
fn held_row(s: &Session, src: &Source, item: ItemId) -> Value {
    json!({"path": src.path(), "item": item.0, "folder": s.project.item(item).and_then(|it| it.parent).map(|f| f.0)})
}

/// An import whose layered files are already compositions: the files and image sequences left
/// to probe as footage, how, and what the import made so far.
struct PendingImport {
    sources: Vec<Source>,
    prober: Prober,
    comps: Vec<u64>,
    items: Vec<u64>,
    errors: Vec<String>,
    /// Notes about compositions that imported, such as what a PhotoCraft composition leaves out.
    warnings: Vec<String>,
    /// EffectCraft projects merged in (`file.importProject` results); never added to a comp.
    projects: Vec<Value>,
    /// The files left out because the project holds them already (`skipImported`): each one's path, item and folder.
    already: Vec<Value>,
    /// The items of `already`, each with the number of `sources` picked before it.
    held: Vec<(usize, ItemId)>,
    /// The picked files the items of `held` stand for, in the same order.
    picked: Vec<Source>,
    /// Held files a background import's job reads again.
    reread: Option<crate::footage_reload::HeldReads>,
}

/// The project's footage items by the path they read, for one import's check of the files the
/// project holds already (`skipImported`). A held path is looked up on disk at most once, only when
/// a picked file of the same name is not held under the very path picked.
struct HeldFootage<'a> {
    by_path: HashMap<&'a str, Vec<(ItemId, &'a Footage)>>,
    /// The held paths by [`name_group`].
    by_name: HashMap<String, Vec<&'a str>>,
    /// The file each held path looked up so far names.
    on_disk: HashMap<&'a str, Option<PathBuf>>,
    stored: &'a StoredPaths,
}

impl<'a> HeldFootage<'a> {
    fn new(project: &'a Project, stored: &'a StoredPaths) -> Self {
        Self::of(project.items.values(), stored)
    }

    fn of(items: impl Iterator<Item = &'a effectcraft_project::Item>, stored: &'a StoredPaths) -> Self {
        let mut held = Self { by_path: HashMap::new(), by_name: HashMap::new(), on_disk: HashMap::new(), stored };
        for item in items {
            // one layer of a file is not the file
            let ItemKind::Footage(f) = &item.kind else { continue };
            if f.layer.is_some() {
                continue;
            }
            let items = held.by_path.entry(f.path.as_str()).or_default();
            if items.is_empty() {
                held.by_name.entry(name_group(&f.path)).or_default().push(f.path.as_str());
            }
            items.push((item.id, f));
        }
        held
    }

    /// The footage item that reads `src` already: the same whole file at the page `page` (0-based),
    /// or the same image sequence with the same frames, the paths compared as given and then, for
    /// files of one [`name_group`], as the files they name on disk. A stored path that is not followed
    /// ([`crate::doc_path`]) is only compared as given.
    fn find(&mut self, src: &Source, page: u32) -> Option<ItemId> {
        let path = src.path();
        if let Some(id) = first_match(self.by_path.get(path).map_or(&[][..], Vec::as_slice), src, page, |held, picked| held == picked) {
            return Some(id);
        }
        let mut file: Option<Option<PathBuf>> = None;
        for &other in self.by_name.get(&name_group(path))? {
            if other == path {
                continue;
            }
            let items = self.by_path.get(other).map_or(&[][..], Vec::as_slice);
            // without the disk first: could any of these items be it?
            if first_match(items, src, page, |held, picked| held.len() == picked.len()).is_none() {
                continue;
            }
            let file = file.get_or_insert_with(|| std::fs::canonicalize(path).ok()).as_ref()?;
            let stored = self.stored;
            let resolved = self.on_disk.entry(other).or_insert_with(|| stored.follow(other).ok().and_then(|p| std::fs::canonicalize(p).ok()));
            if resolved.as_ref() == Some(file)
                && let Some(id) = first_match(items, src, page, |held, picked| same_frames(stored, held, picked))
            {
                return Some(id);
            }
        }
        None
    }
}

/// Which held paths a picked path is compared with on disk: those of the same file name in any
/// case, and all names that are not plain ASCII together, because one such name has more than one
/// spelling (a letter with its accent as one character or as two).
fn name_group(path: &str) -> String {
    let name = crate::sequence::file_name(path);
    if name.is_ascii() { name.to_ascii_lowercase() } else { String::new() }
}

/// Whether the frames of a held sequence and of a picked one are the same files, given that their
/// first files are: the same count and names, names that are not plain ASCII compared on disk.
fn same_frames(stored: &StoredPaths, held: &[String], picked: &[String]) -> bool {
    held.len() == picked.len()
        && held.iter().zip(picked).all(|(h, p)| {
            let (a, b) = (crate::sequence::file_name(h), crate::sequence::file_name(p));
            a == b
                || (!(a.is_ascii() && b.is_ascii())
                    && stored.follow(h).ok().and_then(|h| std::fs::canonicalize(h).ok()).is_some_and(|h| std::fs::canonicalize(p).ok() == Some(h)))
        })
}

/// The first of `items` (they read one path) that shows what importing `src` at page `page` would,
/// the frames of a sequence compared by `frames`.
fn first_match(items: &[(ItemId, &Footage)], src: &Source, page: u32, frames: impl Fn(&[String], &[String]) -> bool) -> Option<ItemId> {
    // The page counts only for a file that has pages: it says nothing about a still picked with a PDF.
    let paged = std::path::Path::new(src.path())
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|e| ["pdf", "ai", "vectorcraft"].iter().any(|x| e.eq_ignore_ascii_case(x)));
    let same = |f: &Footage| {
        let wanted = if paged || matches!(f.codec.as_str(), "PDF" | "AI" | "VectorCraft") { page } else { 0 };
        // a sequence is the same only with the same frames in the same order, played the same way (Force Alphabetical
        // Order plays a gap in the numbers as no gap): two ranges can start at one file
        f.page == wanted
            && match src {
                Source::Sequence { files, alphabetical } => f.kind == FootageKind::Sequence && f.alphabetical == *alphabetical && frames(&f.sequence, files),
                Source::File(_) => f.kind != FootageKind::Sequence,
            }
    };
    items.iter().find(|(_, f)| same(f)).map(|(id, _)| *id)
}

/// Picking a held file again is the user choosing it: its stored path is followed from now on and,
/// if it was missing, it is looked for again. A file that is not as it was when its items were
/// probed ([`Session::probed_stamp`]) may have been rendered anew: they are read again (size,
/// length, data text; the interpretation and the frames of a sequence stay) and so are its pixels.
/// With `background` or `defer_links` a link file is left to the window's worker where there is
/// one ([`Session::link_read_queue`]). With `background` no file is read here: those to read are
/// returned, for the import's job. None of this is an undo step.
fn refresh_held(s: &mut Session, held: &[(usize, ItemId)], background: bool, defer_links: bool) -> Result<Option<crate::footage_reload::HeldReads>> {
    let mut missing = vec![];
    let mut links: Vec<String> = vec![];
    let mut later: Vec<String> = vec![];
    let mut stamps = HashMap::new();
    let mut purge = false;
    for &(_, id) in held {
        let Some(ItemKind::Footage(f)) = s.project.item(id).map(|it| &it.kind) else { continue };
        let f = f.clone();
        if f.missing {
            missing.push(id);
        }
        s.stored_paths.allow(&f);
        let now: Vec<_> = std::iter::once(&f.path).chain(&f.sequence).map(|p| (p.clone(), s.services.stamp(p))).collect();
        if !f.missing && now.iter().all(|(p, now)| now.is_some() && s.probed_stamp(p) == *now) {
            continue;
        }
        // The pictures kept were made of the file as it was last probed, or else last seen.
        let moved = f.missing || now.iter().any(|(p, now)| now.is_none() || s.probed_stamp(p).or_else(|| s.footage_stamps.get(p).copied()) != *now);
        if moved {
            s.forget_decoded(&f);
            purge = true;
        }
        if (background || defer_links)
            && craft_link::linkfile::is_link_file(std::path::Path::new(&f.path))
            && let Some(queue) = &mut s.link_read_queue
        {
            queue.insert(f.path);
        } else if background {
            later.push(f.path);
        } else {
            stamps.extend(now.into_iter().filter_map(|(p, stamp)| Some((p, stamp?))));
            links.push(f.path);
        }
    }
    if !links.is_empty() {
        purge |= crate::footage_reload::reread_held(s, &links, &stamps, None)?;
    }
    if purge {
        s.events.push(crate::Event::PurgeCaches);
    }
    if !missing.is_empty() {
        crate::footage_check::start(s, Some(missing), !background)?;
    }
    Ok((!later.is_empty()).then(|| crate::footage_reload::HeldReads::new(s, &later)))
}

/// Everything probing a file needs, apart from the session (it can run on a background thread).
struct Prober {
    importer: Option<std::sync::Arc<dyn crate::Importer>>,
    services: std::sync::Arc<dyn crate::Services>,
    /// Settings ▸ Import ▸ Report Missing Frames.
    report_missing_frames: bool,
    /// Settings ▸ Import ▸ Interpret Unlabeled Alpha As, for stills and for movies.
    still_alpha: Option<effectcraft_project::AlphaMode>,
    movie_alpha: Option<effectcraft_project::AlphaMode>,
    /// Image sequences' frames per second: the import's `frameRate`, or Settings ▸ Import ▸
    /// Sequence Footage.
    sequence_rate: effectcraft_time::FrameRate,
    /// PDF / Illustrator page (0-based).
    page: u32,
    /// Choose Layer: one layer of a Photoshop document.
    psd_layer: Option<Value>,
}

/// A file (or image sequence) probed as footage.
struct Probed {
    /// The Project panel name.
    name: String,
    footage: effectcraft_project::Footage,
    /// Its alpha is unlabeled and Settings say Ask User: open Interpret Footage.
    ask_alpha: bool,
    warning: Option<String>,
    /// Its files' stamps, taken before the probe read them.
    stamps: Vec<(String, Option<crate::footage_reload::Stamp>)>,
}

impl Prober {
    /// Probe a file or image sequence as footage; the error names the file.
    fn probe(&self, src: &Source) -> std::result::Result<Probed, String> {
        let path = src.path();
        // A Craft Link file shows the linked sequence's name; every other file its file name.
        let name = link_display_name(self.services.as_ref(), path).unwrap_or_else(|| src.name());
        let fail = |e: String| format!("{path}: {e}");
        let frames: &[String] = match src {
            Source::Sequence { files, .. } => files,
            Source::File(_) => &[],
        };
        let stamps: Vec<_> = std::iter::once(path).chain(frames.iter().map(String::as_str)).map(|p| (p.to_string(), self.services.stamp(p))).collect();
        // Data files (JSON, CSV, TSV) for data-driven animation: kept as text in the project.
        if let Source::File(_) = src
            && let Some(f) = data_footage(self.services.as_ref(), path)
        {
            return f.map(|footage| Probed { name, footage, ask_alpha: false, warning: None, stamps }).map_err(fail);
        }
        let importer = self.importer.as_ref().ok_or_else(|| fail("media import is not available in this build".into()))?;
        // What the file's own import left out (a model's textures over the limits) is a warning too.
        let (mut f, mut warning) = match src {
            Source::File(_) => importer.probe_noting(path).map_err(fail)?,
            _ => (crate::sequence::probe(importer.as_ref(), src, self.sequence_rate).map_err(fail)?, None),
        };
        // The composite has already probed successfully. Optional canvas metadata must
        // not prevent Footage import when its read or outline exceeds another limit.
        if f.codec == "PhotoCraft"
            && let Ok(bytes) = self.services.read_pcraft(path)
            && let Ok(outline) = craft_doc::outline(&bytes, &craft_doc::Limits::default())
            && let Some(canvas) = outline.canvas
            && (canvas.width, canvas.height) != (f.width, f.height)
        {
            warning =
                Some(format!("{name}: imported the saved {} × {} composite of a {} × {} PhotoCraft canvas", f.width, f.height, canvas.width, canvas.height));
        }
        // Settings ▸ Import ▸ Report Missing Frames (numbered sequences).
        if f.kind == FootageKind::Sequence
            && !f.alphabetical
            && self.report_missing_frames
            && let Some(gaps) = crate::sequence::missing_report(&f.sequence)
        {
            let gaps = format!("{name}: {gaps} (the previous frame is held)");
            warning = Some(warning.map_or(gaps.clone(), |w| format!("{w}; {gaps}")));
        }
        // Settings ▸ Import ▸ Interpret Unlabeled Alpha As: images only (a 3D model renders its
        // own alpha, and audio and data have none).
        let mut ask_alpha = false;
        if matches!(f.kind, FootageKind::Still | FootageKind::Sequence | FootageKind::Video)
            && f.alpha != effectcraft_project::AlphaMode::Ignore
            && !alpha_is_labeled(path, &f.codec)
        {
            let setting = if f.kind == FootageKind::Video { self.movie_alpha } else { self.still_alpha };
            match setting {
                Some(a) => f.alpha = a,
                None => ask_alpha = true,
            }
        }
        // Page: another page of a PDF / Illustrator file, or another artboard of a VectorCraft
        // document's PDF.
        if self.page > 0 && matches!(f.codec.as_str(), "PDF" | "AI" | "VectorCraft") {
            let doc = self
                .services
                .read_file(path)
                .map_err(|e| e.to_string())
                .and_then(|b| effectcraft_pdf::parse_page(&b, self.page as usize).map_err(|e| e.to_string()))
                .map_err(fail)?;
            (f.width, f.height) = doc.pixel_size();
            f.page = self.page;
        }
        // Choose Layer: one layer of a Photoshop document (document-sized).
        if let Some(sel) = &self.psd_layer
            && f.codec == "PSD"
        {
            let (index, name) = self
                .services
                .read_file(path)
                .ok()
                .and_then(|b| effectcraft_psd::Psd::parse(b).ok())
                .and_then(|d| find_psd_layer(&d, sel))
                .ok_or_else(|| fail(format!("no layer {sel}")))?;
            f.layer = Some(effectcraft_project::SourceLayer { index: index as u32, name, layer_size: false, embedded: None, placed: false });
        }
        Ok(Probed { name, footage: f, ask_alpha, warning, stamps })
    }
}

/// The first part of an import: read the parameters, note the files as recent footage, and
/// import layered files (Photoshop, PDF, Illustrator, EPS) as compositions when `importAs` (or,
/// for dropped files, Default Drag Import As) asks for that. The other files are left to probe.
/// `background`: the caller runs a job, which also reads the held files that need it.
fn prepare_import(s: &mut Session, p: &Value, background: bool) -> Result<PendingImport> {
    let paths: Vec<String> = match p.get("paths").or(p.get("path")) {
        Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
        Some(Value::String(x)) => vec![x.clone()],
        _ => return Err(bad("file.import", "missing `paths`")),
    };
    // Photoshop documents as compositions (Import As: Composition / – Retain Layer Sizes).
    // Files dragged in follow Settings ▸ Import ▸ Default Drag Import As.
    let drag = p.get("drag").and_then(Value::as_bool).unwrap_or(false);
    let import_as = str_p(p, "importAs").unwrap_or(if drag { s.prefs.drag_import_as() } else { "footage" });
    for path in &paths {
        s.prefs.push_recent_footage(path);
    }
    s.save_prefs();
    let retain = match import_as {
        "footage" => None,
        "composition" | "comp" => Some(false),
        "compositionLayerSizes" | "compositionRetainLayerSizes" | "layerSizes" => Some(true),
        other => return Err(bad("file.import", format!("importAs: footage|composition|compositionLayerSizes, not `{other}`"))),
    };
    // PDF / Illustrator: which page (1-based, as in the Import dialog).
    let page = match p.get("page") {
        None | Some(Value::Null) => 0,
        Some(v) => match whole_u64(v) {
            Some(n) if n >= 1 => u32::try_from(n - 1).map_err(|_| bad("file.import", format!("page: too large: {n}")))?,
            _ => return Err(bad("file.import", format!("page: a page number from 1{}", inexact_decimal_hint(v, false)))),
        },
    };
    let mut comps = vec![];
    let mut items = vec![];
    let mut errors = vec![];
    let mut warnings = vec![];
    // EffectCraft projects import as projects, as After Effects imports an .aep; so do After
    // Effects projects, refused when parts of them cannot come over. The app asks about those
    // before it gets here (`panels::aep_losses`); a script or agent gets the refusal.
    let (project_paths, paths): (Vec<String>, Vec<String>) = paths.into_iter().partition(|x| super::import_project::is_project_path(x));
    let (aep_paths, paths): (Vec<String>, Vec<String>) = paths.into_iter().partition(|x| super::is_aep_path(x));
    let mut projects = vec![];
    for path in project_paths {
        match s.execute("file.importProject", json!({"path": path})) {
            Ok(r) => projects.push(r),
            Err(e) => errors.push(format!("{path}: {e}")),
        }
    }
    for path in aep_paths {
        match s.execute("file.importAep", json!({"path": path})) {
            Ok(r) => projects.push(r),
            // `file.import` has no `allowLosses`: point at the entry that lists the losses, and at
            // the command that takes the consent.
            Err(EngineError::Refused { losses, .. }) => errors.push(format!(
                "{path}: {losses}; File ▸ Import ▸ Adobe After Effects Project… lists them and can import the rest (`file.importAep` with `allowLosses`)"
            )),
            Err(e) => errors.push(format!("{path}: {e}")),
        }
    }
    // A FilmCraft project is not footage: it goes to the Craft Link import (a dynamic link),
    // which brings its sequences in as linked footage. What that command imported at once is
    // part of this import's result; a background import leaves FilmCraft to a job of its own,
    // which reports when it is done.
    let (filmcraft_paths, mut paths): (Vec<String>, Vec<String>) = paths.into_iter().partition(|x| is_filmcraft_project_path(x));
    link_filmcraft_projects(s, filmcraft_paths, b_p(p, "background").unwrap_or(false), &mut items, &mut errors);
    if let Some(retain) = retain {
        let mut rest = vec![];
        for path in paths {
            // Only PhotoCraft reads have the input limit; a renamed bundle is checked after its
            // read, before it is parsed.
            let pcraft = path.to_ascii_lowercase().ends_with(".pcraft");
            let read = if pcraft { s.services.read_pcraft(&path) } else { s.services.read_file(&path) };
            let bytes = match read {
                Ok(b) if pcraft || craft_doc::sniff(&b) == Some(craft_doc::Kind::PhotoCraft) => {
                    match import_pcraft_comp(s, &path, &b, retain) {
                        Ok((comp, made, notes)) => {
                            comps.push(comp);
                            items.extend(made);
                            warnings.extend(notes);
                        }
                        Err(e) => errors.push(format!("{path}: {e}")),
                    }
                    continue;
                }
                Ok(b) if effectcraft_psd::is_psd(&b) => b,
                Ok(b) if effectcraft_pdf::sniff(&b).is_some() && !path.to_ascii_lowercase().ends_with(".svg") => {
                    // PDF / Illustrator / EPS: one layer per file layer.
                    match import_vector_comp(s, &path, &b, page, retain) {
                        Ok((comp, made)) => {
                            comps.push(comp);
                            items.extend(made);
                        }
                        Err(e) => errors.push(e.to_string()),
                    }
                    continue;
                }
                Err(e) if pcraft => {
                    errors.push(format!("{path}: {e}"));
                    continue;
                }
                _ => {
                    rest.push(path);
                    continue;
                }
            };
            match import_psd_comp(s, &path, bytes, retain) {
                Ok((comp, made, warnings)) => {
                    comps.push(comp);
                    items.extend(made);
                    errors.extend(warnings);
                }
                Err(e) => errors.push(format!("{path}: {e}")),
            }
        }
        paths = rest;
        // Composition imports already made their sources, so they bypass add_footage's
        // probed-footage refresh. Refresh them before any background probe job starts (#1070).
        for id in &items {
            if let Some(ItemKind::Footage(f)) = s.project.item(ItemId(*id)).map(|it| &it.kind) {
                s.forget_decoded(f);
            }
        }
    }
    // Numbered stills as image sequences (the Import dialog's "<format> Sequence" and Force
    // Alphabetical Order), at `frameRate` or Settings ▸ Import ▸ Sequence Footage.
    let opts = SequenceOptions::for_import(p);
    let fps = match p.get("frameRate") {
        None | Some(Value::Null) => s.prefs.import.sequence_fps,
        Some(v) => v.as_f64().filter(|x| *x > 0.0 && *x <= 999.0).ok_or_else(|| bad("file.import", "frameRate: frames per second, up to 999"))?,
    };
    let mut sources = crate::sequence::group(s.services.as_ref(), &paths, opts);
    // `skipImported`: a file or image sequence the project holds already as footage is not imported again; the item
    // holding it is named
    let mut already = vec![];
    let mut held = vec![];
    let mut picked = vec![];
    // a requested Photoshop layer is never the whole file an item holds, so it is always read
    let layer = p.get("layer").is_some_and(|l| !l.is_null());
    if b_p(p, "skipImported").unwrap_or(false) && !layer {
        let mut index = HeldFootage::new(&s.project, &s.stored_paths);
        let mut kept = 0_usize;
        sources.retain(|src| match index.find(src, page) {
            Some(item) => {
                already.push(held_row(s, src, item));
                held.push((kept, item));
                picked.push(src.clone());
                false
            }
            None => {
                kept += 1;
                true
            }
        });
    }
    // (`deferLinks`: Media Browser and Import Recent, which import before they return)
    let reread = refresh_held(s, &held, background, b_p(p, "deferLinks").unwrap_or(false))?;
    let prober = Prober {
        importer: s.importer.clone(),
        services: s.services.clone(),
        report_missing_frames: s.prefs.import.report_missing_frames,
        still_alpha: s.prefs.unlabeled_alpha(false),
        movie_alpha: s.prefs.unlabeled_alpha(true),
        sequence_rate: effectcraft_project::limits::decimal_rate(fps),
        page,
        psd_layer: p.get("layer").cloned(),
    };
    Ok(PendingImport { sources, prober, comps, items, errors, warnings, projects, already, held, picked, reread })
}

/// The last part of an import: add the probed files to the project (one undo step) and select
/// everything the import made, so the Project panel shows it.
fn add_footage(s: &mut Session, pending: PendingImport, probed: Vec<Option<std::result::Result<Probed, String>>>) -> Result<Value> {
    let PendingImport { comps, mut items, mut errors, mut warnings, projects, already, held, .. } = pending;
    let mut found = vec![];
    for (k, r) in probed.into_iter().enumerate() {
        // (`None`: held since it was picked, see [`skip_landed`])
        let Some(r) = r else { continue };
        match r {
            Ok(f) => {
                warnings.extend(f.warning.clone());
                found.push((k, f));
            }
            Err(e) => errors.push(e),
        }
    }
    let mut asked: Vec<u64> = vec![];
    let made: Vec<ItemId> = comps.iter().map(|c| ItemId(*c)).collect();
    // What the layered files and linked sequences made, and the source each footage item came from.
    let before = if held.is_empty() { vec![] } else { items.clone() };
    let mut placed: Vec<(usize, u64)> = vec![];
    if !found.is_empty() {
        // The file may have been overwritten since an earlier import or project decoded it (the
        // media layer keys frames by path): a fresh import reads it again (#1070).
        for (_, f) in &found {
            s.forget_decoded(&f.footage);
            s.stored_paths.allow(&f.footage);
        }
        s.note_probed(found.iter().flat_map(|(_, f)| f.stamps.iter().cloned()).collect::<Vec<_>>());
        s.edit("Import", None, |proj, st| {
            let mut selection = made;
            for (k, f) in found {
                let name = f.name;
                let footage = f.footage;
                let name = match &footage.layer {
                    Some(l) => format!("{}/{name}", l.name),
                    None if footage.page > 0 => format!("{name} (Page {})", footage.page + 1),
                    None => name,
                };
                let label = match footage.kind {
                    FootageKind::Still | FootageKind::Sequence => Label::Lavender,
                    FootageKind::Audio => Label::SeaFoam,
                    FootageKind::Video | FootageKind::Model => Label::Aqua,
                    FootageKind::Data => Label::Sandstone,
                };
                let path = footage.path.clone();
                let stamp = f.stamps.iter().find(|(p, _)| *p == path).and_then(|(_, stamp)| *stamp);
                let id = proj.add_item(&name, label, None, ItemKind::Footage(footage));
                crate::footage_reload::note_file_read(proj, id, &path, stamp);
                items.push(id.0);
                placed.push((k, id.0));
                if f.ask_alpha {
                    asked.push(id.0);
                }
                selection.push(id);
            }
            st.project_selection = selection;
            Ok(())
        })?;
    }
    if let Some(c) = comps.first() {
        s.open_comp(ItemId(*c));
    }
    for w in &warnings {
        s.events.push(crate::Event::Toast { message: w.clone(), error: true });
    }
    // Ask User: the frontend opens Interpret Footage for footage with unlabeled alpha.
    if let Some(first) = asked.first() {
        s.events.push(crate::Event::Frontend { command: "file.interpretFootage".into(), params: json!({"item": first, "reason": "unlabeledAlpha"}) });
    }
    let mut out = json!({"items": items, "comps": comps, "errors": errors, "warnings": warnings, "unlabeledAlpha": asked});
    if !projects.is_empty() {
        out["projects"] = Value::Array(projects);
    }
    if !already.is_empty() {
        out["alreadyImported"] = Value::Array(already);
        // the footage as the files were picked, the items holding the held ones in their places
        let mut picked: Vec<(usize, bool, u64)> = held.iter().map(|(at, id)| (*at, false, id.0)).chain(placed.iter().map(|(k, id)| (*k, true, *id))).collect();
        picked.sort_by_key(|(at, new, _)| (*at, *new));
        out["order"] = json!(before.into_iter().chain(picked.into_iter().map(|(_, _, id)| id)).collect::<Vec<_>>());
    }
    Ok(out)
}

/// The command File ▸ Import hands a FilmCraft project to: File ▸ Craft Link ▸ Import FilmCraft
/// Sequence…, with the file as `project` (see `cmd/craft_link.rs`).
const CRAFT_LINK_IMPORT: &str = "link.importSequence";

/// Whether `path` names a FilmCraft project (`.fcproj`): imported through Craft Link, not as
/// footage.
fn is_filmcraft_project_path(path: &str) -> bool {
    std::path::Path::new(path).extension().and_then(std::ffi::OsStr::to_str).is_some_and(|e| e.eq_ignore_ascii_case("fcproj"))
}

/// Hand each FilmCraft project of an import to the Craft Link import ([`CRAFT_LINK_IMPORT`]). The
/// footage it made at once joins `items`; what went wrong joins `errors`, the file's name in
/// front. With `background` nothing joins `items`: the command's own job adds the footage.
fn link_filmcraft_projects(s: &mut Session, projects: Vec<String>, background: bool, items: &mut Vec<u64>, errors: &mut Vec<String>) {
    for path in projects {
        // (`project` is the command's name for the file; `path` is the key a file dialog fills.)
        match s.execute(CRAFT_LINK_IMPORT, json!({"project": path, "path": path, "background": background})) {
            Ok(r) => {
                items.extend(r.get("items").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_u64));
                // A sequence that could not be linked while others were: the command names its file.
                errors.extend(r.get("errors").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string));
            }
            Err(EngineError::UnknownCommand(_)) => errors.push(format!("{path}: a FilmCraft project imports through Craft Link, which this build lacks")),
            Err(e) => errors.push(format!("{path}: {e}")),
        }
    }
}

/// Whether a file format states how its alpha is stored (PNG, GIF, WebP and PSD are straight by
/// definition, OpenEXR premultiplied); TGA, TIFF and movies with alpha don't. A Craft Link file
/// (`.craftlink`) does: every linked frame says how its alpha is stored.
fn alpha_is_labeled(path: &str, codec: &str) -> bool {
    let ext = std::path::Path::new(path).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    matches!(
        ext.as_str(),
        "png"
            | "gif"
            | "webp"
            | "psd"
            | "psb"
            | "pcraft"
            | "exr"
            | "svg"
            | "jpg"
            | "jpeg"
            | "ai"
            | "pdf"
            | "eps"
            | "epsf"
            | "epsi"
            | "vectorcraft"
            | "craftlink"
    ) || codec.eq_ignore_ascii_case("PSD")
        || codec == "PhotoCraft"
}

fn import_pcraft_comp(s: &mut Session, path: &str, bytes: &[u8], retain: bool) -> Result<(u64, Vec<u64>, Vec<String>)> {
    use crate::interchange::pcraft_import;
    let doc = pcraft_import::read(bytes).map_err(EngineError::Other)?;
    let name = std::path::Path::new(path).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "PhotoCraft".into());
    let rate = effectcraft_time::FrameRate::FPS_29_97;
    let secs = if s.prefs.import.still_footage == "seconds" { s.prefs.import.still_seconds } else { 10.0 };
    let duration = rate.snap_nearest(effectcraft_time::Tick::from_seconds_f64(secs));
    let r = s.edit("Import", None, |project, state| {
        let r = pcraft_import::import(project, &doc, path, &name, retain, rate, duration);
        state.project_selection = vec![r.comp];
        Ok(r)
    })?;
    let mut items = vec![r.folder.0];
    items.extend(r.items.iter().map(|id| id.0));
    Ok((r.comp.0, items, r.warnings))
}

/// A Photoshop layer by index or name (pixel layers only).
fn find_psd_layer(d: &effectcraft_psd::Psd, sel: &Value) -> Option<(usize, String)> {
    let l = match sel {
        Value::Number(n) => d.layers.get(n.as_u64()? as usize)?,
        Value::String(name) => d.layers.iter().find(|l| &l.name == name)?,
        _ => return None,
    };
    Some((l.index, l.name.clone()))
}

/// Import a Photoshop document as a composition (one undo step). Returns (comp, items, warnings).
pub(crate) fn import_psd_comp(s: &mut Session, path: &str, bytes: Vec<u8>, retain: bool) -> Result<(u64, Vec<u64>, Vec<String>)> {
    let psd = effectcraft_psd::Psd::parse(bytes).map_err(|e| EngineError::Other(e.to_string()))?;
    let name = std::path::Path::new(path).file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "Photoshop".into());
    let rate = effectcraft_time::FrameRate::FPS_29_97;
    let secs = if s.prefs.import.still_footage == "seconds" { s.prefs.import.still_seconds } else { 10.0 };
    let duration = rate.snap_nearest(effectcraft_time::Tick::from_seconds_f64(secs));
    let r = s.edit("Import", None, |proj, st| {
        let r = crate::psd_import::import(proj, &psd, path, &name, retain, rate, duration);
        st.project_selection = vec![r.comp];
        Ok(r)
    })?;
    let mut items = vec![r.folder.0];
    items.extend(r.items.iter().map(|i| i.0));
    Ok((r.comp.0, items, r.warnings))
}

/// Import page `page` of a PDF / Illustrator / EPS file as a composition (one undo step).
/// Returns (comp, items).
fn import_vector_comp(s: &mut Session, path: &str, bytes: &[u8], page: u32, retain: bool) -> Result<(u64, Vec<u64>)> {
    let mut name = std::path::Path::new(path).file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "Vector".into());
    if page > 0 {
        name = format!("{name} (Page {})", page + 1);
    }
    let rate = effectcraft_time::FrameRate::FPS_29_97;
    let secs = if s.prefs.import.still_footage == "seconds" { s.prefs.import.still_seconds } else { 10.0 };
    let duration = rate.snap_nearest(effectcraft_time::Tick::from_seconds_f64(secs));
    let (comp, folder, items) = s.edit("Import", None, |proj, st| {
        let r = crate::vector::import_vector_comp(proj, path, bytes, &name, page, retain, (rate, duration)).map_err(EngineError::Other)?;
        st.project_selection = vec![r.0];
        Ok(r)
    })?;
    let mut out = vec![folder.0];
    out.extend(items.iter().map(|i| i.0));
    Ok((comp.0, out))
}

/// The Project panel name of the Craft Link file (`.craftlink`) at `path`: the name of the linked
/// sequence it holds (written from FilmCraft's own name for it when the link was made), not the
/// file's name, which stays in the item's file path. `None` for any other file, and for a link
/// file that cannot be read or names nothing (it is then named after the file, as any footage).
pub(super) fn link_display_name(services: &dyn crate::Services, path: &str) -> Option<String> {
    if !craft_link::linkfile::is_link_file(std::path::Path::new(path)) {
        return None;
    }
    let bytes = services.read_file_bounded(path, craft_link::linkfile::MAX_LINK_FILE).ok()?;
    let link = craft_link::LinkFile::parse(&bytes).ok()?;
    // Anyone can hand over a link file: one line, no control characters, at most 200 characters.
    let name: String = link.name.lines().next().unwrap_or("").chars().filter(|c| !c.is_control()).take(200).collect();
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_string())
}

/// Extensions imported as data footage.
pub const DATA_EXTENSIONS: &[&str] = &["json", "csv", "tsv"];

/// A data footage item for `path` (JSON / CSV / TSV), `None` for other files.
pub(crate) fn data_footage(services: &dyn crate::Services, path: &str) -> Option<std::result::Result<effectcraft_project::Footage, String>> {
    let ext = std::path::Path::new(path).extension().and_then(std::ffi::OsStr::to_str).unwrap_or("").to_ascii_lowercase();
    if !DATA_EXTENSIONS.contains(&ext.as_str()) {
        return None;
    }
    Some((|| {
        let bytes = services.read_file(path).map_err(|e| e.to_string())?;
        let text = String::from_utf8(bytes).map_err(|_| "data files must be UTF-8 text".to_string())?;
        if ext == "json" {
            serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')).map_err(|e| format!("invalid JSON: {e}"))?;
        }
        Ok(effectcraft_project::Footage { path: path.to_string(), kind: FootageKind::Data, codec: ext.to_uppercase(), data: Some(text), ..Default::default() })
    })())
}

impl Session {
    /// [`data_footage`] read through this session's services (Reload Footage).
    pub(crate) fn read_data_footage(&self, path: &str) -> Option<std::result::Result<effectcraft_project::Footage, String>> {
        data_footage(self.services.as_ref(), path)
    }
}

fn project_settings(s: &mut Session, p: &Value) -> Result<Value> {
    s.edit("Project Settings", None, |proj, _| {
        if let Some(b) = str_p(p, "bitDepth") {
            proj.settings.bit_depth = match b {
                "8" | "8bpc" | "8 bpc" => effectcraft_project::BitDepth::Bpc8,
                "16" | "16bpc" | "16 bpc" => effectcraft_project::BitDepth::Bpc16,
                "32" | "32bpc" | "32 bpc" => effectcraft_project::BitDepth::Bpc32,
                _ => return Err(bad("file.projectSettings", "bitDepth must be 8, 16 or 32")),
            };
        } else if let Some(n) = uint_p(p, "bitDepth")? {
            proj.settings.bit_depth = match n {
                16 => effectcraft_project::BitDepth::Bpc16,
                32 => effectcraft_project::BitDepth::Bpc32,
                _ => effectcraft_project::BitDepth::Bpc8,
            };
        }
        if let Some(l) = p.get("linearize").and_then(Value::as_bool) {
            proj.settings.linearize = l;
        }
        if let Some(l) = p.get("blendLinear").or_else(|| p.get("blendColorsUsing1Gamma")).and_then(Value::as_bool) {
            proj.settings.blend_linear = l;
        }
        use effectcraft_project::{ColorEngine, ColorSpace, HdrMode};
        let cmd = "file.projectSettings";
        if let Some(e) = str_p(p, "colorEngine") {
            let engine = match e.to_ascii_lowercase().replace([' ', '-', '_'], "").as_str() {
                "adobe" | "adobemanaged" | "builtin" => ColorEngine::Adobe,
                "ocio" | "ociomanaged" => ColorEngine::Ocio,
                _ => return Err(bad(cmd, format!("colorEngine: adobe|ocio, not `{e}`"))),
            };
            if engine == ColorEngine::Ocio && proj.settings.color_engine != ColorEngine::Ocio {
                // The OCIO built-in config works in ACES and renders the display through its
                // tone-mapped view.
                if !proj.settings.working_space.is_some_and(|w| w.is_linear()) {
                    proj.settings.working_space = Some(ColorSpace::AcesCg);
                }
                if proj.settings.hdr == HdrMode::Clip {
                    proj.settings.hdr = HdrMode::ToneMap;
                }
            }
            proj.settings.color_engine = engine;
        }
        if let Some(w) = p.get("workingSpace") {
            let ids = ColorSpace::WORKING.iter().map(|c| c.id()).collect::<Vec<_>>().join("|");
            proj.settings.working_space = match w.as_str() {
                None | Some("none" | "None" | "") => None,
                Some(n) => Some(
                    ColorSpace::parse(n).filter(|c| ColorSpace::WORKING.contains(c)).ok_or_else(|| bad(cmd, format!("workingSpace: none|{ids}, not `{n}`")))?,
                ),
            };
        }
        if let Some(g) = p.get("workingGamma") {
            // After Effects takes 2.2 or 2.4 only (`app.project.workingGamma`).
            proj.settings.working_gamma = match g.as_f64() {
                Some(g) if (g - 2.2).abs() < 1e-6 => 2.2,
                Some(g) if (g - 2.4).abs() < 1e-6 => 2.4,
                _ => return Err(bad(cmd, format!("workingGamma: 2.2|2.4, not `{g}`"))),
            };
        }
        if proj.settings.color_engine == ColorEngine::Ocio && !proj.settings.working_space.is_some_and(|w| w.is_linear()) {
            return Err(bad(cmd, "the OCIO built-in config's working spaces are acescg and aces2065"));
        }
        if let Some(h) = str_p(p, "hdr") {
            proj.settings.hdr = match h.to_ascii_lowercase().replace([' ', '-', '_'], "").as_str() {
                "clip" | "off" | "none" => HdrMode::Clip,
                "compand" => HdrMode::Compand,
                "tonemap" | "tonemapped" => HdrMode::ToneMap,
                _ => return Err(bad(cmd, format!("hdr: clip|compand|toneMap, not `{h}`"))),
            };
        }
        if let Some(o) = p.get("outputSpace") {
            proj.settings.output_space = match o.as_str() {
                None | Some("none" | "None" | "" | "default") => None,
                Some(n) => Some(ColorSpace::parse(n).ok_or_else(|| bad(cmd, format!("outputSpace: srgb|rec709|rec2020|p3|rec2100pq|rec2100hlg, not `{n}`")))?),
            };
        }
        if let Some(r) = p.get("renderer").or_else(|| p.get("gpuAcceleration")) {
            proj.settings.gpu_acceleration = match r {
                Value::Bool(b) => *b,
                Value::String(s) => match effectcraft_render::Backend::parse(s) {
                    Some(effectcraft_render::Backend::Cpu) => false,
                    Some(_) => true,
                    None => return Err(bad("file.projectSettings", format!("renderer: gpu|software, not `{s}`"))),
                },
                _ => return Err(bad("file.projectSettings", "renderer: gpu|software")),
            };
        }
        if let Some(t) = str_p(p, "timeDisplay") {
            proj.settings.time_display = effectcraft_project::TimeDisplayStyle::parse(t)
                .ok_or_else(|| bad("file.projectSettings", format!("timeDisplay: timecode|frames|feet35|feet16, not `{t}`")))?;
        }
        if let Some(f) = p.get("frameStart") {
            // Frame Count: After Effects offers Start at 0 and Start at 1 only. Scripts and dialog
            // number fields may send `1.0`.
            proj.settings.frame_start = match f.as_f64() {
                Some(0.0) => 0,
                Some(1.0) => 1,
                _ => return Err(bad(cmd, format!("frameStart: 0|1, not `{f}`"))),
            };
        }
        Ok(())
    })?;
    Ok(serde_json::to_value(&s.project.settings).unwrap_or_default())
}

/// Video Rendering and Effects: report or set the renderer (GPU Acceleration when a GPU
/// adapter exists, else Software Rendering).
fn render_backend(s: &mut Session, p: &Value) -> Result<Value> {
    if let Some(b) = p.get("backend").or_else(|| p.get("renderer")) {
        let gpu = match b {
            Value::Bool(b) => *b,
            Value::String(v) => match effectcraft_render::Backend::parse(v) {
                Some(effectcraft_render::Backend::Cpu) => false,
                Some(_) => true,
                None => return Err(bad("render.backend", format!("backend: gpu|cpu, not `{v}`"))),
            },
            _ => return Err(bad("render.backend", "backend: gpu|cpu")),
        };
        if gpu != s.project.settings.gpu_acceleration {
            s.edit("Project Settings", None, |proj, _| {
                proj.settings.gpu_acceleration = gpu;
                Ok(())
            })?;
        }
    }
    Ok(backend_status(s))
}

/// The renderer setting and what renders with it.
pub fn backend_status(s: &Session) -> Value {
    let adapter = s.accel.as_ref().map(|a| a.name());
    let gpu = s.project.settings.gpu_acceleration;
    // Why it renders on the CPU (#262).
    let why = if !gpu {
        Some("the project's renderer is Software Rendering".to_string())
    } else if adapter.is_none() {
        Some(s.accel_note.clone().unwrap_or_else(|| "no GPU compositor is attached".into()))
    } else {
        None
    };
    json!({
        "renderer": if gpu { "GPU Acceleration" } else { "Software Rendering" },
        "gpuAcceleration": gpu,
        "adapter": adapter,
        "active": if gpu && adapter.is_some() { "gpu" } else { "cpu" },
        "why": why,
    })
}

fn cycle_depth(s: &mut Session, _: &Value) -> Result<Value> {
    s.edit("Project Bit Depth", None, |proj, _| {
        proj.settings.bit_depth = proj.settings.bit_depth.next();
        Ok(())
    })?;
    Ok(json!(s.project.settings.bit_depth.label()))
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!("file.newProject", "New Project", ["File", "New"], Some("Cmd+Alt+N"), "{}", always, new_project),
        cmd!("file.openDemoProject", "Open Demo Project", ["Help"], None, "{}", always, demo),
        cmd!("file.open", "Open Project...", ["File"], Some("Cmd+O"), "{path}", always, open),
        cmd!("file.save", "Save", ["File"], Some("Cmd+S"), "{path?}", always, save),
        cmd!("file.saveAs", "Save As...", ["File", "Save As"], Some("Cmd+Shift+S"), "{path}", always, save_as),
        cmd!("file.incrementAndSave", "Increment and Save", ["File"], Some("Cmd+Alt+Shift+S"), "{}", has_path, increment_save),
        cmd!("file.revert", "Revert", ["File"], None, "{}", has_path, revert),
        cmd!(
            "file.import",
            "File...",
            ["File", "Import"],
            Some("Cmd+I"),
            "{paths: [string] (files or folders), sequence?: bool (the Sequence checkbox: true imports numbered stills of one run as one image sequence, one picked file bringing its whole run and several picked files that range; default false: picked or dropped files import as stills, as in After Effects; folders' runs import as sequences; false imports stills and a folder's files individually), alphabetical?: bool (Force Alphabetical Order: every image of that type in the folder, by name), preserveSequenceRuns?: bool (with alphabetical, sort within numbered runs and keep them separate), frameRate?: fps (image sequences; default Settings ▸ Import ▸ Sequence Footage), importAs?: footage|composition|compositionLayerSizes (Photoshop, PhotoCraft, PDF, Illustrator and EPS files), layer?: name|index (footage of one Photoshop layer), page?: number from 1 (PDF / Illustrator page), drag?: bool (dropped files: Settings ▸ Import ▸ Default Drag Import As; files import as stills unless sequence), addToComp?: bool (also add them to the active comp, at time?, index?, position? as in layer.addItem), newComp?: bool (make one new composition of the footage and solids imported, as file.newCompFromSelection with single; a layered file imported as a composition is that composition and gets no other; takes precedence over addToComp), background?: bool (probe the files in a background job, jobs.list / jobs.wait; returns {job}; with skipImported the job also reads the held files that changed or were not read since the project opened, and a file another import added meanwhile counts as held), skipImported?: bool (leave out files the project holds already as footage; the result's alreadyImported lists each one's path, item and folder, its order lists the footage items as the files were picked, those included, and with addToComp or newComp those items go into the comp in their places and intoComp is true)}",
            always,
            import_cmd
        ),
        cmd!(
            "file.projectSettings",
            "Project Settings...",
            ["File"],
            Some("Cmd+Alt+Shift+K"),
            "{bitDepth?: 8|16|32, colorEngine?: adobe|ocio, workingSpace?: none|srgb|rec709|rec2020|p3|acescg|aces2065, workingGamma?: 2.2|2.4 (with no working space), linearize?, blendLinear?, hdr?: clip|compand|toneMap, outputSpace?: srgb|rec709|rec2020|p3|rec2100pq|rec2100hlg, renderer?: gpu|software, timeDisplay?: timecode|frames|feet35|feet16, frameStart?: 0|1 (Frame Count: Start at 0 / Start at 1)}",
            always,
            project_settings
        ),
        cmd!("file.cycleBitDepth", "Cycle Project Bit Depth", [], None, "{}", always, cycle_depth),
        cmd!("render.backend", "Video Rendering and Effects", [], None, "{backend?: gpu|cpu}", always, render_backend),
    ]
}
