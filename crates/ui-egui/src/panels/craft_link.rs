//! File ▸ Craft Link ▸ Import FilmCraft Sequence… from the menu: once a FilmCraft project is
//! picked in the file dialog, this dialog lists its sequences (`link.listTargets`: name, size,
//! frame rate, length), the user ticks the ones wanted, and Import runs `link.importSequence`
//! with them (one undo step). A sequence comes in as footage that follows the project (a dynamic
//! link: saving in FilmCraft updates the picture here). Both commands run as background jobs, so
//! the window stays live while FilmCraft starts as a helper and answers; the dialog waits for the
//! job's record. What goes wrong (FilmCraft not found, a project that cannot be read, an import
//! that fails) is shown in the dialog, which stays open. Agents running `link.importSequence`
//! with `engine.execute` are never asked: without `targets` they get every sequence.
//!
//! The parameters this dialog sends: `link.listTargets {project, background}` and
//! `link.importSequence {project, targets, background}` (`targets`: the ticked sequences' ids).
//!
//! Automation ids: `dialog.craftLinkImport.sequence.<id>`, `dialog.craftLinkImport.selectAll`,
//! `dialog.craftLinkImport.deselectAll`, `dialog.craftLinkImport.refresh`,
//! `dialog.craftLinkImport.choose`, `dialog.craftLinkImport.error.<n>`,
//! `dialog.craftLinkImport.import`, `dialog.craftLinkImport.cancel`.

use crate::i18n::{tr, tr_args};
use egui::{Color32, vec2};
use serde_json::{Value, json};

use crate::automation::Registry;
use crate::theme::Tokens;
use crate::{Dialog, EffectcraftApp};

const LIST: &str = "link.listTargets";
const IMPORT: &str = "link.importSequence";
/// The most characters of a sequence's name and of an error the dialog shows, and the most error
/// lines: the text comes from a project file by way of the other application, so it is not
/// trusted to be short.
const MAX_NAME: usize = 120;
const MAX_ERROR: usize = 600;
const MAX_ERRORS: usize = 12;

/// Text from the other application, fit to show: control characters (a line break in a name)
/// become spaces and what is past `max` characters is cut, with an ellipsis saying so.
fn shown(text: &str, max: usize) -> String {
    let mut out: String = text.chars().take(max).map(|c| if c.is_control() { ' ' } else { c }).collect();
    if text.chars().nth(max).is_some() {
        out.push('…');
    }
    out
}

/// Add an error sentence to the dialog: the translated `sentence` with `why` in its place.
fn fail(d: &mut ImportState, sentence: &str, why: &str) {
    d.errors.push(tr_args(sentence, &[&shown(why, MAX_ERROR)]));
}

/// One sequence of the FilmCraft project, as `link.listTargets` reports it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sequence {
    /// The sequence's id in the project file: what `link.importSequence` takes in `targets`.
    pub id: String,
    pub name: String,
    pub width: u64,
    pub height: u64,
    /// Frame rate as a fraction (25/1, 30000/1001).
    pub rate: (u32, u32),
    /// Length in frames at `rate`.
    pub frames: i64,
    /// Ticked for import.
    pub checked: bool,
}

/// The Import FilmCraft Sequence dialog (`dialog_state.craft_link`).
#[derive(Clone, Debug, Default)]
pub struct ImportState {
    /// The FilmCraft project picked; empty while the dialog is closed.
    pub path: String,
    pub sequences: Vec<Sequence>,
    /// What went wrong, as sentences the dialog shows.
    pub errors: Vec<String>,
    /// Whether the list was asked for and answered (it may have failed: see `errors`).
    pub listed: bool,
    /// The background job the dialog waits for (`task:<n>`): the list, or the import.
    pub job: Option<String>,
    /// Whether `job` is the import (else it is the list).
    pub importing: bool,
    /// Opened by a drop or paste on a composition: the sequences imported become layers of it
    /// too (`panels::craft_link_in`).
    pub place: Option<super::craft_link_in::Place>,
    /// The items the last whole import stands for (made or already linked), for `place`.
    pub linked: Vec<u64>,
}

/// The project a command names: `project`, as the Craft Link commands call it (`path` is read
/// too, for a caller that hands over a picked file under the usual key).
fn project_of(params: &Value) -> Option<&str> {
    params.get("project").or_else(|| params.get("path")).and_then(Value::as_str).filter(|p| !p.is_empty())
}

/// Whether command `id` with `params` needs the dialog first: Import FilmCraft Sequence with a
/// project and no choice of sequences (`targets` or `target`). When it does, the dialog opens on
/// that project and the caller must not run the command.
pub fn guard(app: &mut EffectcraftApp, id: &str, params: &Value) -> bool {
    if id != IMPORT || params.get("targets").is_some() || params.get("target").is_some() {
        return false;
    }
    let Some(path) = project_of(params) else { return false };
    // Another project picked from the open dialog (Choose Project...): the composition it was
    // opened for, and what it has imported for it already, stay.
    let kept = (app.dialog == Some(Dialog::CraftLinkImport)).then(|| {
        let d = &mut app.dialog_state.craft_link;
        (d.place.take(), std::mem::take(&mut d.linked))
    });
    open(app, path);
    if let Some((place, linked)) = kept {
        app.dialog_state.craft_link.place = place;
        app.dialog_state.craft_link.linked = linked;
    }
    true
}

/// The dialog asked for by a frontend event (`Event::Frontend` with the project), for an engine
/// command that wants the user to choose the sequences.
pub fn from_frontend(app: &mut EffectcraftApp, params: &Value) -> Result<Value, String> {
    let path = project_of(params).ok_or("missing `project` (.fcproj)")?;
    open(app, path);
    Ok(json!({"dialog": "craftLinkImport"}))
}

/// Open the dialog on the FilmCraft project at `path`. Its sequences are asked for when the
/// dialog shows.
pub fn open(app: &mut EffectcraftApp, path: &str) {
    app.dialog_state.craft_link = ImportState { path: path.to_string(), ..ImportState::default() };
    app.dialog = Some(Dialog::CraftLinkImport);
}

/// The sequences in the answer of `link.listTargets`: its `targets` (the link's own description
/// of a target: `id`, `name`, `width`, `height`, `frameRate {num, den}`, `frames`). An entry
/// without an id cannot be imported and is left out, as is a second entry with an id already
/// listed. The name is for showing only (cut to [`MAX_NAME`]); the id is what gets imported.
pub fn sequences(result: &Value) -> Vec<Sequence> {
    let Some(list) = result.get("targets").and_then(Value::as_array) else { return Vec::new() };
    let mut seen = std::collections::HashSet::new();
    list.iter()
        .filter_map(|t| {
            let id = match t.get("id") {
                Some(Value::String(s)) if !s.is_empty() => s.clone(),
                Some(Value::Number(n)) => n.to_string(),
                _ => return None,
            };
            let number = |v: Option<&Value>| v.and_then(Value::as_u64).unwrap_or(0);
            let part = |k: &str| u32::try_from(number(t.get("frameRate").and_then(|r| r.get(k)))).unwrap_or(0);
            if !seen.insert(id.clone()) {
                return None;
            }
            let name = shown(t.get("name").and_then(Value::as_str).filter(|n| !n.is_empty()).unwrap_or(id.as_str()), MAX_NAME);
            Some(Sequence {
                name,
                width: number(t.get("width")),
                height: number(t.get("height")),
                rate: (part("num"), part("den")),
                frames: t.get("frames").and_then(Value::as_i64).unwrap_or(0),
                id,
                checked: false,
            })
        })
        .collect()
}

/// A frame rate as people read it: `25`, `29.97`; a dash when the project gave none.
fn rate_text(rate: (u32, u32)) -> String {
    let (num, den) = rate;
    if num == 0 || den == 0 {
        return "—".to_string();
    }
    if num % den == 0 {
        return (num / den).to_string();
    }
    format!("{:.2}", f64::from(num) / f64::from(den))
}

/// A length in frames as hours:minutes:seconds:frames, counted at the rate's nearest whole
/// number of frames a second (30 for 29.97); a dash when the project gave no rate.
fn length_text(frames: i64, rate: (u32, u32)) -> String {
    let (num, den) = (i64::from(rate.0), i64::from(rate.1));
    if num == 0 || den == 0 {
        return "—".to_string();
    }
    let base = ((num + den / 2) / den).max(1);
    let frames = frames.max(0);
    let (seconds, rest) = (frames / base, frames % base);
    format!("{}:{:02}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60, rest)
}

/// What `link.importSequence` is run with: the project and the ticked sequences' ids.
fn import_params(d: &ImportState) -> Value {
    let targets: Vec<&str> = d.sequences.iter().filter(|s| s.checked).map(|s| s.id.as_str()).collect();
    json!({"project": d.path, "targets": targets, "background": true})
}

/// The problems a command that answered still reports in an `errors` list.
fn reported_errors(result: &Value) -> Vec<String> {
    result.get("errors").and_then(Value::as_array).map(|e| e.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default()
}

/// The background job a command started (`{"job": "task:<n>"}`), when it did not answer at once.
fn job_of(answer: &Value) -> Option<String> {
    answer.get("job").and_then(Value::as_str).map(str::to_string)
}

/// The list arrived. A project with one sequence has it ticked.
fn listed(d: &mut ImportState, result: &Value) {
    d.listed = true;
    d.sequences = sequences(result);
    if let [only] = d.sequences.as_mut_slice() {
        only.checked = true;
    }
}

/// The list could not be had: say why, in the dialog.
fn list_failed(d: &mut ImportState, why: &str) {
    d.listed = true;
    d.sequences.clear();
    fail(d, "Could not read the sequences: {}", why);
}

/// Ask for the project's sequences, as a background job (FilmCraft starts as a helper: seconds).
fn start_list(app: &mut EffectcraftApp, d: &mut ImportState) {
    d.errors.clear();
    d.importing = false;
    match app.session.execute(LIST, json!({"project": d.path, "background": true})) {
        Ok(r) => match job_of(&r) {
            Some(job) => d.job = Some(job),
            None => listed(d, &r),
        },
        Err(e) => list_failed(d, &e.to_string()),
    }
}

/// The import answered. Returns whether everything came in (the dialog can close); what did not
/// is said in the dialog. Importing again is safe: a sequence already linked is not made twice.
fn imported(d: &mut ImportState, result: &Value) -> bool {
    let errors = reported_errors(result);
    for e in errors.iter().take(MAX_ERRORS) {
        fail(d, "Could not import: {}", e);
    }
    if errors.len() > MAX_ERRORS {
        d.errors.push(tr_args("{} more could not be imported.", &[&(errors.len() - MAX_ERRORS)]));
    }
    // What came in is placed when the dialog closes, also after a partial import.
    for id in super::craft_link_in::linked_items(result) {
        if !d.linked.contains(&id) {
            d.linked.push(id);
        }
    }
    d.errors.is_empty()
}

/// Import the ticked sequences, as a background job. Returns whether the dialog can close now
/// (only when the command answered at once, without a job).
fn start_import(app: &mut EffectcraftApp, ctx: &egui::Context, d: &mut ImportState) -> bool {
    d.errors.clear();
    match crate::menus::run_engine(app, ctx, IMPORT, import_params(d)) {
        Ok(r) => match job_of(&r) {
            Some(job) => {
                d.job = Some(job);
                d.importing = true;
                false
            }
            None => imported(d, &r),
        },
        Err(e) => {
            fail(d, "Could not import: {}", &e);
            false
        }
    }
}

/// Whether background job `job` (`task:<n>`) is still running.
fn running(app: &EffectcraftApp, job: &str) -> bool {
    let n = job.strip_prefix("task:").and_then(|n| n.parse::<u64>().ok());
    n.is_some_and(|n| app.session.tasks.iter().any(|t| t.id == n))
}

/// The job the dialog waited for is neither running nor in the job log (the log keeps the last
/// 50 records): say so instead of waiting for ever.
fn lost(d: &mut ImportState) {
    d.job = None;
    if std::mem::take(&mut d.importing) {
        d.errors.push(tr("The import's result was lost: look in the Project panel before importing again.").to_string());
    } else {
        list_failed(d, tr("the answer was lost"));
    }
}

/// Look whether the job the dialog waits for has finished (the frame loop applies finished jobs
/// and keeps their records in the session's job log). Returns whether the dialog can close.
fn poll(app: &EffectcraftApp, d: &mut ImportState) -> bool {
    let Some(job) = d.job.clone() else { return false };
    let Some(rec) = app.session.job_log.iter().rev().find(|r| r.id == job) else {
        if !running(app, &job) {
            lost(d);
        }
        return false;
    };
    d.job = None;
    let importing = std::mem::take(&mut d.importing);
    let why = if rec.message.is_empty() { rec.status.as_str() } else { rec.message.as_str() };
    match (rec.status == "done", importing) {
        (true, true) => imported(d, &rec.result),
        (true, false) => {
            listed(d, &rec.result);
            false
        }
        (false, true) => {
            fail(d, "Could not import: {}", why);
            false
        }
        (false, false) => {
            list_failed(d, why);
            false
        }
    }
}

/// Stop the job the dialog waits for (Cancel, Refresh, another project).
fn cancel_job(app: &mut EffectcraftApp, d: &mut ImportState) {
    if let Some(job) = d.job.take() {
        // A job that just finished cannot be cancelled: nothing to say then.
        let _ = app.session.execute("jobs.cancel", json!({"job": job}));
    }
    d.importing = false;
}

/// What the user asked for in one pass of the dialog.
#[derive(Default)]
struct Answer {
    import: bool,
    close: bool,
    refresh: bool,
    choose: bool,
}

/// Whether Import has something to do: the list is in, nothing is running, a sequence is ticked.
fn ready(d: &ImportState) -> bool {
    d.listed && d.job.is_none() && d.sequences.iter().any(|s| s.checked)
}

/// The project the dialog lists, and the button that picks another one (not while an import
/// runs: picking would stop it half way without a word).
fn project_row(ui: &mut egui::Ui, auto: &mut Registry, t: &Tokens, d: &ImportState, answer: &mut Answer) {
    ui.horizontal(|ui| {
        let r = ui.add_enabled(!d.importing, egui::Button::new(tr("Choose Project...")));
        auto.add("dialog.craftLinkImport.choose", r.rect, "Choose Project...");
        answer.choose |= r.clicked();
        ui.add(egui::Label::new(egui::RichText::new(d.path.as_str()).color(t.text_dim).size(11.0)).truncate());
    });
}

/// The sequences, one row each: a check box with the name, then size, frame rate and length.
fn sequence_rows(ui: &mut egui::Ui, auto: &mut Registry, t: &Tokens, d: &mut ImportState) {
    let idle = d.job.is_none();
    egui::ScrollArea::vertical().max_height(200.0).show(ui, |ui| {
        egui::Grid::new("craft-link-sequences").num_columns(4).spacing([18.0, 7.0]).show(ui, |ui| {
            for head in [tr("Sequence"), tr("Size"), tr("Frame Rate"), tr("Length")] {
                ui.label(egui::RichText::new(head).color(t.text_dim).size(11.0));
            }
            ui.end_row();
            for s in &mut d.sequences {
                let size = format!("{} × {}", s.width, s.height);
                let rate = tr_args("{} fps", &[&rate_text(s.rate)]);
                let length = length_text(s.frames, s.rate);
                let r = ui.add_enabled(idle, crate::widgets::DragCheckbox::new(&mut s.checked, s.name.as_str()));
                // The name read out starts with the visible label and carries the rest of the row.
                let spoken = tr_args("{}, {}, {}, length {}", &[&s.name, &size, &rate, &length]);
                crate::a11y::check_box(&r, &spoken, s.checked, idle);
                auto.add_response(&format!("dialog.craftLinkImport.sequence.{}", s.id), &r, &s.name);
                ui.label(egui::RichText::new(size).color(t.text));
                ui.label(egui::RichText::new(rate).color(t.text));
                ui.label(egui::RichText::new(length).color(t.text));
                ui.end_row();
            }
        });
    });
}

/// Select All and Deselect All, under a list of several sequences.
fn select_buttons(ui: &mut egui::Ui, auto: &mut Registry, d: &mut ImportState) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let r = ui.button(tr("Select All"));
        auto.add("dialog.craftLinkImport.selectAll", r.rect, "Select All");
        if r.clicked() {
            d.sequences.iter_mut().for_each(|s| s.checked = true);
        }
        let r = ui.button(tr("Deselect All"));
        auto.add("dialog.craftLinkImport.deselectAll", r.rect, "Deselect All");
        if r.clicked() {
            d.sequences.iter_mut().for_each(|s| s.checked = false);
        }
    });
}

/// A line that says the dialog is waiting for FilmCraft.
fn waiting(ui: &mut egui::Ui, t: &Tokens, text: &str) {
    ui.horizontal(|ui| {
        ui.spinner();
        ui.label(egui::RichText::new(text).color(t.text_dim));
    });
}

/// What went wrong. Each sentence says what failed (the colour only underlines it) and is an
/// alert for assistive technology, as it appears away from the focus.
fn error_lines(ui: &mut egui::Ui, auto: &mut Registry, t: &Tokens, d: &ImportState) {
    if d.errors.is_empty() {
        return;
    }
    ui.add_space(8.0);
    for (i, e) in d.errors.iter().enumerate() {
        let r = ui.label(egui::RichText::new(e.as_str()).color(t.danger));
        crate::a11y::role_name(&r, egui::accesskit::Role::Alert, e);
        auto.add(&format!("dialog.craftLinkImport.error.{i}"), r.rect, e);
    }
}

/// Refresh on the left (read the project again: after a save in FilmCraft, or once an error is
/// put right), Cancel and Import on the right. Import waits for a ticked sequence.
fn buttons(ui: &mut egui::Ui, auto: &mut Registry, t: &Tokens, d: &ImportState, answer: &mut Answer) {
    ui.horizontal(|ui| {
        let r = ui.add_enabled(d.listed && d.job.is_none(), egui::Button::new(tr("Refresh")));
        auto.add("dialog.craftLinkImport.refresh", r.rect, "Refresh");
        answer.refresh |= r.clicked();
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let r = ui.add_enabled(ready(d), egui::Button::new(egui::RichText::new(tr("  Import  ")).color(Color32::WHITE)).fill(t.accent));
            auto.add("dialog.craftLinkImport.import", r.rect, "Import");
            answer.import |= r.clicked();
            let r = ui.button(tr("Cancel"));
            auto.add("dialog.craftLinkImport.cancel", r.rect, "Cancel");
            answer.close |= r.clicked();
        });
    });
}

/// The dialog's height for what it shows, so it ends under its buttons as the app's other dialogs
/// do (a fixed height left half of it empty with one sequence): the frame, title, two lines of
/// intro, the project row and the buttons, then the list (at most what its scroll area shows),
/// Select All, the waiting lines and the errors. It is the least height: text a language wraps
/// onto more lines grows the dialog past it.
fn dialog_height(d: &ImportState) -> f32 {
    /// A list row (a check box) and the grid's spacing; the column heads.
    const ROW: f32 = 25.0;
    const HEADS: f32 = 16.0;
    /// The list's scroll area stops growing here (`sequence_rows`).
    const LIST_MAX: f32 = 200.0;
    /// A spinner line (`waiting`).
    const WAIT: f32 = 22.0;
    /// An error wraps at about this many characters, a line this high.
    const ERROR_CHARS: usize = 85;
    const ERROR_LINE: f32 = 17.0;
    // (190 left the buttons cut and a scroll bar with one sequence: E-e-drop-fcproj-opens-dialog.png.)
    let mut h = 206.0;
    if !d.listed {
        h += WAIT;
    } else if !d.sequences.is_empty() {
        h += (HEADS + ROW * d.sequences.len() as f32).min(LIST_MAX);
        if d.sequences.len() > 1 && d.job.is_none() {
            h += 30.0;
        }
    } else if d.errors.is_empty() {
        h += 20.0;
    }
    if d.importing {
        h += 6.0 + WAIT;
    }
    if !d.errors.is_empty() {
        let lines: usize = d.errors.iter().map(|e| e.chars().count().div_ceil(ERROR_CHARS).max(1)).sum();
        h += 8.0 + ERROR_LINE * lines as f32;
    }
    h
}

/// Everything inside the dialog's frame.
fn body(ui: &mut egui::Ui, auto: &mut Registry, t: &Tokens, d: &mut ImportState, answer: &mut Answer) {
    let intro = tr("Each sequence you import becomes footage that follows the FilmCraft project: save there and the picture here updates.");
    ui.label(egui::RichText::new(intro).color(t.tab_text_active));
    ui.add_space(8.0);
    project_row(ui, auto, t, d, answer);
    ui.add_space(8.0);
    if !d.listed {
        waiting(ui, t, tr("Reading the project with FilmCraft..."));
    } else if !d.sequences.is_empty() {
        sequence_rows(ui, auto, t, d);
        if d.sequences.len() > 1 && d.job.is_none() {
            select_buttons(ui, auto, d);
        }
    } else if d.errors.is_empty() {
        ui.label(egui::RichText::new(tr("This FilmCraft project has no sequences.")).color(t.tab_text_active));
    }
    if d.importing {
        ui.add_space(6.0);
        waiting(ui, t, tr("Importing from FilmCraft..."));
    }
    error_lines(ui, auto, t, d);
    ui.add_space(14.0);
    buttons(ui, auto, t, d, answer);
}

/// Draw the dialog: the project, its sequences with a check box each, what went wrong, and
/// Cancel / Import (Escape cancels, Enter imports).
pub fn show(app: &mut EffectcraftApp, ctx: &egui::Context, t: &Tokens) {
    let mut d = app.dialog_state.craft_link.clone();
    if d.path.is_empty() {
        app.dialog = None;
        return;
    }
    if !d.listed && d.job.is_none() {
        start_list(app, &mut d);
    }
    let done = poll(app, &mut d);
    if d.job.is_some() {
        // The job's record arrives on a later frame: keep them coming.
        ctx.request_repaint();
    }
    let mut answer = Answer { close: done, ..Answer::default() };
    super::dialogs::modal_vertical(ctx, "Import FilmCraft Sequence", vec2(600.0, dialog_height(&d)), t, |ui| {
        body(ui, &mut app.auto, t, &mut d, &mut answer);
    });
    if !answer.import && !answer.close && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        answer.close = true;
    }
    // Enter imports, unless a control has the focus: there Enter presses that control (a check
    // box ticked from the keyboard must not start the import).
    let unfocused = ctx.memory(|m| m.focused().is_none());
    if !answer.import && !answer.close && unfocused && ready(&d) && super::dialogs::ui_enter(ctx) {
        answer.import = true;
    }
    finish(app, ctx, d, &answer);
}

/// Cancel the dialog from outside its own pass (Escape in the shortcuts): what the Cancel button
/// does. A running import is stopped, and what already came in is placed.
pub(crate) fn close(app: &mut EffectcraftApp, ctx: &egui::Context) {
    let mut d = app.dialog_state.craft_link.clone();
    // (An answer that arrived since the dialog's last pass is taken in first.)
    poll(app, &mut d);
    finish(app, ctx, d, &Answer { close: true, ..Answer::default() });
}

/// Act on the pass's answer: read the list again, import, close, or pick another project.
fn finish(app: &mut EffectcraftApp, ctx: &egui::Context, mut d: ImportState, answer: &Answer) {
    if answer.refresh {
        cancel_job(app, &mut d);
        d.listed = false;
        d.errors.clear();
    }
    let mut close = answer.close;
    if answer.import && !close && ready(&d) {
        close = start_import(app, ctx, &mut d);
    }
    if close {
        cancel_job(app, &mut d);
        super::craft_link_in::place_after_import(app, ctx, &d);
        app.dialog_state.craft_link = ImportState::default();
        // An import may have opened a dialog of its own: only this one is closed.
        if app.dialog == Some(Dialog::CraftLinkImport) {
            app.dialog = None;
        }
        return;
    }
    if answer.choose {
        cancel_job(app, &mut d);
    }
    app.dialog_state.craft_link = d;
    // Another project: the file dialog again; its answer opens this dialog on the new project.
    if answer.choose
        && let Err(e) = crate::menus::invoke(app, ctx, IMPORT, json!({}))
    {
        app.dialog_state.craft_link.errors = vec![shown(&e, MAX_ERROR)];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_read_as_the_link_describes_a_target() {
        let result = json!({
            "app": "FilmCraft",
            "stamp": {"size": 10, "mtimeNs": 20},
            "targets": [
                {"id": "7", "name": "Main Cut", "width": 1920, "height": 1080, "frameRate": {"num": 30000, "den": 1001}, "frames": 300, "hasAlpha": false},
                {"name": "no id, cannot be imported"},
            ],
        });
        let mut d = ImportState { path: "/p/film.fcproj".into(), ..ImportState::default() };
        listed(&mut d, &result);
        assert_eq!(d.sequences.len(), 1, "{:?}", d.sequences);
        let s = &d.sequences[0];
        assert_eq!((s.id.as_str(), s.name.as_str(), s.width, s.height), ("7", "Main Cut", 1920, 1080));
        assert!(s.checked, "the only sequence of a project is ticked");
        assert_eq!(rate_text(s.rate), "29.97");
        assert_eq!(length_text(s.frames, s.rate), "0:00:10:00");
        assert_eq!(import_params(&d), json!({"project": "/p/film.fcproj", "targets": ["7"], "background": true}));
        // A project that gave no rate shows a dash instead of dividing by zero.
        assert_eq!(length_text(300, (0, 0)), "—");
        assert!(sequences(&json!({"targets": "nonsense"})).is_empty());
    }

    #[test]
    fn a_project_without_a_choice_of_sequences_asks_and_a_choice_does_not() {
        let mut app = EffectcraftApp::new(effectcraft_engine::Session::default());
        assert!(!guard(&mut app, IMPORT, &json!({})), "no project yet: the file dialog comes first");
        assert!(!guard(&mut app, IMPORT, &json!({"project": "/p/film.fcproj", "targets": ["7"]})));
        assert!(!guard(&mut app, IMPORT, &json!({"path": "/p/film.fcproj", "target": "Main Cut"})));
        assert!(!guard(&mut app, "file.importProject", &json!({"path": "/p/film.fcproj"})));
        assert!(app.dialog.is_none());
        assert!(guard(&mut app, IMPORT, &json!({"project": "/p/film.fcproj"})));
        assert_eq!(app.dialog, Some(Dialog::CraftLinkImport));
        let st = &app.dialog_state.craft_link;
        assert_eq!(st.path, "/p/film.fcproj");
        assert!(!st.listed && st.job.is_none() && st.sequences.is_empty(), "the list is asked for when the dialog shows");
    }

    #[test]
    fn text_from_filmcraft_is_cut_and_a_job_that_is_nowhere_ends_the_wait() {
        let long = "é".repeat(MAX_NAME * 3);
        let list = sequences(&json!({"targets": [{"id": "1", "name": format!("A\n{long}")}, {"id": "1", "name": "twice"}]}));
        assert_eq!(list.len(), 1, "an id is listed once");
        assert!(list[0].name.chars().count() <= MAX_NAME + 1 && !list[0].name.contains('\n'), "{}", list[0].name.len());
        let app = EffectcraftApp::new(effectcraft_engine::Session::default());
        let mut d = ImportState { path: "/p/film.fcproj".into(), job: Some("task:999".into()), ..ImportState::default() };
        assert!(!poll(&app, &mut d));
        assert!(d.job.is_none() && d.listed && !d.errors.is_empty(), "neither running nor in the log: an error, not a spinner for ever");
    }

    /// Choose Project... goes through the file dialog and back into `guard`.
    #[test]
    fn choosing_another_project_keeps_the_composition_and_what_came_in() {
        let mut app = EffectcraftApp::new(effectcraft_engine::Session::default());
        let ctx = egui::Context::default();
        let place = crate::panels::craft_link_in::Place { comp: 7, position: None };
        crate::panels::craft_link_in::open_for(&mut app, "/p/film.fcproj", Some(place.clone()));
        app.dialog_state.craft_link.linked = vec![3];
        app.hooks.pick_files = Some(Box::new(|_| vec!["/p/other.fcproj".to_string()]));
        let d = app.dialog_state.craft_link.clone();
        finish(&mut app, &ctx, d, &Answer { choose: true, ..Answer::default() });
        let st = &app.dialog_state.craft_link;
        assert_eq!(st.path, "/p/other.fcproj", "{:?}", st.errors);
        assert_eq!((&st.place, st.linked.as_slice()), (&Some(place), [3].as_slice()));
    }

    /// Escape in the shortcuts is the Cancel button: it stops the job and places what came in.
    #[test]
    fn escape_stops_the_import_and_places_what_came_in() {
        let mut app = EffectcraftApp::new(effectcraft_engine::Session::default());
        let ctx = egui::Context::default();
        open(&mut app, "/p/film.fcproj");
        let d = &mut app.dialog_state.craft_link;
        d.listed = true;
        d.job = Some("task:999".into());
        d.importing = true;
        d.linked = vec![999_999];
        d.place = Some(crate::panels::craft_link_in::Place { comp: 999_999, position: None });
        close(&mut app, &ctx);
        assert!(app.dialog.is_none());
        assert!(app.dialog_state.craft_link.path.is_empty() && app.dialog_state.craft_link.job.is_none(), "the dialog's state is dropped");
        assert!(!app.ui.status.is_empty(), "what came in went to be placed (in a comp that is gone: it says so)");
    }

    #[test]
    fn a_failed_import_is_said_in_the_dialog_and_keeps_it_open() {
        let mut d = ImportState { path: "/p/film.fcproj".into(), listed: true, ..ImportState::default() };
        assert!(!imported(&mut d, &json!({"items": [3], "errors": ["Outro: cannot be read"]})));
        assert!(d.errors.iter().any(|e| e.contains("Outro")), "{:?}", d.errors);
        d.errors.clear();
        assert!(imported(&mut d, &json!({"items": [3, 4], "errors": []})), "nothing failed: the dialog closes");
    }

    /// The dialog is as tall as what it shows: one sequence makes a low dialog (the fixed 400 px
    /// one was half empty), more sequences and errors a taller one, and a long list stops growing
    /// where its scroll area does.
    #[test]
    fn the_dialog_is_as_tall_as_its_content() {
        let seq = |n: usize| Sequence { id: n.to_string(), name: format!("S{n}"), checked: true, ..Sequence::default() };
        let with = |n: usize| ImportState { path: "/p/film.fcproj".into(), listed: true, sequences: (0..n).map(seq).collect(), ..ImportState::default() };
        let one = dialog_height(&with(1));
        assert!(one < 300.0, "{one}");
        assert!(dialog_height(&with(3)) > one);
        let mut failed = with(1);
        failed.errors = vec!["x".repeat(300)];
        assert!(dialog_height(&failed) > one);
        assert_eq!(dialog_height(&with(40)), dialog_height(&with(80)), "the list scrolls past its cap");
    }
}
