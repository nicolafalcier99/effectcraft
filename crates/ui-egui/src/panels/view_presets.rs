//! Saved 3D view presets (DESIGN §7b): the "Save as Preset" name dialog and the list in
//! Settings ▸ 3D ▸ View Presets, where a preset is renamed or deleted.
//!
//! Automation ids: `dialog.savePreset.name` / `.ok` / `.cancel`,
//! `settings.3d.viewPresets.{id}.name` / `.delete`.

use crate::i18n::{tr, tr_args};
use crate::theme::Tokens;
use crate::{Dialog, EffectcraftApp};
use egui::{Color32, RichText, vec2};
use serde_json::json;

/// The open "Save as Preset" dialog: the pane whose view is saved and the typed name.
#[derive(Clone, Debug, Default)]
pub struct SaveDraft {
    pub position: usize,
    pub name: String,
    /// Why the last Save was refused; shown until the name is edited.
    pub error: String,
}

/// The first "Preset {n}" no saved preset uses, counting from the number of presets plus one.
fn default_name(app: &EffectcraftApp) -> String {
    let names: Vec<&str> = app.session.prefs.three_d.view_presets.iter().map(|p| p.name.as_str()).collect();
    let mut n = names.len().saturating_add(1);
    loop {
        let name = tr_args("Preset {}", &[&n]);
        if !names.contains(&name.as_str()) {
            return name;
        }
        n = n.saturating_add(1);
    }
}

/// Open the name dialog to save the view of layout position `position` as a preset.
pub fn open_save(app: &mut EffectcraftApp, position: usize) {
    app.dialog_state.save_preset = SaveDraft { position, name: default_name(app), error: String::new() };
    app.dialog = Some(Dialog::SavePreset);
}

pub fn save_dialog(app: &mut EffectcraftApp, ctx: &egui::Context, t: &Tokens) {
    let mut d = app.dialog_state.save_preset.clone();
    let (mut ok, mut cancel) = (false, false);
    let (mut name, mut exists) = (String::new(), false);
    let height = if d.error.is_empty() { 130.0 } else { 170.0 };
    super::dialogs::modal(ctx, "Save as Preset", vec2(420.0, height), t, |ui| {
        ui.horizontal(|ui| {
            ui.label(tr("Name:"));
            let r = ui.add(egui::TextEdit::singleline(&mut d.name).desired_width(300.0));
            crate::widgets::focus_on_open(ui.ctx(), &r, &d.name);
            app.auto.add("dialog.savePreset.name", r.rect, &d.name);
            if r.changed() {
                d.error.clear();
            }
            // Enter in the field takes the name.
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                ok = true;
            }
        });
        // Read after the field took this frame's typing, so the button matches what is shown.
        name = d.name.trim().to_string();
        exists = app.session.prefs.three_d.view_presets.iter().any(|p| p.name == name);
        if !d.error.is_empty() {
            ui.add_space(6.0);
            ui.label(RichText::new(&d.error).color(t.warning));
        }
        ui.add_space(14.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let text = if exists { tr("Replace") } else { tr("Save") };
            let r = ui.add_enabled(!name.is_empty(), egui::Button::new(RichText::new(format!("  {text}  ")).color(Color32::WHITE)).fill(t.accent));
            app.auto.add("dialog.savePreset.ok", r.rect, text);
            ok |= r.clicked();
            let r = ui.button(tr("Cancel"));
            app.auto.add("dialog.savePreset.cancel", r.rect, "Cancel");
            cancel = r.clicked() || ctx.input(|i| i.key_pressed(egui::Key::Escape));
        });
    });
    app.dialog_state.save_preset = d.clone();
    // An empty name is not saved: the button is off and Enter does nothing.
    if ok && !name.is_empty() {
        let params = json!({"name": name, "position": d.position, "replace": exists});
        // A refused save keeps the dialog open and says why.
        match app.session.execute("view.savePreset", params) {
            Ok(_) => cancel = true,
            Err(e) => app.dialog_state.save_preset.error = e.to_string(),
        }
    }
    if cancel {
        app.dialog = None;
    }
}

/// Settings ▸ 3D ▸ View Presets: a name field and a Delete button per preset; nothing when there
/// are none.
pub fn settings_ui(app: &mut EffectcraftApp, ui: &mut egui::Ui, t: &Tokens) {
    // Cancel must never set the next preset id back.
    let next_id = app.session.prefs.three_d.view_preset_next_id;
    if let Some(snap) = app.dialog_state.prefs_snapshot.as_mut() {
        snap.three_d.view_preset_next_id = snap.three_d.view_preset_next_id.max(next_id);
    }
    let presets: Vec<(u32, String)> = app.session.prefs.three_d.view_presets.iter().map(|p| (p.id, p.name.clone())).collect();
    if presets.is_empty() {
        return;
    }
    ui.add_space(6.0);
    ui.label(RichText::new(tr("View Presets")).font(Tokens::semibold(12.5)).color(t.tab_text_active));
    ui.separator();
    let mut changed = false;
    // Why the last rename or delete was refused, with the pass it was last shown in: it stays
    // while the page does, and until a name field is taken up again.
    let error_id = egui::Id::unique("view-preset-error");
    let pass = ui.ctx().cumulative_pass_nr();
    let mut error = ui.ctx().data(|d| d.get_temp::<(String, u64)>(error_id)).filter(|(_, at)| at.saturating_add(1) >= pass).map(|(e, _)| e);
    for (id, name) in presets {
        ui.horizontal(|ui| {
            let draft_id = egui::Id::unique(("view-preset-name", id));
            let field_id = egui::Id::unique(("view-preset-field", id));
            // The typed draft only exists while the field is being edited; otherwise it shows the
            // preset's current name, whatever changed it.
            let editing = ui.memory(|m| m.has_focus(field_id));
            let mut text = if editing { ui.ctx().data(|d| d.get_temp::<String>(draft_id)).unwrap_or_else(|| name.clone()) } else { name.clone() };
            let r = ui.add(egui::TextEdit::singleline(&mut text).id(field_id).desired_width(240.0));
            app.auto.add(&format!("settings.3d.viewPresets.{id}.name"), r.rect, &text);
            if r.gained_focus() {
                error = None;
            }
            if r.lost_focus() {
                ui.ctx().data_mut(|d| d.remove::<String>(draft_id));
                if text.trim() != name {
                    match app.session.execute("view.renamePreset", json!({"id": id, "name": text})) {
                        Ok(_) => {
                            changed = true;
                            error = None;
                        }
                        Err(e) => error = Some(e.to_string()),
                    }
                }
            } else if r.has_focus() {
                ui.ctx().data_mut(|d| d.insert_temp(draft_id, text));
            } else {
                ui.ctx().data_mut(|d| d.remove::<String>(draft_id));
            }
            let r = ui.button(tr("Delete"));
            app.auto.add(&format!("settings.3d.viewPresets.{id}.delete"), r.rect, "Delete");
            if r.clicked() {
                match app.session.execute("view.deletePreset", json!({"id": id})) {
                    Ok(_) => changed = true,
                    Err(e) => error = Some(e.to_string()),
                }
            }
        });
    }
    if let Some(e) = &error {
        ui.label(RichText::new(e).color(t.warning));
    }
    ui.ctx().data_mut(|d| match error {
        Some(e) => {
            d.insert_temp(error_id, (e, pass));
        }
        None => {
            d.remove::<(String, u64)>(error_id);
        }
    });
    // The commands save the presets at once, so Cancel must not bring them back.
    if changed && let Some(snap) = app.dialog_state.prefs_snapshot.as_mut() {
        snap.three_d.view_presets = app.session.prefs.three_d.view_presets.clone();
    }
}
