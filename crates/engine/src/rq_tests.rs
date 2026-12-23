//! Render Queue commands against mock exporters (real encoding is tested in `effectcraft-export`
//! and end to end in `effectcraft-host`).

use std::sync::{Arc, Mutex};

use effectcraft_project::render_queue::{OutputFormat, RenderQuality, RenderStatus};
use serde_json::json;

use crate::render_queue::CANCELLED;
use crate::{Event, ExportJob, ExportResult, Exporter, Session};

fn demo() -> Session {
    let mut s = Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    s
}

/// Records exports; fails items whose path contains "fail"; honours cancellation.
pub(crate) struct MockExporter {
    pub(crate) log: Mutex<Vec<String>>,
}

impl Exporter for MockExporter {
    fn formats(&self) -> Vec<OutputFormat> {
        OutputFormat::ALL.to_vec()
    }
    fn export(&self, job: &ExportJob, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<ExportResult, String> {
        self.log.lock().unwrap().push(job.path.to_string());
        if job.path.contains("fail") {
            return Err("boom".into());
        }
        let comp = job.project.comp(job.item.comp).ok_or("no comp")?;
        let n = job.item.settings.frame_count(comp);
        for k in 0..=n {
            if !progress(k, n) {
                return Err(CANCELLED.into());
            }
        }
        Ok(ExportResult { path: job.path.to_string(), frames: n, ..Default::default() })
    }
}

fn rq_session() -> (Session, Arc<MockExporter>) {
    let mut s = demo();
    let ex = Arc::new(MockExporter { log: Default::default() });
    s.exporter = Some(ex.clone());
    (s, ex)
}

#[test]
fn add_configure_render() {
    let (mut s, ex) = rq_session();
    assert!(s.is_enabled("renderQueue.add"));
    assert!(!s.is_enabled("renderQueue.render"));
    let a = s.execute("renderQueue.add", json!({})).unwrap();
    let name = s.project.item(s.active_comp_id().unwrap()).unwrap().name.clone();
    assert_eq!(a["index"], 1);
    assert_eq!(a["statusLabel"], "Queued");
    assert!(a["outputPath"].as_str().unwrap().ends_with(&format!("{name}.mp4")), "{a}");
    let id = a["item"].as_u64().unwrap();
    // Render Settings / Output Module / Output To.
    let r = s
        .execute("renderQueue.setRenderSettings", json!({"item": id, "resolution": "half", "timeSpan": "custom", "start": 1.0, "end": 2.0, "frameRate": 10}))
        .unwrap();
    assert_eq!(r["frames"], 10);
    assert_eq!(r["width"], 960);
    let r = s.execute("renderQueue.setOutputModule", json!({"item": id, "format": "png", "channels": "rgba"})).unwrap();
    assert!(r["outputPath"].as_str().unwrap().ends_with("_[#####].png"), "{r}");
    assert!(s.execute("renderQueue.setOutputModule", json!({"item": id, "format": "jpeg", "channels": "rgba"})).is_err());
    let r = s.execute("renderQueue.setOutput", json!({"item": id, "path": crate::tests::stubs::tmp_out("rq/out.mov")})).unwrap();
    assert_eq!(r["output"]["format"], "ProRes", "Output To with .mov switches to ProRes");
    assert_eq!(std::path::Path::new(r["outputPath"].as_str().unwrap()), std::path::PathBuf::from(crate::tests::stubs::tmp_out("rq/out.mov")));
    // A second item that fails, a third that is unqueued.
    let b = s.execute("renderQueue.add", json!({"format": "gif", "output": crate::tests::stubs::tmp_out("rq/fail.gif")})).unwrap();
    let c = s.execute("renderQueue.add", json!({"output": "/tmp/rq/skip.mp4"})).unwrap();
    s.execute("renderQueue.setRender", json!({"item": c["item"], "render": false})).unwrap();
    assert_eq!(s.project.render_queue[2].status.label(), "Unqueued");
    let r = s.execute("renderQueue.render", json!({})).unwrap();
    assert_eq!(r["items"].as_array().unwrap().len(), 2);
    assert_eq!(
        ex.log.lock().unwrap().iter().map(std::path::PathBuf::from).collect::<Vec<_>>(),
        [std::path::PathBuf::from(crate::tests::stubs::tmp_out("rq/out.mov")), std::path::PathBuf::from(crate::tests::stubs::tmp_out("rq/fail.gif"))]
    );
    let q = &s.project.render_queue;
    assert_eq!(q[0].status.label(), "Done");
    assert!(q[0].started.is_some() && q[0].render_time.is_some());
    assert_eq!(std::path::Path::new(q[0].last_output.as_deref().unwrap()), std::path::PathBuf::from(crate::tests::stubs::tmp_out("rq/out.mov")));
    assert_eq!(q[1].status, RenderStatus::Failed("boom".into()));
    assert_eq!(q[2].status.label(), "Unqueued");
    let events = s.drain_events();
    let toast = events.iter().find_map(|e| if let Event::Toast { message, error: true } = e { Some(message.as_str()) } else { None });
    assert_eq!(toast, Some("Render finished with 1 failed item(s): boom"), "the toast says why (#568)");
    // Reorder, duplicate, remove, undo.
    s.execute("renderQueue.move", json!({"item": b["item"], "to": 1})).unwrap();
    assert_eq!(s.project.render_queue[0].id, b["item"].as_u64().unwrap());
    let d = s.execute("renderQueue.duplicate", json!({"index": 2})).unwrap();
    assert_eq!(s.project.render_queue.len(), 4);
    assert_eq!(s.project.render_queue[2].id, d["item"].as_u64().unwrap());
    assert_eq!(s.project.render_queue[2].status.label(), "Queued");
    s.execute("renderQueue.remove", json!({"index": 3})).unwrap();
    assert_eq!(s.project.render_queue.len(), 3);
    s.undo();
    assert_eq!(s.project.render_queue.len(), 4);
}

#[test]
fn persists_in_project_file() {
    let (mut s, _) = rq_session();
    s.execute("renderQueue.add", json!({"format": "tiff", "output": "[compName]/[compName]_[####].tif", "quality": "draft"})).unwrap();
    let json = s.project.to_json();
    let p = effectcraft_project::Project::from_json(&json).unwrap();
    assert_eq!(p.render_queue, s.project.render_queue);
    assert_eq!(p.render_queue[0].settings.quality, RenderQuality::Draft);
    // Projects without a queue still load.
    let old = json.replace("\"render_queue\"", "\"_ignored\"");
    assert!(effectcraft_project::Project::from_json(&old).unwrap().render_queue.is_empty());
}

#[test]
fn targa_sequence_output_module() {
    let (mut s, _) = rq_session();
    let a = s.execute("renderQueue.add", json!({"format": "tga", "output": "/out/[compName]_[#####].tga", "channels": "rgba"})).unwrap();
    let om = &s.project.render_queue[0].output;
    assert_eq!((format!("{:?}", om.format), om.channels.label()), ("TargaSequence".to_string(), "RGB + Alpha"));
    assert!(a["outputPath"].as_str().unwrap().ends_with("_[#####].tga"), "{a}");
    assert_eq!(crate::render_queue::bytes_per_frame(om, 7, 4, 10.0), 18.0 + 7.0 * 4.0 * 4.0);
    s.execute("renderQueue.setOutputModule", json!({"index": 1, "channels": "rgb"})).unwrap();
    assert_eq!(crate::render_queue::bytes_per_frame(&s.project.render_queue[0].output, 7, 4, 10.0), 18.0 + 7.0 * 4.0 * 3.0);
}

#[test]
fn failure_toast_names_the_first_reason() {
    struct Failing;
    impl Exporter for Failing {
        fn formats(&self) -> Vec<OutputFormat> {
            OutputFormat::ALL.to_vec()
        }
        fn export(&self, job: &ExportJob, _: &mut dyn FnMut(u64, u64) -> bool) -> Result<ExportResult, String> {
            let name = std::path::Path::new(job.path).file_name().unwrap().to_string_lossy().into_owned();
            Err(format!("cannot write {name}"))
        }
    }
    let mut s = demo();
    s.exporter = Some(Arc::new(Failing));
    s.execute("renderQueue.add", json!({"format": "gif", "output": crate::tests::stubs::tmp_out("rq/first.gif")})).unwrap();
    s.execute("renderQueue.add", json!({"format": "gif", "output": crate::tests::stubs::tmp_out("rq/second.gif")})).unwrap();
    s.execute("renderQueue.render", json!({})).unwrap();
    let events = s.drain_events();
    let toast = events.iter().find_map(|e| if let Event::Toast { message, error: true } = e { Some(message.as_str()) } else { None });
    assert_eq!(toast, Some("Render finished with 2 failed item(s), first: cannot write first.gif"));
}

#[test]
fn background_render_and_stop() {
    struct Slow;
    impl Exporter for Slow {
        fn formats(&self) -> Vec<OutputFormat> {
            OutputFormat::ALL.to_vec()
        }
        fn export(&self, _: &ExportJob, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<ExportResult, String> {
            for k in 0..10_000 {
                std::thread::sleep(std::time::Duration::from_millis(2));
                if !progress(k, 10_000) {
                    return Err(CANCELLED.into());
                }
            }
            Ok(Default::default())
        }
    }
    let mut s = demo();
    s.exporter = Some(Arc::new(Slow));
    s.execute("renderQueue.add", json!({"output": "/tmp/a.mp4"})).unwrap();
    s.execute("renderQueue.add", json!({"output": "/tmp/b.mp4"})).unwrap();
    s.execute("renderQueue.render", json!({"wait": false})).unwrap();
    assert!(s.is_rendering());
    // Render control: Add works while a render runs; the
    // added item waits in the queue, outside the run, until Render is pressed again.
    assert!(s.is_enabled("renderQueue.add"), "Add is enabled while rendering");
    let added = s.execute("renderQueue.add", json!({"output": "/tmp/c.mp4"})).unwrap()["item"].as_u64().unwrap();
    assert_eq!(s.run_place(added), None, "the added item is not in the running render");
    assert!(s.is_enabled("renderQueue.render"), "Render adds it to the run");
    let t0 = std::time::Instant::now();
    while s.render_progress().is_some_and(|p| p.done < 3) {
        assert!(t0.elapsed().as_secs() < 20);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    s.poll_render();
    assert_eq!(s.project.render_queue[0].status.label(), "Rendering");
    s.execute("renderQueue.stop", json!({})).unwrap();
    while s.is_rendering() {
        assert!(t0.elapsed().as_secs() < 20);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    s.poll_render();
    assert!(s.render_job.is_none());
    assert_eq!(s.project.render_queue[0].status.label(), "User Stopped");
    assert_eq!(s.project.render_queue[1].status.label(), "User Stopped");
}

/// A rendered item reads Done with its Render box unticked, so the next Render leaves it alone
/// (#4723). Ticking the box or editing the item queues it again.
#[test]
fn a_rendered_item_is_done_and_unticked_so_the_next_render_skips_it() {
    let (mut s, ex) = rq_session();
    let first = s.execute("renderQueue.add", json!({"output": crate::tests::stubs::tmp_out("rq/once.mp4")})).unwrap()["item"].as_u64().unwrap();
    let r = s.execute("renderQueue.render", json!({})).unwrap();
    assert_eq!(r["items"][0]["statusLabel"], "Done");
    assert_eq!(r["items"][0]["render"], false, "the reply of the render shows the box unticked: {r}");
    assert_eq!(s.project.render_queue[0].status, RenderStatus::Done);
    assert!(!s.project.render_queue[0].render, "Done item is unticked");

    // A second item: only it renders, the finished one is not taken again.
    s.execute("renderQueue.add", json!({"output": crate::tests::stubs::tmp_out("rq/twice.mp4")})).unwrap();
    s.execute("renderQueue.render", json!({})).unwrap();
    let log: Vec<_> = ex.log.lock().unwrap().iter().map(std::path::PathBuf::from).collect();
    assert_eq!(
        log,
        [std::path::PathBuf::from(crate::tests::stubs::tmp_out("rq/once.mp4")), std::path::PathBuf::from(crate::tests::stubs::tmp_out("rq/twice.mp4"))]
    );
    assert!(s.project.render_queue.iter().all(|i| i.status == RenderStatus::Done && !i.render));

    // Ticking the box queues a finished item again.
    s.execute("renderQueue.setRender", json!({"item": first})).unwrap();
    assert!(s.project.render_queue[0].render);
    assert_eq!(s.project.render_queue[0].status, RenderStatus::Queued);
    s.execute("renderQueue.render", json!({})).unwrap();
    assert_eq!(ex.log.lock().unwrap().len(), 3);

    // Editing a finished item queues it again and ticks its box.
    assert!(!s.project.render_queue[0].render);
    s.execute("renderQueue.setRenderSettings", json!({"item": first, "resolution": "half"})).unwrap();
    assert!(s.project.render_queue[0].render);
    assert_eq!(s.project.render_queue[0].status, RenderStatus::Queued);
}

#[test]
fn without_exporter() {
    let mut s = demo();
    s.execute("renderQueue.add", json!({})).unwrap();
    assert!(!s.is_enabled("renderQueue.render"));
    let f = s.execute("renderQueue.formats", json!({})).unwrap();
    assert_eq!(f["formats"].as_array().unwrap().len(), 14);
    assert_eq!(f["formats"][0]["available"], false);
}

#[test]
fn queue_add_accepts_render_settings_templates_without_output_module_namesakes() {
    let mut s = Session::default();
    s.execute("comp.new", json!({"name":"C","width":64,"height":64,"duration":1})).unwrap();
    let all = s.execute("renderQueue.templates", json!({})).unwrap();
    let names = all["renderSettings"].as_array().unwrap();
    assert!(!names.is_empty());
    for row in names {
        let name = row["name"].as_str().unwrap();
        let expected = s.project.render_templates.render_settings(name).unwrap();
        s.execute("renderQueue.add", json!({"comp":"C","template":name})).unwrap();
        assert_eq!(s.project.render_queue.last().unwrap().settings, expected);
    }
    let count = s.project.render_queue.len();
    assert!(s.execute("renderQueue.add", json!({"comp":"C","template":"Unknown Settings"})).is_err());
    assert_eq!(s.project.render_queue.len(), count);
}

#[test]
fn locked_resize_uses_height_for_height_only_output_module_updates() {
    for change in [json!({"resizeHeight": 32}), json!({"resize": {"height": 32, "lockAspect": true}})] {
        let mut s = Session::default();
        s.execute("comp.new", json!({"name":"Square","width":64,"height":64,"frameRate":10,"duration":1})).unwrap();
        s.execute("renderQueue.add", json!({})).unwrap();
        s.execute("renderQueue.setOutputModule", json!({"resize": {"width": 64, "lockAspect": true}})).unwrap();
        s.execute("renderQueue.setOutputModule", change).unwrap();
        let item = &s.project.render_queue[0];
        let comp = s.project.comp(item.comp).unwrap();
        assert_eq!(item.output.output_size(comp, &item.settings), (32, 32));
        assert_eq!(item.output.resize.height, 32);
    }
    let mut s = Session::default();
    s.execute("comp.new", json!({"name":"Square","width":64,"height":64,"duration":1})).unwrap();
    s.execute("renderQueue.add", json!({})).unwrap();
    s.execute("renderQueue.setOutputModule", json!({"resize": {"width": 32, "height": 54, "lockAspect": true}})).unwrap();
    let item = &s.project.render_queue[0];
    let comp = s.project.comp(item.comp).unwrap();
    assert_eq!(item.output.output_size(comp, &item.settings), (32, 32), "explicit width retains precedence");
}

#[test]
fn a_queue_run_keeps_its_jobs_warm() {
    // #3335: every job started with a fresh layer cache and trimmed the GPU's texture pool when
    // it ended, so each item's first frames were cold. A run's jobs share its caches; the pool is
    // trimmed once, when the run ends; an item's output modules share one compositor choice.
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Recorder(Mutex<Vec<(Option<usize>, Option<usize>)>>);
    impl Exporter for Recorder {
        fn formats(&self) -> Vec<OutputFormat> {
            OutputFormat::ALL.to_vec()
        }
        fn export(&self, job: &ExportJob, _: &mut dyn FnMut(u64, u64) -> bool) -> Result<ExportResult, String> {
            let caches = job.caches.map(|c| c as *const _ as usize);
            let slot = job.renderer.map(|r| {
                // The first module chooses; the second sees its choice.
                r.lock().unwrap().get_or_insert(effectcraft_render::Backend::Cpu);
                r as *const _ as usize
            });
            self.0.lock().unwrap().push((caches, slot));
            Ok(ExportResult { path: job.path.to_string(), ..Default::default() })
        }
    }
    #[derive(Default)]
    struct Ends(AtomicUsize);
    impl effectcraft_render::Accelerator for Ends {
        fn name(&self) -> String {
            "ends".into()
        }
        fn comp_frame(&self, _: &effectcraft_render::Renderer, _: effectcraft_project::ItemId, _: effectcraft_time::Tick) -> Option<effectcraft_raster::Image> {
            None
        }
        fn supports_effect(&self, _: &str) -> bool {
            false
        }
        fn effects(&self, _: &[effectcraft_render::FxStep], _: &effectcraft_effects::Buf, _: Option<f32>) -> Option<effectcraft_effects::Buf> {
            None
        }
        fn render_end(&self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let mut s = demo();
    let ex = Arc::new(Recorder(Mutex::new(vec![])));
    s.exporter = Some(ex.clone());
    let ends = Arc::new(Ends::default());
    s.accel = Some(ends.clone());
    s.execute("renderQueue.add", json!({"output": crate::tests::stubs::tmp_out("rq/warm_a.mp4")})).unwrap();
    s.execute("render.addOutputModule", json!({"format": "png"})).unwrap();
    s.execute("renderQueue.add", json!({"output": crate::tests::stubs::tmp_out("rq/warm_b.mp4")})).unwrap();
    s.execute("renderQueue.render", json!({})).unwrap();
    let jobs = ex.0.lock().unwrap().clone();
    assert_eq!(jobs.len(), 3, "{jobs:?}");
    assert!(jobs.iter().all(|(c, r)| c.is_some() && r.is_some()), "{jobs:?}");
    assert!(jobs.iter().all(|(c, _)| *c == jobs[0].0), "every job of the run shares its caches");
    assert_eq!(jobs[0].1, jobs[1].1, "an item's output modules share one choice");
    assert_eq!(ends.0.load(Ordering::SeqCst), 1, "the pool is trimmed once, after the run");
}

#[test]
fn render_queue_runs_and_one_off_exports_follow_the_memory_budget() {
    // #3941: a Render Queue run's two layer caches and a one-off export's held 512 MiB each
    // (1 GiB together), whatever the memory budget. Both follow the session's budget now.
    type Seen = (Option<(usize, usize)>, Option<usize>);
    struct Budgets(Mutex<Vec<Seen>>);
    impl Exporter for Budgets {
        fn formats(&self) -> Vec<OutputFormat> {
            OutputFormat::ALL.to_vec()
        }
        fn export(&self, job: &ExportJob, _: &mut dyn FnMut(u64, u64) -> bool) -> Result<ExportResult, String> {
            self.0.lock().unwrap().push((job.caches.map(|c| (c.gpu.budget(), c.cpu.budget())), job.cache_budget));
            Ok(ExportResult { path: job.path.to_string(), ..Default::default() })
        }
    }
    let mut s = demo();
    let ex = Arc::new(Budgets(Mutex::new(vec![])));
    s.exporter = Some(ex.clone());
    // A 64 GB machine: 46.4 GB with the default reserve.
    s.take_memory_reading(Some(crate::sysinfo::SysMemory { total: 64 << 30, available: 48 << 30 }));
    let budget = s.memory_budget().bytes;
    assert_eq!(budget as u64, (64 - 6) * (1 << 30) * 80 / 100);
    assert_eq!(s.export_cache_budget(), budget, "on the desktop the layer cache's budget is the whole budget");

    s.execute("renderQueue.add", json!({"output": crate::tests::stubs::tmp_out("rq/budget.mp4")})).unwrap();
    s.execute("renderQueue.render", json!({})).unwrap();
    assert_eq!(ex.0.lock().unwrap().last().copied(), Some((Some((budget, budget)), Some(budget))), "a Render Queue run's caches");

    s.execute("render.saveCurrentPreview", json!({"path": crate::tests::stubs::tmp_out("rq/budget_preview.mp4")})).unwrap();
    assert_eq!(ex.0.lock().unwrap().last().copied(), Some((None, Some(budget))), "a one-off export's own caches");
}

#[test]
fn the_gpu_frames_setting_reaches_every_render_queue_job() {
    struct Seen(Mutex<Vec<Option<usize>>>);
    impl Exporter for Seen {
        fn formats(&self) -> Vec<OutputFormat> {
            OutputFormat::ALL.to_vec()
        }
        fn export(&self, job: &ExportJob, _: &mut dyn FnMut(u64, u64) -> bool) -> Result<ExportResult, String> {
            self.0.lock().unwrap().push(job.gpu_frames);
            Ok(ExportResult { path: job.path.to_string(), ..Default::default() })
        }
    }
    let mut s = demo();
    let ex = Arc::new(Seen(Mutex::new(vec![])));
    s.exporter = Some(ex.clone());
    assert_eq!(s.prefs.memory.gpu_frames_in_flight, "auto");
    for (value, want) in [("auto", None), ("1", Some(1)), ("2", Some(2)), ("3", Some(3))] {
        s.execute("prefs.set", json!({"key": "memory.gpuFramesInFlight", "value": value})).unwrap();
        assert_eq!(s.prefs.memory.gpu_frames(), want, "{value}");
        s.execute("renderQueue.add", json!({"output": crate::tests::stubs::tmp_out(&format!("rq/frames_{value}.mp4"))})).unwrap();
        s.execute("renderQueue.render", json!({})).unwrap();
        assert_eq!(ex.0.lock().unwrap().last().copied(), Some(want), "{value}");
    }
    s.prefs.memory.gpu_frames_in_flight = "9".into();
    assert_eq!(s.prefs.memory.gpu_frames(), None);
}

// ---- Render control: pause and resume ----

/// Renders one frame for each token a test sends, so the test decides how far a render goes.
/// It reports `progress(0, n)` first, as the real exporter does. A closed channel reads as a
/// cancel, so a test that drops its sender never leaves a worker waiting.
struct Stepped {
    frames: u64,
    tokens: Mutex<std::sync::mpsc::Receiver<()>>,
    /// Frames started so far, over every export.
    started: std::sync::atomic::AtomicU64,
    log: Mutex<Vec<String>>,
    /// The layers of the composition in the project each export was given.
    layers: Mutex<Vec<usize>>,
    /// The render thread limit each frame was started with (`usize::MAX`: none given).
    threads: Mutex<Vec<usize>>,
    /// The Switches Affect Nested Comps each export was given.
    nested: Mutex<Vec<bool>>,
}

impl Stepped {
    fn started(&self) -> u64 {
        self.started.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl Exporter for Stepped {
    fn formats(&self) -> Vec<OutputFormat> {
        OutputFormat::ALL.to_vec()
    }
    fn export(&self, job: &ExportJob, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<ExportResult, String> {
        self.log.lock().unwrap().push(job.path.to_string());
        self.nested.lock().unwrap().push(job.nested_switches);
        self.layers.lock().unwrap().push(job.project.comp(job.item.comp).map_or(0, |c| c.layers.len()));
        if !progress(0, self.frames) {
            return Err(CANCELLED.into());
        }
        for k in 1..=self.frames {
            if self.tokens.lock().unwrap().recv().is_err() {
                return Err(CANCELLED.into());
            }
            self.started.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.threads.lock().unwrap().push(job.render_threads.map_or(usize::MAX, |t| t.load(std::sync::atomic::Ordering::SeqCst)));
            if !progress(k, self.frames) {
                return Err(CANCELLED.into());
            }
        }
        Ok(ExportResult { path: job.path.to_string(), frames: self.frames, ..Default::default() })
    }
}

/// A session whose exports are [`Stepped`] with `frames` frames each, and the sender of its tokens.
fn stepped(frames: u64) -> (Session, Arc<Stepped>, std::sync::mpsc::Sender<()>) {
    let mut s = demo();
    let (tx, rx) = std::sync::mpsc::channel();
    let ex = Arc::new(Stepped {
        frames,
        tokens: Mutex::new(rx),
        started: Default::default(),
        log: Default::default(),
        layers: Default::default(),
        threads: Default::default(),
        nested: Default::default(),
    });
    s.exporter = Some(ex.clone());
    (s, ex, tx)
}

fn feed(tx: &std::sync::mpsc::Sender<()>, frames: u64) {
    for _ in 0..frames {
        tx.send(()).unwrap();
    }
}

fn rq_list(s: &mut Session) -> serde_json::Value {
    s.execute("renderQueue.list", json!({})).unwrap()
}

/// Poll `renderQueue.list` until `ok` says yes; the list as it is after that. (The answer that
/// said yes took its item statuses before it read the progress, so the worker may have gone on
/// between the two: the next answer has the statuses that belong to it.)
fn wait_for(s: &mut Session, what: &str, ok: impl Fn(&serde_json::Value) -> bool) -> serde_json::Value {
    let t0 = std::time::Instant::now();
    loop {
        let l = rq_list(s);
        if ok(&l) {
            return rq_list(s);
        }
        assert!(t0.elapsed().as_secs() < 20, "timed out waiting for {what}: {l}");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn add_out(s: &mut Session, name: &str) -> u64 {
    let comp = s.active_comp_id().unwrap().0;
    let a = s.execute("renderQueue.add", json!({"comp": comp, "output": crate::tests::stubs::tmp_out(&format!("rq/{name}.mp4"))})).unwrap();
    a["item"].as_u64().unwrap()
}

fn status_of(l: &serde_json::Value, id: u64) -> String {
    let items = l["items"].as_array().unwrap();
    let it = items.iter().find(|i| i["id"].as_u64() == Some(id)).unwrap_or_else(|| panic!("no item {id} in {l}"));
    it["statusLabel"].as_str().unwrap().to_string()
}

#[test]
fn pause_holds_the_render_after_the_frames_in_progress() {
    let (mut s, ex, tx) = stepped(8);
    let a = add_out(&mut s, "pause_a");
    s.execute("renderQueue.render", json!({"wait": false})).unwrap();
    feed(&tx, 3);
    wait_for(&mut s, "three frames", |l| l["progress"]["done"] == 3);
    let r = s.execute("renderQueue.pause", json!({})).unwrap();
    assert_eq!(r["paused"], true);
    // Asked, not yet held: the frame in progress (it waits for its token) finishes first.
    let l = rq_list(&mut s);
    assert_eq!((&l["paused"], &l["progress"]["paused"], &l["progress"]["held"]), (&json!(true), &json!(true), &json!(false)), "{l}");
    let p = s.execute("renderQueue.progress", json!({})).unwrap();
    assert_eq!((&p["rendering"], &p["paused"], &p["held"]), (&json!(true), &json!(true), &json!(false)), "{p}");
    feed(&tx, 1);
    let l = wait_for(&mut s, "the worker to stand still", |l| l["progress"]["held"] == true);
    assert_eq!(ex.started(), 4);
    assert_eq!(l["paused"], true);
    assert_eq!(l["progress"]["done"], 4);
    assert_eq!(status_of(&l, a), "Rendering", "the paused item keeps its place");
    // The tokens for every other frame are there; a pause that did not block would run on.
    feed(&tx, 4);
    std::thread::sleep(std::time::Duration::from_millis(60));
    let l = rq_list(&mut s);
    assert_eq!(ex.started(), 4, "no new frame starts while paused");
    assert_eq!(l["progress"]["held"], true);
    let p = s.execute("renderQueue.progress", json!({})).unwrap();
    assert_eq!((&p["paused"], &p["held"], &p["framesDone"]), (&json!(true), &json!(true), &json!(4)), "{p}");
    let r = s.execute("renderQueue.resume", json!({})).unwrap();
    assert_eq!(r["paused"], false);
    let l = wait_for(&mut s, "the end", |l| l["rendering"] == false);
    assert_eq!(status_of(&l, a), "Done");
    assert_eq!(ex.started(), 8, "resume goes on with the next frame and renders every frame once");
    assert_eq!(l["paused"], false);
}

#[test]
fn stop_works_while_paused() {
    let (mut s, ex, tx) = stepped(8);
    let a = add_out(&mut s, "pause_stop_a");
    let b = add_out(&mut s, "pause_stop_b");
    s.execute("renderQueue.render", json!({"wait": false})).unwrap();
    feed(&tx, 2);
    wait_for(&mut s, "two frames", |l| l["progress"]["done"] == 2);
    s.execute("renderQueue.pause", json!({})).unwrap();
    feed(&tx, 1);
    wait_for(&mut s, "the worker to stand still", |l| l["progress"]["held"] == true);
    assert_eq!(s.execute("renderQueue.stop", json!({})).unwrap()["stopped"], true);
    let l = wait_for(&mut s, "the end", |l| l["rendering"] == false);
    assert!(s.render_job.is_none());
    assert_eq!(status_of(&l, a), "User Stopped");
    assert_eq!(status_of(&l, b), "User Stopped");
    assert_eq!(ex.started(), 3, "the stop starts no frame");
    assert_eq!(l["paused"], false);
}

#[test]
fn pause_and_resume_refuse_when_they_do_not_apply() {
    let (mut s, _ex, tx) = stepped(4);
    // A stray `item` skips the command's gate (explicit targets do): the command itself must refuse.
    let forms = [json!({}), json!({"item": 1})];
    // Nothing renders.
    assert!(!s.is_enabled("renderQueue.pause") && !s.is_enabled("renderQueue.resume"));
    for p in &forms {
        let e = s.execute("renderQueue.pause", p.clone()).unwrap_err().to_string();
        assert!(e.contains("not rendering"), "{e}");
        assert!(s.execute("renderQueue.resume", p.clone()).is_err());
    }
    add_out(&mut s, "pause_refuse");
    s.execute("renderQueue.render", json!({"wait": false})).unwrap();
    feed(&tx, 1);
    wait_for(&mut s, "one frame", |l| l["progress"]["done"] == 1);
    // Rendering, not paused.
    assert!(s.is_enabled("renderQueue.pause") && !s.is_enabled("renderQueue.resume"));
    for p in &forms {
        let e = s.execute("renderQueue.resume", p.clone()).unwrap_err().to_string();
        assert!(e.contains("the render is not paused"), "{e}");
    }
    assert_eq!(rq_list(&mut s)["paused"], false);
    s.execute("renderQueue.pause", json!({})).unwrap();
    // Paused.
    assert!(!s.is_enabled("renderQueue.pause") && s.is_enabled("renderQueue.resume"));
    for p in &forms {
        let e = s.execute("renderQueue.pause", p.clone()).unwrap_err().to_string();
        assert!(e.contains("the render is already paused"), "{e}");
    }
    assert_eq!(rq_list(&mut s)["paused"], true);
    s.execute("renderQueue.stop", json!({})).unwrap();
    drop(tx);
    wait_for(&mut s, "the end", |l| l["rendering"] == false);
}

#[test]
fn a_pause_in_the_last_batch_lets_the_item_finish() {
    let (mut s, ex, tx) = stepped(5);
    let a = add_out(&mut s, "pause_last_a");
    let b = add_out(&mut s, "pause_last_b");
    s.execute("renderQueue.render", json!({"wait": false})).unwrap();
    feed(&tx, 4);
    wait_for(&mut s, "all frames but one", |l| l["progress"]["done"] == 4);
    s.execute("renderQueue.pause", json!({})).unwrap();
    feed(&tx, 1);
    // The item's file is finished; the run stands still before the next item.
    let l = wait_for(&mut s, "the worker to stand still", |l| l["progress"]["held"] == true);
    assert_eq!(status_of(&l, a), "Done", "{l}");
    assert_eq!(status_of(&l, b), "Queued", "{l}");
    feed(&tx, 5);
    std::thread::sleep(std::time::Duration::from_millis(60));
    assert_eq!(ex.started(), 5, "the next item does not start while paused");
    assert_eq!(ex.log.lock().unwrap().len(), 1);
    s.execute("renderQueue.resume", json!({})).unwrap();
    let l = wait_for(&mut s, "the end", |l| l["rendering"] == false);
    assert_eq!((status_of(&l, a), status_of(&l, b)), ("Done".to_string(), "Done".to_string()));
    assert_eq!(ex.started(), 10);
}

#[test]
fn a_pause_that_never_holds_ends_as_a_finished_render() {
    let (mut s, _ex, tx) = stepped(3);
    let a = add_out(&mut s, "pause_never_held");
    s.execute("renderQueue.render", json!({"wait": false})).unwrap();
    feed(&tx, 2);
    wait_for(&mut s, "all frames but one", |l| l["progress"]["done"] == 2);
    s.execute("renderQueue.pause", json!({})).unwrap();
    // The last item's last frames: nothing is left to hold, the render ends.
    feed(&tx, 1);
    let l = wait_for(&mut s, "the end", |l| l["rendering"] == false);
    assert_eq!(status_of(&l, a), "Done");
    assert_eq!(l["paused"], false);
    assert!(!s.is_enabled("renderQueue.resume"));
    let events = s.drain_events();
    assert!(events.iter().any(|e| matches!(e, Event::Toast { message, error: false } if message.starts_with("Rendered 1 item"))), "{events:?}");
}

#[test]
fn the_time_a_render_stands_still_is_not_render_time() {
    let (mut s, _ex, tx) = stepped(3);
    add_out(&mut s, "pause_time");
    let t0 = std::time::Instant::now();
    s.execute("renderQueue.render", json!({"wait": false})).unwrap();
    feed(&tx, 1);
    wait_for(&mut s, "one frame", |l| l["progress"]["done"] == 1);
    s.execute("renderQueue.pause", json!({})).unwrap();
    feed(&tx, 1);
    wait_for(&mut s, "the worker to stand still", |l| l["progress"]["held"] == true);
    std::thread::sleep(std::time::Duration::from_millis(300));
    s.execute("renderQueue.resume", json!({})).unwrap();
    feed(&tx, 1);
    wait_for(&mut s, "the end", |l| l["rendering"] == false);
    let wall = t0.elapsed().as_secs_f64();
    let render_time = s.project.render_queue[0].render_time.unwrap();
    assert!(render_time + 0.25 <= wall, "Render Time {render_time} s leaves out the 0.3 s the worker stood still (wall {wall} s)");
}

#[test]
fn replacing_the_project_while_paused_stops_the_render() {
    let (mut s, ex, tx) = stepped(6);
    add_out(&mut s, "pause_close");
    s.execute("renderQueue.render", json!({"wait": false})).unwrap();
    feed(&tx, 1);
    wait_for(&mut s, "one frame", |l| l["progress"]["done"] == 1);
    s.execute("renderQueue.pause", json!({})).unwrap();
    feed(&tx, 1);
    wait_for(&mut s, "the worker to stand still", |l| l["progress"]["held"] == true);
    // Waits for the worker: it must wake up from its pause to see the stop.
    s.replace_project(effectcraft_project::Project::default(), None);
    assert!(s.render_job.is_none());
    assert_eq!(ex.started(), 2);
    assert_eq!(rq_list(&mut s)["paused"], false);
}

// ---- Render control: adding jobs while a render runs ----

/// An item's place in the running render as `renderQueue.list` says it ("rendering", "waiting").
fn in_run(l: &serde_json::Value, id: u64) -> Option<String> {
    let items = l["items"].as_array().unwrap();
    let it = items.iter().find(|i| i["id"].as_u64() == Some(id)).unwrap_or_else(|| panic!("no item {id} in {l}"));
    it.get("inRun").and_then(|v| v.as_str()).map(str::to_string)
}

fn file_names(ex: &Stepped) -> Vec<String> {
    ex.log.lock().unwrap().iter().map(|p| std::path::Path::new(p).file_name().unwrap().to_string_lossy().into_owned()).collect()
}

/// A [`Stepped`] session whose first item is rendering (one frame done).
fn rendering_one(frames: u64, name: &str) -> (Session, Arc<Stepped>, std::sync::mpsc::Sender<()>, u64) {
    let (mut s, ex, tx) = stepped(frames);
    let a = add_out(&mut s, name);
    s.execute("renderQueue.render", json!({"wait": false})).unwrap();
    feed(&tx, 1);
    wait_for(&mut s, "one frame", |l| l["progress"]["done"] == 1);
    (s, ex, tx, a)
}

/// Stop the render and wait for its end, so no worker is left waiting for a token.
fn stop_and_wait(s: &mut Session, tx: std::sync::mpsc::Sender<()>) -> serde_json::Value {
    s.execute("renderQueue.stop", json!({})).unwrap();
    drop(tx);
    wait_for(s, "the end", |l| l["rendering"] == false)
}

#[test]
fn render_during_a_render_adds_the_new_items_to_the_run() {
    let (mut s, ex, tx, a) = rendering_one(3, "join_a");
    // (a named comp: this form of add runs during a render)
    let b = add_out(&mut s, "join_b");
    assert!(s.is_enabled("renderQueue.render"), "something new is queued");
    let r = s.execute("renderQueue.render", json!({"wait": false})).unwrap();
    assert_eq!((&r["joined"], &r["rendering"]), (&json!(true), &json!(true)), "{r}");
    let joined: Vec<u64> = r["items"].as_array().unwrap().iter().filter_map(|i| i["id"].as_u64()).collect();
    assert_eq!(joined, [b], "only the new item joins");
    let l = rq_list(&mut s);
    assert_eq!((in_run(&l, a).as_deref(), in_run(&l, b).as_deref()), (Some("rendering"), Some("waiting")), "{l}");
    assert_eq!(l["progress"]["items_total"], 2);
    assert!(!s.is_enabled("renderQueue.render"), "nothing new is left to add");
    s.drain_events();
    feed(&tx, 5);
    let l = wait_for(&mut s, "the end", |l| l["rendering"] == false);
    assert_eq!((status_of(&l, a), status_of(&l, b)), ("Done".to_string(), "Done".to_string()));
    assert_eq!(file_names(&ex), ["join_a.mp4", "join_b.mp4"], "the new item starts after the one that was rendering");
    assert_eq!((in_run(&l, a), in_run(&l, b)), (None, None));
    let events = s.drain_events();
    let toasts: Vec<&str> = events.iter().filter_map(|e| if let Event::Toast { message, .. } = e { Some(message.as_str()) } else { None }).collect();
    assert!(matches!(toasts.as_slice(), [one] if one.starts_with("Rendered 2 item(s)")), "one run, one toast: {toasts:?}");
}

#[test]
fn a_joined_item_renders_the_project_as_it_was_at_its_render_press() {
    let (mut s, ex, tx, _a) = rendering_one(2, "join_state_a");
    let layers = s.active_comp().unwrap().layers.len();
    add_out(&mut s, "join_state_b");
    // An edit after the add and before the Render press is in the picture; one after it is not.
    s.execute("layer.newNull", json!({})).unwrap();
    s.execute("renderQueue.render", json!({"wait": false})).unwrap();
    s.execute("layer.newNull", json!({})).unwrap();
    feed(&tx, 3);
    wait_for(&mut s, "the end", |l| l["rendering"] == false);
    assert_eq!(*ex.layers.lock().unwrap(), [layers, layers + 1]);
    assert_eq!(s.active_comp().unwrap().layers.len(), layers + 2);
}

#[test]
fn render_with_nothing_new_is_refused_with_the_old_words() {
    let (mut s, _ex, tx, a) = rendering_one(3, "join_nothing");
    assert!(!s.is_enabled("renderQueue.render"));
    // (the last form names an item, which skips the gate: the command itself refuses too)
    for p in [json!({"wait": false}), json!({}), json!({"wait": false, "item": a})] {
        let e = s.execute("renderQueue.render", p.clone()).unwrap_err().to_string();
        assert!(e.contains("already in progress"), "{p}: {e}");
    }
    let b = add_out(&mut s, "join_nothing_b");
    // A render that waits cannot join: it would wait for the other caller's items too.
    let e = s.execute("renderQueue.render", json!({})).unwrap_err().to_string();
    assert!(e.contains("already in progress") && e.contains("wait: false"), "{e}");
    assert_eq!(in_run(&rq_list(&mut s), b), None);
    let l = stop_and_wait(&mut s, tx);
    assert_eq!((status_of(&l, a), status_of(&l, b)), ("User Stopped".to_string(), "Queued".to_string()), "the stop is for the items in the run");
}

#[test]
fn a_new_item_may_not_write_the_file_of_an_item_in_the_run() {
    let (mut s, ex, tx, _a) = rendering_one(3, "join_same");
    let b = add_out(&mut s, "join_same");
    let c = add_out(&mut s, "join_other");
    let e = s.execute("renderQueue.render", json!({"wait": false})).unwrap_err().to_string();
    assert!(e.contains("would both write") && e.contains("join_same.mp4"), "{e}");
    let l = rq_list(&mut s);
    assert_eq!((in_run(&l, b), in_run(&l, c)), (None, None), "nothing joins");
    assert_eq!(l["progress"]["items_total"], 1);
    stop_and_wait(&mut s, tx);
    assert_eq!(file_names(&ex), ["join_same.mp4"]);
}

/// A stopped render that still finishes its frames takes no new items: they would end as User
/// Stopped without rendering.
#[test]
fn render_does_not_join_a_run_that_is_stopping() {
    let (mut s, ex, tx, a) = rendering_one(3, "join_stopping");
    s.execute("renderQueue.stop", json!({})).unwrap();
    let b = add_out(&mut s, "join_stopping_b");
    let pressed = s.execute("renderQueue.render", json!({"wait": false}));
    assert_eq!(in_run(&rq_list(&mut s), b), None, "the new item is not in the stopping run: {pressed:?}");
    drop(tx);
    let l = wait_for(&mut s, "the end", |l| l["rendering"] == false);
    assert_eq!((status_of(&l, a), status_of(&l, b)), ("User Stopped".to_string(), "Queued".to_string()), "the new item still waits for its render");
    assert_eq!(file_names(&ex), ["join_stopping.mp4"]);
}

#[test]
fn a_script_render_does_not_join() {
    let (mut s, _ex, tx, _a) = rendering_one(3, "join_script");
    let b = add_out(&mut s, "join_script_b");
    // A script waits for its render: joined to the user's run it would hold the window until
    // that run ends.
    let e = s.execute_for_script("renderQueue.render", json!({"wait": false})).unwrap_err().to_string();
    assert!(e.contains("a render is already in progress"), "{e}");
    assert_eq!(in_run(&rq_list(&mut s), b), None);
    assert!(s.is_enabled("renderQueue.render"), "the user can still add it");
    stop_and_wait(&mut s, tx);
}

#[test]
fn a_join_that_loses_the_race_starts_a_fresh_run() {
    let (mut s, ex, tx, a) = rendering_one(2, "race_a");
    let b = add_out(&mut s, "race_b");
    // The worker's state at its very end: it found nothing left to render and is closing.
    crate::render_queue::lock(&s.render_job.as_ref().unwrap().shared.waiting).closed = true;
    // The run ends a moment after the Render press.
    let last = tx.clone();
    let feeder = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(100));
        let _ = last.send(());
    });
    let r = s.execute("renderQueue.render", json!({"wait": false})).unwrap();
    feeder.join().unwrap();
    assert!(r.get("joined").is_none(), "too late to join, so a new run starts: {r}");
    assert_eq!(r["rendering"], true);
    let started: Vec<u64> = r["items"].as_array().unwrap().iter().filter_map(|i| i["id"].as_u64()).collect();
    assert_eq!(started, [b]);
    feed(&tx, 2);
    let l = wait_for(&mut s, "the end", |l| l["rendering"] == false);
    assert_eq!((status_of(&l, a), status_of(&l, b)), ("Done".to_string(), "Done".to_string()));
    assert_eq!(file_names(&ex), ["race_a.mp4", "race_b.mp4"]);
    let events = s.drain_events();
    let runs = events.iter().filter(|e| matches!(e, Event::Toast { message, .. } if message.starts_with("Rendered 1 item(s)"))).count();
    assert_eq!(runs, 2, "two runs of one item each: {events:?}");
}

#[test]
fn an_item_that_joins_a_paused_render_waits_for_the_resume() {
    let (mut s, ex, tx, a) = rendering_one(3, "join_paused_a");
    s.execute("renderQueue.pause", json!({})).unwrap();
    feed(&tx, 1);
    wait_for(&mut s, "the worker to stand still", |l| l["progress"]["held"] == true);
    let b = add_out(&mut s, "join_paused_b");
    assert_eq!(s.execute("renderQueue.render", json!({"wait": false})).unwrap()["joined"], true);
    feed(&tx, 4);
    std::thread::sleep(std::time::Duration::from_millis(60));
    let l = rq_list(&mut s);
    assert_eq!((ex.started(), in_run(&l, b).as_deref(), l["paused"].as_bool()), (2, Some("waiting"), Some(true)), "{l}");
    s.execute("renderQueue.resume", json!({})).unwrap();
    let l = wait_for(&mut s, "the end", |l| l["rendering"] == false);
    assert_eq!((status_of(&l, a), status_of(&l, b)), ("Done".to_string(), "Done".to_string()));
}

// ---- Render control: the queue while a render runs ----

/// `params` with the keys of `target` added.
fn with(params: &serde_json::Value, target: serde_json::Value) -> serde_json::Value {
    let mut p = params.clone();
    for (k, v) in target.as_object().unwrap() {
        p[k.as_str()] = v.clone();
    }
    p
}

#[test]
fn the_rendering_item_and_waiting_items_refuse_changes() {
    let (mut s, _ex, tx, a) = rendering_one(3, "lock_a");
    let b = add_out(&mut s, "lock_b");
    s.execute("renderQueue.render", json!({"wait": false})).unwrap();
    // The third item is queued but not in the run.
    let c = add_out(&mut s, "lock_c");
    let template = s.execute("renderQueue.templates", json!({})).unwrap()["renderSettings"][0]["name"].as_str().unwrap().to_string();
    let changes = [
        ("renderQueue.setRenderSettings", json!({"quality": "draft"})),
        ("renderQueue.setOutputModule", json!({"format": "png"})),
        ("renderQueue.setOutput", json!({"path": crate::tests::stubs::tmp_out("rq/lock_other.mp4")})),
        ("renderQueue.applyTemplate", json!({"renderSettings": template})),
        ("renderQueue.setLog", json!({"log": "plusSettings"})),
        ("render.addOutputModule", json!({"format": "png"})),
    ];
    let kept = |s: &Session| {
        s.project.render_queue.iter().map(|i| (i.id, i.settings.clone(), i.output.clone(), i.extra_outputs.clone(), i.log, i.render)).collect::<Vec<_>>()
    };
    let before = kept(&s);
    let rendering = "item #1 is rendering: stop the render first";
    let waiting = "item #2 is waiting in the running render: untick Render to change it";
    for (cmd, params) in &changes {
        // By id the command's gate is skipped, so the command itself must refuse, and say why.
        for (id, why) in [(a, rendering), (b, waiting)] {
            let e = s.execute(cmd, with(params, json!({"item": id}))).unwrap_err().to_string();
            assert!(e.contains(why), "{cmd} item {id}: {e}");
        }
        for index in [1, 2] {
            assert!(s.execute(cmd, with(params, json!({"index": index}))).is_err(), "{cmd} index {index}");
        }
    }
    // The item that renders can be neither removed nor unticked.
    for (cmd, params) in [("renderQueue.remove", json!({})), ("renderQueue.setRender", json!({"render": false}))] {
        let e = s.execute(cmd, with(&params, json!({"item": a}))).unwrap_err().to_string();
        assert!(e.contains(rendering), "{cmd}: {e}");
        assert!(s.execute(cmd, with(&params, json!({"index": 1}))).is_err(), "{cmd} index 1");
    }
    assert_eq!(kept(&s), before, "a refused change changes nothing");
    // Neither can a change to several items when one of them is in the run.
    for (cmd, params) in &changes {
        if *cmd != "render.addOutputModule" {
            let e = s.execute(cmd, with(params, json!({"items": [c, b]}))).unwrap_err().to_string();
            assert!(e.contains(waiting), "{cmd} on several items: {e}");
        }
    }
    let e = s.execute("renderQueue.remove", json!({"items": [a, c]})).unwrap_err().to_string();
    assert!(e.contains(rendering), "{e}");
    assert_eq!(kept(&s), before, "a refused change of several items changes nothing");
    // A copy of an item in the run is a new item outside it.
    let copy = s.execute("renderQueue.duplicate", json!({"item": a})).unwrap()["item"].as_u64().unwrap();
    let l = rq_list(&mut s);
    assert_eq!((in_run(&l, copy), status_of(&l, copy)), (None, "Queued".to_string()));
    // The items outside the run change as always.
    for (cmd, params) in &changes {
        s.execute(cmd, with(params, json!({"item": c}))).unwrap_or_else(|e| panic!("{cmd} on an item outside the run: {e}"));
    }
    stop_and_wait(&mut s, tx);
}

#[test]
fn removing_or_unticking_a_waiting_item_takes_it_out_of_the_run() {
    let (mut s, ex, tx, a) = rendering_one(2, "out_a");
    let (b, c, d) = (add_out(&mut s, "out_b"), add_out(&mut s, "out_c"), add_out(&mut s, "out_d"));
    s.execute("renderQueue.render", json!({"wait": false})).unwrap();
    s.execute("renderQueue.remove", json!({"item": b})).unwrap();
    s.execute("renderQueue.setRender", json!({"item": c, "render": false})).unwrap();
    let l = rq_list(&mut s);
    assert_eq!((in_run(&l, c), in_run(&l, d).as_deref()), (None, Some("waiting")), "{l}");
    assert_eq!(l["progress"]["items_total"], 2);
    // Ticked again it is queued, and outside the run until Render is pressed again.
    s.execute("renderQueue.setRender", json!({"item": c, "render": true})).unwrap();
    let l = rq_list(&mut s);
    assert_eq!((status_of(&l, c), in_run(&l, c)), ("Queued".to_string(), None));
    assert!(s.is_enabled("renderQueue.render"));
    s.drain_events();
    feed(&tx, 20);
    let l = wait_for(&mut s, "the end", |l| l["rendering"] == false);
    assert_eq!(file_names(&ex), ["out_a.mp4", "out_d.mp4"]);
    assert_eq!((status_of(&l, a), status_of(&l, c), status_of(&l, d)), ("Done".to_string(), "Queued".to_string(), "Done".to_string()));
    let events = s.drain_events();
    assert!(events.iter().any(|e| matches!(e, Event::Toast { message, .. } if message.starts_with("Rendered 2 item(s)"))), "{events:?}");
}

#[test]
fn moving_a_waiting_item_changes_its_turn() {
    let (mut s, ex, tx, _a) = rendering_one(2, "turn_a");
    let (_b, c) = (add_out(&mut s, "turn_b"), add_out(&mut s, "turn_c"));
    s.execute("renderQueue.render", json!({"wait": false})).unwrap();
    s.execute("renderQueue.move", json!({"item": c, "to": 2})).unwrap();
    feed(&tx, 20);
    wait_for(&mut s, "the end", |l| l["rendering"] == false);
    assert_eq!(file_names(&ex), ["turn_a.mp4", "turn_c.mp4", "turn_b.mp4"], "waiting items render in the order of the list");
}

#[test]
fn undo_of_an_add_takes_a_waiting_item_out_of_the_run() {
    let (mut s, ex, tx, _a) = rendering_one(2, "undo_a");
    let b = add_out(&mut s, "undo_b");
    s.execute("renderQueue.render", json!({"wait": false})).unwrap();
    assert_eq!(in_run(&rq_list(&mut s), b).as_deref(), Some("waiting"));
    s.undo();
    let l = rq_list(&mut s);
    assert_eq!(l["items"].as_array().unwrap().len(), 1, "{l}");
    assert_eq!(l["progress"]["items_total"], 1);
    feed(&tx, 20);
    wait_for(&mut s, "the end", |l| l["rendering"] == false);
    assert_eq!(file_names(&ex), ["undo_a.mp4"]);
}

#[test]
fn nothing_is_locked_once_the_job_is_finished_but_not_polled() {
    let (mut s, _ex, tx, a) = rendering_one(2, "free_a");
    feed(&tx, 1);
    let t0 = std::time::Instant::now();
    while s.is_rendering() {
        assert!(t0.elapsed().as_secs() < 20);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    // The job is over but nobody polled it: the item's saved status still says it renders.
    assert!(s.render_job.is_some());
    assert_eq!(s.project.render_queue[0].status.label(), "Rendering");
    assert_eq!(s.run_place(a), None);
    s.execute("renderQueue.setOutput", json!({"item": a, "path": crate::tests::stubs::tmp_out("rq/free_other.mp4")})).unwrap();
    s.execute("renderQueue.remove", json!({"item": a})).unwrap();
    assert!(s.project.render_queue.is_empty());
}

#[test]
fn a_second_render_press_right_after_the_first_never_adds_its_items_again() {
    // Review: the items went into the run only once the worker thread had started, so a Render
    // press just after the first one (a double click, two quick requests) found them outside the
    // run and added them again: each would render twice.
    for k in 0..10 {
        let (mut s, _ex, tx) = stepped(2);
        let a = add_out(&mut s, &format!("twice_{k}"));
        s.execute("renderQueue.render", json!({"wait": false})).unwrap();
        assert!(s.run_place(a).is_some(), "round {k}: the item is in the run as soon as Render returns");
        let e = s.execute("renderQueue.render", json!({"wait": false})).unwrap_err().to_string();
        assert!(e.contains("nothing new is queued"), "round {k}: {e}");
        assert_eq!(rq_list(&mut s)["progress"]["items_total"], 1, "round {k}");
        stop_and_wait(&mut s, tx);
    }
}

#[test]
fn a_new_item_never_takes_the_id_of_the_item_that_renders() {
    // Review: undo of the add of the item that renders takes it off the list while it renders.
    // A new item then got the same id: it showed that render's progress, was locked, and ended
    // "Done" without being rendered.
    let (mut s, ex, tx, a) = rendering_one(2, "same_id_a");
    s.undo();
    assert!(s.project.render_queue.is_empty(), "the undo took the rendering item off the list");
    let comp = s.active_comp_id().unwrap().0;
    let file = |name: &str| crate::tests::stubs::tmp_out(&format!("rq/{name}"));
    for (command, params) in [
        ("file.createProxy", json!({"comp": comp, "kind": "still", "path": file("same_id_proxy.png")})),
        ("comp.saveFrameAs", json!({"comp": comp, "queue": true, "path": file("same_id_frame.png")})),
    ] {
        let id = s.execute(command, params).unwrap()["item"].as_u64().unwrap();
        assert_ne!(id, a, "{command}: a new item has its own id");
        s.undo();
        assert!(s.project.render_queue.is_empty(), "{command} is one step");
    }
    let b = add_out(&mut s, "same_id_b");
    assert_ne!(b, a, "a new item has its own id");
    assert_eq!(s.run_place(b), None, "the new item is not in the run");
    let copy = s.execute("renderQueue.duplicate", json!({"item": b})).unwrap()["item"].as_u64().unwrap();
    assert!(copy != a && copy != b);
    feed(&tx, 5);
    let l = wait_for(&mut s, "the end", |l| l["rendering"] == false);
    assert_eq!(status_of(&l, b), "Queued", "the new item was not rendered: {l}");
    assert_eq!(file_names(&ex), ["same_id_a.mp4"]);
}

// ---- Render control: the thread limit ----

#[test]
fn render_threads_is_a_setting_with_the_rules_of_a_whole_number() {
    let mut s = demo();
    let get = |s: &mut Session| s.execute("prefs.get", json!({"key": "memory.renderThreads"})).unwrap();
    assert!(crate::settings::prefs::pages_json().to_string().contains("memory.renderThreads"), "the Memory & CPU page lists it");
    assert_eq!(get(&mut s), json!(0), "every thread until it is set");
    // A fraction is rounded, a negative number means every thread, a number above the threads
    // there are is kept (no limit), and text that is not a number is refused.
    for (value, want) in [(json!(2.6), json!(3)), (json!(-3), json!(0)), (json!(999), json!(999))] {
        s.execute("prefs.set", json!({"key": "memory.renderThreads", "value": value})).unwrap();
        assert_eq!(get(&mut s), want, "{value}");
    }
    assert!(s.execute("prefs.set", json!({"key": "memory.renderThreads", "value": "abc"})).is_err());
    assert_eq!(get(&mut s), json!(999), "a refused value changes nothing");
}

#[test]
fn the_render_threads_setting_reaches_every_job_and_follows_a_change_mid_run() {
    let (mut s, ex, tx) = stepped(2);
    let set = |s: &mut Session, n: u64| {
        s.execute("prefs.set", json!({"key": "memory.renderThreads", "value": n})).unwrap();
    };
    // A render that blocks (nobody polls it) starts with the setting too.
    set(&mut s, 3);
    add_out(&mut s, "threads_a");
    feed(&tx, 2);
    s.execute("renderQueue.render", json!({})).unwrap();
    assert_eq!(*ex.threads.lock().unwrap(), [3, 3]);
    ex.threads.lock().unwrap().clear();
    // Changed while a render runs: the next frames follow.
    set(&mut s, 2);
    add_out(&mut s, "threads_b");
    s.execute("renderQueue.render", json!({"wait": false})).unwrap();
    feed(&tx, 1);
    wait_for(&mut s, "one frame", |l| l["progress"]["done"] == 1);
    set(&mut s, 5);
    rq_list(&mut s);
    feed(&tx, 1);
    wait_for(&mut s, "the end", |l| l["rendering"] == false);
    assert_eq!(*ex.threads.lock().unwrap(), [2, 5]);
}

#[test]
fn a_joined_item_takes_switches_affect_nested_comps_from_its_own_press() {
    let (mut s, ex, tx, _a) = rendering_one(2, "nested_a");
    let was = s.prefs.general.switches_affect_nested_comps;
    s.prefs.general.switches_affect_nested_comps = !was;
    add_out(&mut s, "nested_b");
    s.execute("renderQueue.render", json!({"wait": false})).unwrap();
    feed(&tx, 3);
    wait_for(&mut s, "the end", |l| l["rendering"] == false);
    assert_eq!(*ex.nested.lock().unwrap(), [was, !was]);
}

#[test]
fn undo_after_a_render_does_not_leave_its_item_rendering() {
    let (mut s, _ex, tx, a) = rendering_one(2, "ended_a");
    // A queue edit while it renders: the state before it holds the item as Rendering.
    let b = add_out(&mut s, "ended_b");
    feed(&tx, 1);
    wait_for(&mut s, "the end", |l| l["rendering"] == false);
    s.undo();
    let l = rq_list(&mut s);
    assert_eq!(status_of(&l, a), "Done", "{l}");
    assert!(!s.project.render_queue[0].render && s.project.render_queue[0].render_time.is_some(), "{l}");
    s.redo();
    let l = rq_list(&mut s);
    assert_eq!((status_of(&l, a), status_of(&l, b)), ("Done".to_string(), "Queued".to_string()), "{l}");
}

#[test]
fn a_join_says_why_the_only_new_item_cannot_start() {
    /// Writes no format at all.
    struct NoFormats;
    impl Exporter for NoFormats {
        fn formats(&self) -> Vec<OutputFormat> {
            Vec::new()
        }
        fn export(&self, _: &ExportJob, _: &mut dyn FnMut(u64, u64) -> bool) -> Result<ExportResult, String> {
            Err("not used".into())
        }
    }
    let (mut s, _ex, tx, _a) = rendering_one(3, "why_a");
    let b = add_out(&mut s, "why_b");
    // (the running job keeps its own exporter)
    s.exporter = Some(Arc::new(NoFormats));
    let e = s.execute("renderQueue.render", json!({"wait": false})).unwrap_err().to_string();
    assert!(e.contains("export is not available"), "{e}");
    assert_eq!(s.run_place(b), None);
    stop_and_wait(&mut s, tx);
}

#[test]
fn a_script_render_can_be_paused_and_resumed() {
    let (mut s, _ex, tx, _a) = rendering_one(3, "script_pause");
    // What the frontend sets while a script waits for its render.
    s.script_ui.render_host = Some(0);
    s.execute("renderQueue.pause", json!({})).unwrap();
    assert!(s.render_paused() && s.is_enabled("renderQueue.resume"));
    s.execute("renderQueue.resume", json!({})).unwrap();
    assert!(!s.render_paused());
    s.script_ui.render_host = None;
    stop_and_wait(&mut s, tx);
}

// ---- How a render ended, across saving, undo and redo ----

#[test]
fn a_project_auto_saved_during_a_paused_render_opens_with_the_item_queued() {
    let (mut s, _ex, tx) = stepped(4);
    let dir = std::env::temp_dir().join(format!("effectcraft-rq-autosave-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    s.execute("file.saveAs", json!({"path": dir.join("Paused.ecproj").to_string_lossy()})).unwrap();
    add_out(&mut s, "autosaved");
    s.execute("renderQueue.render", json!({"wait": false})).unwrap();
    feed(&tx, 1);
    wait_for(&mut s, "one frame", |l| l["progress"]["done"] == 1);
    s.execute("renderQueue.pause", json!({})).unwrap();
    feed(&tx, 1);
    wait_for(&mut s, "the worker to stand still", |l| l["progress"]["held"] == true);
    let path = s.autosave_now().unwrap();
    s.autosave_wait().unwrap();

    let (mut other, _) = rq_session();
    other.execute("file.open", json!({"path": path})).unwrap();
    let item = &other.project.render_queue[0];
    assert_eq!((&item.status, item.started), (&RenderStatus::Queued, None));
    assert!(!other.is_dirty());
    assert!(other.is_enabled("renderQueue.render"));
    stop_and_wait(&mut s, tx);
}

#[test]
fn undo_after_a_render_does_not_queue_a_finished_item_that_was_waiting() {
    let (mut s, _ex, tx) = stepped(2);
    let (_a, b) = (add_out(&mut s, "waited_a"), add_out(&mut s, "waited_b"));
    s.execute("renderQueue.render", json!({"wait": false})).unwrap();
    feed(&tx, 1);
    wait_for(&mut s, "one frame", |l| l["progress"]["done"] == 1);
    // The state before this add holds the second item as waiting.
    add_out(&mut s, "waited_c");
    feed(&tx, 3);
    wait_for(&mut s, "the end", |l| l["rendering"] == false);
    s.undo();
    let l = rq_list(&mut s);
    assert_eq!(status_of(&l, b), "Done", "{l}");
    assert!(!s.project.render_queue[1].render && s.project.render_queue[1].last_output.is_some(), "{l}");
    let e = s.execute("renderQueue.render", json!({})).unwrap_err().to_string();
    assert!(e.contains("nothing is queued"), "{e}");
}

#[test]
fn an_item_ticked_again_on_purpose_stays_queued_across_undo_and_redo() {
    let (mut s, _ex, tx) = stepped(1);
    let a = add_out(&mut s, "ticked_again");
    feed(&tx, 1);
    s.execute("renderQueue.render", json!({})).unwrap();
    s.execute("renderQueue.setRender", json!({"item": a, "render": true})).unwrap();
    add_out(&mut s, "ticked_again_b");
    s.undo();
    assert_eq!(status_of(&rq_list(&mut s), a), "Queued");
    s.undo();
    assert_eq!(status_of(&rq_list(&mut s), a), "Done");
    s.redo();
    assert_eq!(status_of(&rq_list(&mut s), a), "Queued");
    assert!(s.project.render_queue[0].render);
}

#[test]
fn redo_of_an_add_undone_during_its_render_brings_back_the_result() {
    let (mut s, _ex, tx, a) = rendering_one(2, "redo_ended");
    s.undo();
    assert!(s.project.render_queue.is_empty());
    feed(&tx, 1);
    wait_for(&mut s, "the end", |l| l["rendering"] == false);
    s.redo();
    let l = rq_list(&mut s);
    assert_eq!(status_of(&l, a), "Done", "{l}");
    let item = &s.project.render_queue[0];
    assert!(!item.render && item.last_output.is_some() && item.render_time.is_some(), "{l}");
}

/// An undo during the render puts back a copy of the item from before it started. How the render
/// ended stays through later undo and redo all the same.
#[test]
fn an_item_finished_after_an_undo_during_its_render_stays_done() {
    for undos in [1, 2] {
        let (mut s, _ex, tx) = stepped(2);
        let a = add_out(&mut s, &format!("undone_mid_{undos}"));
        s.execute("layer.newSolid", json!({"color": "#ff0000"})).unwrap();
        s.execute("layer.newSolid", json!({"color": "#00ff00"})).unwrap();
        s.execute("renderQueue.render", json!({"wait": false})).unwrap();
        feed(&tx, 1);
        wait_for(&mut s, "one frame", |l| l["progress"]["done"] == 1);
        for _ in 0..undos {
            assert!(s.undo());
        }
        feed(&tx, 1);
        wait_for(&mut s, "the end", |l| l["rendering"] == false);
        // One more step back, or forward again after two.
        assert!(if undos == 1 { s.undo() } else { s.redo() });
        let l = rq_list(&mut s);
        assert_eq!(status_of(&l, a), "Done", "{undos}: {l}");
        assert!(!s.project.render_queue[0].render, "{undos}: {l}");
    }
}
