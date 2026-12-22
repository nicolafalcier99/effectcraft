//! Render control in the Render Queue panel: Pause and Resume (one button whose word is the
//! state) from the keyboard, the paused state in words, and Render pressed while a render runs
//! (the new items join it).

use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

use crate::gpu_test::RenderSerial;
use effectcraft_engine::project::render_queue::OutputFormat;
use effectcraft_engine::render_queue::{CANCELLED, RunPlace};
use effectcraft_engine::{ExportJob, ExportResult, Exporter, Session};
use effectcraft_ui_egui::EffectcraftApp;
use effectcraft_ui_egui::dock::PanelKind;
use effectcraft_ui_egui::frames::{RemoteDone, RemoteFrames, RemoteJob, opts_hash};
use egui::accesskit::Role;
use egui::{Event, Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::json;

/// Renders one frame per token the test sends. Never waits long: a missing token reads as a
/// failure, so a broken test cannot hang.
struct Steps(Mutex<Receiver<()>>);

const FRAMES: u64 = 6;

impl Exporter for Steps {
    fn formats(&self) -> Vec<OutputFormat> {
        vec![OutputFormat::H264]
    }
    fn export(&self, job: &ExportJob, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<ExportResult, String> {
        if !progress(0, FRAMES) {
            return Err(CANCELLED.into());
        }
        for k in 1..=FRAMES {
            if self.0.lock().unwrap().recv_timeout(Duration::from_secs(10)).is_err() {
                return Err(CANCELLED.into());
            }
            if !progress(k, FRAMES) {
                return Err(CANCELLED.into());
            }
        }
        Ok(ExportResult { path: job.path.into(), frames: FRAMES, ..Default::default() })
    }
}

fn out(name: &str) -> String {
    std::env::temp_dir().join(format!("ec-ui-rq-pause-{}-{name}.mp4", std::process::id())).to_string_lossy().into_owned()
}

/// A panel whose first item renders (one frame done), the comp's id, and the token sender.
fn rendering() -> (Harness<'static, EffectcraftApp>, u64, Sender<()>) {
    let mut s = Session::default();
    let (tx, rx) = std::sync::mpsc::channel();
    s.exporter = Some(std::sync::Arc::new(Steps(Mutex::new(rx))));
    s.prefs.auto_save.enabled = false;
    let comp = s.execute("comp.new", json!({"name": "Alpha", "width": 32, "height": 18, "duration": 1})).unwrap()["comp"].as_u64().unwrap();
    s.execute("renderQueue.add", json!({"comp": comp, "output": out("a")})).unwrap();
    let builder = Harness::builder().with_size(egui::vec2(1600.0, 1000.0));
    let builder = if std::env::var_os("EC_SNAPSHOT_DIR").is_some() { builder.wgpu() } else { builder };
    let mut h = builder.with_context_setup(effectcraft_ui_egui::framework::install_headless).build_eframe(move |_| EffectcraftApp::new(s));
    h.state_mut().show_panel(PanelKind::RenderQueue);
    h.state_mut().session.execute("renderQueue.render", json!({"wait": false})).unwrap();
    tx.send(()).unwrap();
    until(&mut h, "one frame", |s| s.render_progress().is_some_and(|p| p.done == 1));
    (h, comp, tx)
}

fn until(h: &mut Harness<'_, EffectcraftApp>, what: &str, ok: impl Fn(&Session) -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        h.run_steps(1);
        if ok(&h.state().session) {
            h.run_steps(2);
            return;
        }
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn key(h: &mut Harness<'_, EffectcraftApp>, key: Key) {
    for pressed in [true, false] {
        h.input_mut().events.push(Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE });
        h.step();
    }
    h.run_steps(3);
}

fn has_button(h: &Harness<'_, EffectcraftApp>, name: &str) -> bool {
    h.query_by_role_and_label(Role::Button, name).is_some()
}

fn row_names(h: &Harness<'_, EffectcraftApp>) -> Vec<String> {
    h.query_all_by_role(Role::TreeItem).map(|r| r.accesskit_node().label().unwrap_or_default()).collect()
}

fn finish(h: &mut Harness<'_, EffectcraftApp>, tx: Sender<()>) {
    h.state_mut().session.execute("renderQueue.stop", json!({})).unwrap();
    drop(tx);
    until(h, "the end", |s| !s.is_rendering());
}

#[test]
fn pause_and_resume_work_from_the_keyboard_and_say_their_state() {
    let (mut h, _comp, tx) = rendering();
    assert!(has_button(&h, "Pause") && !has_button(&h, "Resume"));
    h.get_by_role_and_label(Role::Button, "Pause").focus();
    h.run_steps(3);
    key(&mut h, Key::Space);
    assert!(h.state().session.render_paused(), "Space on Pause pauses the render");
    // The frame in progress finishes, then the worker stands still.
    tx.send(()).unwrap();
    until(&mut h, "the worker to stand still", |s| s.render_progress().is_some_and(|p| p.held));
    assert!(has_button(&h, "Resume") && !has_button(&h, "Pause"), "the button's word is the state");
    let bar: Vec<String> = h.query_all_by_role(Role::ProgressIndicator).map(|n| n.accesskit_node().label().unwrap_or_default()).collect();
    assert!(bar.iter().any(|l| l.starts_with("Paused")), "the progress bar says Paused in words: {bar:?}");
    let rows = row_names(&h);
    assert!(rows.iter().any(|r| r.starts_with("1. Alpha, Paused")), "the row's name says Paused: {rows:?}");
    if let Ok(dir) = std::env::var("EC_SNAPSHOT_DIR") {
        h.render_serialized().unwrap().save(format!("{dir}/render-queue-paused.png")).unwrap();
    }
    h.get_by_role_and_label(Role::Button, "Resume").focus();
    h.run_steps(3);
    key(&mut h, Key::Enter);
    assert!(!h.state().session.render_paused(), "Enter on Resume resumes the render");
    assert!(has_button(&h, "Pause"));
    finish(&mut h, tx);
}

#[test]
fn the_render_button_joins_while_rendering() {
    let (mut h, comp, tx) = rendering();
    let render = h.get_by_role_and_label(Role::Button, "Render");
    assert!(render.accesskit_node().is_disabled(), "nothing new is queued");
    let b = h.state_mut().session.execute("renderQueue.add", json!({"comp": comp, "output": out("b")})).unwrap()["item"].as_u64().unwrap();
    h.run_steps(3);
    let render = h.get_by_role_and_label(Role::Button, "Render");
    assert!(!render.accesskit_node().is_disabled(), "a new queued item can join the running render");
    render.focus();
    h.run_steps(3);
    key(&mut h, Key::Enter);
    assert_eq!(h.state().session.run_place(b), Some(RunPlace::Waiting));
    let rows = row_names(&h);
    assert!(rows.iter().any(|r| r.starts_with("2. Alpha, Waiting")), "the joined item says Waiting: {rows:?}");
    assert!(has_button(&h, "Pause"), "Pause shows while it renders");
    if let Ok(dir) = std::env::var("EC_SNAPSHOT_DIR") {
        h.render_serialized().unwrap().save(format!("{dir}/render-queue-waiting.png")).unwrap();
    }
    finish(&mut h, tx);
}

fn focused(h: &Harness<'_, EffectcraftApp>) -> Option<(Role, String)> {
    h.root().children_recursive().find(|n| n.is_focused()).map(|n| (n.accesskit_node().role(), n.accesskit_node().label().unwrap_or_default()))
}

#[test]
fn the_render_threads_drop_down_is_named_and_sets_the_setting() {
    if std::thread::available_parallelism().map_or(1, |n| n.get()) < 3 {
        return; // "2" is offered only below the threads there are
    }
    let mut s = Session::default();
    s.execute("comp.new", json!({"name": "Alpha", "width": 32, "height": 18, "duration": 1})).unwrap();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1600.0, 1000.0))
        .with_context_setup(effectcraft_ui_egui::framework::install_headless)
        .build_eframe(move |_| EffectcraftApp::new(s));
    h.state_mut().show_panel(PanelKind::RenderQueue);
    h.run_steps(4);
    let dd = h.get_by_role_and_label(Role::ComboBox, "Render Threads");
    assert_eq!(dd.accesskit_node().value().as_deref(), Some("All"), "every thread until it is set");
    dd.focus();
    h.run_steps(3);
    key(&mut h, Key::Enter);
    assert_eq!(focused(&h).map(|f| f.1).as_deref(), Some("All"), "the keyboard starts on the current entry");
    key(&mut h, Key::ArrowDown);
    key(&mut h, Key::ArrowDown);
    key(&mut h, Key::Enter);
    assert_eq!(h.state().session.prefs.memory.render_threads(), 2, "the setting is 2 threads");
    assert_eq!(focused(&h).map(|f| f.0), Some(Role::ComboBox), "choosing gives the focus back to the drop-down");
    assert_eq!(h.get_by_role_and_label(Role::ComboBox, "Render Threads").accesskit_node().value().as_deref(), Some("2"));
}

#[test]
fn while_rendering_only_the_items_in_the_run_are_locked() {
    let (mut h, _comp, tx) = rendering();
    let s = &mut h.state_mut().session;
    let add = |s: &mut Session, name: &str| {
        let comp = s.execute("comp.new", json!({"name": name, "width": 32, "height": 18, "duration": 1})).unwrap()["comp"].as_u64().unwrap();
        s.execute("renderQueue.add", json!({"comp": comp, "output": out(name)})).unwrap()["item"].as_u64().unwrap()
    };
    add(s, "Beta");
    s.execute("renderQueue.render", json!({"wait": false})).unwrap();
    add(s, "Gamma");
    // (a new composition brings up its own panels)
    h.run_steps(3);
    h.state_mut().show_panel(PanelKind::RenderQueue);
    h.run_steps(3);
    let boxes: Vec<String> = h.query_all_by_role(Role::CheckBox).map(|n| n.accesskit_node().label().unwrap_or_default()).collect();
    let locked = |h: &Harness<'_, EffectcraftApp>, name: &str| {
        let label = format!("Render: {name}");
        h.query_by_role_and_label(Role::CheckBox, &label).unwrap_or_else(|| panic!("no {label} in {boxes:?}")).accesskit_node().is_disabled()
    };
    assert!(locked(&h, "Alpha"), "the item rendering cannot be unticked");
    assert!(!locked(&h, "Beta"), "a waiting item can be unticked: it leaves the run");
    assert!(!locked(&h, "Gamma"), "an item outside the run changes as always");
    // Space on the waiting item's box takes it out of the run.
    h.get_by_role_and_label(Role::CheckBox, "Render: Beta").focus();
    h.run_steps(3);
    key(&mut h, Key::Space);
    let beta = h.state().session.project.render_queue[1].id;
    assert_eq!(h.state().session.run_place(beta), None);
    finish(&mut h, tx);
}

/// Records the view (as its options' hash) of every frame the viewer hands to be rendered, and
/// renders none.
#[derive(Default)]
struct Asked(Mutex<std::collections::HashSet<u64>>, Mutex<Vec<RemoteDone>>);

impl RemoteFrames for Asked {
    fn slots(&self) -> usize {
        1024
    }
    fn start(&self, job: RemoteJob, done: RemoteDone) {
        self.0.lock().unwrap().insert(opts_hash(&job.opts));
        self.1.lock().unwrap().push(done);
    }
}

#[test]
fn a_paused_render_leaves_the_other_views_their_frames() {
    let (mut h, solid) = crate::ui_multiview::harness(2, "effectcraft");
    let (tx, rx) = std::sync::mpsc::channel();
    let s = &mut h.state_mut().session;
    s.exporter = Some(std::sync::Arc::new(Steps(Mutex::new(rx))));
    s.prefs.auto_save.enabled = false;
    let comp = s.active_comp_id().unwrap().0;
    s.execute("renderQueue.add", json!({"comp": comp, "output": out("views")})).unwrap();
    s.execute("renderQueue.render", json!({"wait": false})).unwrap();
    s.execute("renderQueue.pause", json!({})).unwrap();
    tx.send(()).unwrap();
    until(&mut h, "the worker to stand still", |s| s.render_progress().is_some_and(|p| p.held));
    let asked = std::sync::Arc::new(Asked::default());
    h.state_mut().frames.set_remote(Some(asked.clone() as std::sync::Arc<dyn RemoteFrames>));
    h.state_mut().session.execute("prop.set", json!({"layer": solid, "path": "transform/rotation", "value": 30.0})).unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    while asked.0.lock().unwrap().len() < 2 {
        h.step();
        h.state().frames.dispatch_remote();
        assert!(Instant::now() < end, "only the active view was asked for while the render is paused");
        std::thread::sleep(Duration::from_millis(5));
    }
    finish(&mut h, tx);
}
