//! The viewing setup remembered for each project file, without a Save: how many views the viewer
//! shows, the view of every position and the edited angles of each comp. It is written to the
//! settings folder as it changes (the viewing setup is editor state, so changing it does not make
//! the project unsaved) and put back when that file is opened again. The project file records the
//! same setup when it is saved, for a copy opened elsewhere ([`effectcraft_project::SavedView`]).

use effectcraft_render::three_d::Views3D;
use serde_json::{Value, json};

use crate::Session;

/// The settings entry holding the setups.
const FILE: &str = "view-setups.json";
/// The projects remembered, the most recently changed first.
const MAX_PROJECTS: usize = 200;
/// The largest store (bytes): the oldest projects go to stay within it. A bigger one is not read,
/// and not written over.
const MAX_BYTES: usize = 4 << 20;
/// Seconds between looks at whether the setup changed.
const EVERY: f64 = 1.0;

/// What [`Session::sync_view_setup`] wrote last.
#[derive(Default)]
pub struct Sync {
    checked: Option<f64>,
    /// The project's path, its file's stamp and the setup.
    written: Option<(String, Option<String>, String)>,
}

/// The remembered setups; an error when there is a store that can't be read.
fn read_store(s: &Session) -> std::io::Result<Vec<Value>> {
    let Some(c) = &s.config else { return Ok(vec![]) };
    let Some(text) = c.read_bounded(FILE, MAX_BYTES)? else { return Ok(vec![]) };
    Ok(serde_json::from_str::<Value>(&text).ok().and_then(|v| v.get("projects").and_then(Value::as_array).cloned()).unwrap_or_default())
}

/// Drop the oldest entries (the last ones) until the store is within [`MAX_BYTES`].
fn trim_to_size(projects: &mut Vec<Value>) {
    let mut room = MAX_BYTES - r#"{"projects":[]}"#.len();
    let fitting = projects.iter().take_while(|e| {
        // (one more for the comma)
        let size = e.to_string().len() + 1;
        let fits = size <= room;
        room = room.saturating_sub(size);
        fits
    });
    let keep = fitting.count();
    projects.truncate(keep);
}

/// The stamp of the open project's file as the store keeps it (`length:modified`).
fn file_stamp(s: &Session) -> Option<String> {
    s.project_stamp.map(|(len, modified)| format!("{len}:{modified}"))
}

impl Session {
    /// The setup of the project now open: `{"viewLayout", "views3d"}`.
    fn view_setup(&self) -> Value {
        let v = self.saved_view();
        json!({"viewLayout": v.view_layout, "views3d": v.views3d})
    }

    /// Write the viewing setup of the open project to the settings folder when it changed. Call
    /// every UI frame with wall-clock seconds (it looks once a second), and with `force` on exit.
    /// Nothing is written for an untitled project or one still at the default views.
    pub fn sync_view_setup(&mut self, now: f64, force: bool) {
        if !force && self.view_sync.checked.is_some_and(|t| now - t < EVERY) {
            return;
        }
        self.view_sync.checked = Some(now);
        let (Some(path), Some(_)) = (self.path.clone(), self.config.as_ref()) else { return };
        let setup = self.view_setup();
        let written = (path.clone(), file_stamp(self), setup.to_string());
        if self.view_sync.written.as_ref() == Some(&written) {
            return;
        }
        let mut projects = match read_store(self) {
            Ok(projects) => projects,
            // Writing now would lose every other project's setup.
            Err(e) => {
                log::warn!("the remembered viewing setups can't be read, so they are not written: {e}");
                self.view_sync.written = Some(written);
                return;
            }
        };
        let known = projects.iter().position(|e| e.get("path").and_then(Value::as_str) == Some(path.as_str()));
        let default = setup["viewLayout"].as_u64().is_none_or(|n| n == 1) && setup["views3d"].as_object().is_none_or(serde_json::Map::is_empty);
        if known.is_none() && default {
            self.view_sync.written = Some(written);
            return;
        }
        if let Some(i) = known {
            projects.remove(i);
        }
        projects.insert(0, json!({"path": path, "stamp": written.1, "setup": setup}));
        projects.truncate(MAX_PROJECTS);
        trim_to_size(&mut projects);
        if let Some(c) = &self.config {
            match c.write(FILE, &json!({"projects": projects}).to_string()) {
                Ok(()) => self.view_sync.written = Some(written),
                Err(e) => log::warn!("saving the viewing setup: {e}"),
            }
        }
    }

    /// Put back the viewing setup remembered for the project file `path`, over the one its file
    /// records (this one is the latest: it follows every change, the file only a Save). Only for
    /// the file it was remembered with, not another one found at that path later; File ▸ Revert
    /// (also the reload after an external edit) keeps the views it had. An entry without a stamp
    /// is used when the file records no views of its own.
    pub(crate) fn recall_view_setup(&mut self, path: &str) {
        let entry = read_store(self).unwrap_or_default().into_iter().find(|e| e.get("path").and_then(Value::as_str) == Some(path));
        let Some(entry) = entry else { return };
        let same_file = match entry.get("stamp").and_then(Value::as_str) {
            Some(then) => file_stamp(self).as_deref() == Some(then),
            // (the file's own views are in place by now)
            None => self.state.view_layout <= 1 && self.state.views3d.values().all(|v| *v == Views3D::default()),
        };
        if !self.reverting && !same_file {
            return;
        }
        let Some(setup) = entry.get("setup").cloned() else { return };
        let text = serde_json::to_string(&setup).unwrap_or_default();
        let view = effectcraft_project::saved_view(&text);
        let corrected = self.restore_view(&effectcraft_project::SavedView {
            views3d: setup
                .get("views3d")
                .and_then(Value::as_object)
                .map_or_else(Default::default, |o| o.iter().filter_map(|(k, v)| Some((effectcraft_project::ItemId(k.parse().ok()?), v.clone()))).collect()),
            view_layout: setup.get("viewLayout").and_then(Value::as_u64).and_then(|n| u8::try_from(n).ok()).filter(|n| matches!(n, 1 | 2 | 4)),
            ..view
        });
        // This is the settings folder's memory, not the project file: logged, not listed with what
        // the file needed.
        for line in corrected {
            log::warn!("remembered viewing setup: {line}");
        }
    }
}
