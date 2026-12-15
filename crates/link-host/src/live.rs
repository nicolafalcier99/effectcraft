//! Unsaved changes over the link: NOT AVAILABLE. [`live_frame`] always answers `None`.
//!
//! Craft Link shows a composition as it was last SAVED: the helper reads the project file. The
//! running EffectCraft, where the person edits, holds a newer project in memory, and this module
//! is where the helper would ask it for a frame of that. It does not ask, because today there is
//! no way to do it that is both safe and automatic. What exists, and what is missing:
//!
//! What exists: the control channel (`docs/control-protocol.md`). Its `render.frame` renders the
//! project in memory (`crates/ui-egui/src/control.rs`, `render_frame`), `project.summary` names
//! the open file (`path`) and whether it has unsaved changes (`dirty`), and
//! `effectcraft_automation::Backend::bridge` is a ready client for both.
//!
//! What is missing:
//!
//! 1. A channel that is there in a normal launch. The control channel listens only when the app
//!    was started with `--control <port>` (or `EFFECTCRAFT_CONTROL_PORT`), and such a launch is
//!    an agent's launch: no crash recovery, no keyboard focus, no Home screen, no update check
//!    at startup. An EffectCraft opened from the Dock has no channel at all.
//! 2. A way to find it. The port is chosen by whoever starts the app and written nowhere, so a
//!    helper started by FilmCraft cannot know it. Trying a usual port would send requests to
//!    whatever program listens there.
//! 3. A channel that can only read. The control channel has no authentication and runs every
//!    command (edit, save, quit). The link must not hold, or depend on, a door that wide.
//! 4. Rendering that does not stop the window. Control requests run on the UI thread, so each
//!    frame FilmCraft plays would freeze EffectCraft's window for the time of its render, and
//!    comes back as a PNG in base64 (encoded there, decoded here) instead of raw pixels.
//! 5. A word in the link's protocol for "newer than the file". A [`craft_link::Stamp`] is the
//!    size and time of the project FILE, and FilmCraft keeps frames by stamp. A frame of unsaved
//!    work would be kept under the saved file's stamp: it would stay on screen after the person
//!    closed EffectCraft without saving, and could end up in an export although it is in no
//!    file. Nothing tells FilmCraft that the project in memory changed, either. The app's own
//!    counter of edits (`Session::revision`) starts at 0 in every launch, so it names a state
//!    only together with something that names the launch.
//!
//! The design that closes these gaps (a read-only link channel in the app, a revision number in
//! the answers) is in `CraftLink/wiring/EH8.md`. Until it is built, a caller that gets `None`
//! renders from the saved file, and the person sees a change when they save.

use std::path::Path;

use craft_link::FrameData;

/// A frame of `target` as the RUNNING EffectCraft has it in memory, unsaved changes included,
/// or `None` when no running EffectCraft with `project` open can be asked. The arguments are
/// those of `craft_link::server::LinkHost::frame`.
///
/// Always `None` today (see the module documentation): no running app is looked for, nothing
/// is connected to and nothing is sent. `None` is not an error: the caller renders the frame
/// from the saved project file.
pub fn live_frame(project: &Path, target: &str, frame: i64, max_side: u32, transparent: bool) -> Option<FrameData> {
    let _ = (project, target, frame, max_side, transparent);
    None
}
