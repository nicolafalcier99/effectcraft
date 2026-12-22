//! Linked footage in an export: a read the other application did not answer is asked again, and
//! one that keeps failing fails the job, also when it may render without missing files.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use effectcraft_color::Label;
use effectcraft_export::render_queue::*;
use effectcraft_export::{ExportError, Job, JobOptions, Sink, export};
use effectcraft_keyframe::Value;
use effectcraft_project::{Comp, Footage, FootageKind, ItemId, ItemKind, LayerSource, Project, Solid, build};
use effectcraft_raster::Image;
use effectcraft_render::{FootageSource, LinkedReads, note_link_failure};
use effectcraft_time::{FrameRate, Tick};

/// Linked footage whose first `pictures` picture reads and first `sounds` sound reads fail.
struct Linked {
    pictures: AtomicUsize,
    sounds: AtomicUsize,
}

fn fails(left: &AtomicUsize) -> bool {
    let failed = left.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1)).is_ok();
    if failed {
        note_link_failure("FilmCraft did not answer", Duration::from_millis(5));
    }
    failed
}

impl FootageSource for Linked {
    fn frame(&self, _: ItemId, _: &Footage, _: Tick) -> Option<Arc<Image>> {
        (!fails(&self.pictures)).then(|| Arc::new(Image::filled(16, 16, [0.0, 1.0, 0.0, 1.0])))
    }

    fn try_audio(&self, _: ItemId, _: &Footage, _: Tick, frames: usize, _: u32) -> Result<Option<Vec<f32>>, String> {
        if fails(&self.sounds) { Err("I/O error: FilmCraft did not answer".into()) } else { Ok(Some(vec![0.25; frames * 2])) }
    }
}

/// Export a comp showing one linked item, as the Render button does (missing files allowed).
fn run(source: &Linked, format: OutputFormat, path: &str) -> Result<(), String> {
    export_comp(source, format, path, false)
}

/// [`run`]; with `spectrum`, a solid above the item draws its sound with Audio Spectrum.
fn export_comp(source: &Linked, format: OutputFormat, path: &str, spectrum: bool) -> Result<(), String> {
    let sink: Box<Sink> = Box::new(|_: &str, _: Vec<u8>| {});
    export_to(source, format, path, spectrum, None, &sink).map_err(|e| e.to_string())
}

/// [`export_comp`] of any source, with a stop flag and where finished files go.
fn export_to(source: &dyn FootageSource, format: OutputFormat, path: &str, spectrum: bool, stop: Option<&AtomicBool>, sink: &Sink) -> Result<(), ExportError> {
    let mut p = Project::default();
    let mut comp = Comp::new(16, 16, FrameRate::new(10, 1), Tick::from_seconds_f64(0.5));
    let footage = Footage {
        path: "/nowhere/cut.craftlink".into(),
        kind: FootageKind::Video,
        has_video: true,
        has_audio: true,
        width: 16,
        height: 16,
        frame_rate: FrameRate::new(10, 1),
        duration: Tick::from_seconds_f64(0.5),
        ..Default::default()
    };
    let item = p.add_item("cut", Label::Red, None, ItemKind::Footage(footage));
    let layer = build::layer(&mut p, &comp, "cut", LayerSource::Footage { item }, (16, 16), None);
    let audio = layer.id.0;
    comp.layers.push(layer);
    if spectrum {
        let solid = Solid { color: [0.0; 3], width: 16, height: 16, pixel_aspect: 1.0 };
        let solid = p.add_item("Solid", Label::Red, None, ItemKind::Solid(solid));
        let mut top = build::layer(&mut p, &comp, "spectrum", LayerSource::Solid { item: solid }, (16, 16), None);
        let spec = effectcraft_effects::find("ec.generate.audiospectrum").expect("the effect");
        let mut next = p.next_id;
        let mut effect = effectcraft_effects::instantiate(spec, &mut build::Ids(&mut next), spec.name, [16.0, 16.0]);
        p.next_id = next;
        effect.prop_mut("audioLayer").expect("the layer parameter").value = Value::Layer(Some(audio));
        top.props.sub_mut("effects").expect("effects").children.push(effect.into());
        comp.layers.insert(0, top);
    }
    let cid = p.add_item("Comp", Label::Sandstone, None, ItemKind::Comp(comp.into()));
    let settings = RenderSettings::default();
    let output = OutputModule { format, ..Default::default() };
    let job = Job {
        project: &p,
        footage: source,
        expr: None,
        accel: None,
        comp: cid,
        settings: &settings,
        output: &output,
        path,
        sink: Some(sink),
        options: JobOptions { stop, ..Default::default() },
        nested_switches: true,
    };
    export(&job, &mut |_| true).map(|_| ())
}

#[test]
fn a_linked_picture_that_fails_once_is_asked_again_and_one_that_keeps_failing_fails_the_job() {
    let once = Linked { pictures: AtomicUsize::new(1), sounds: AtomicUsize::new(0) };
    run(&once, OutputFormat::PngSequence, "linked_[####].png").expect("the second answer completes the file");
    let never = Linked { pictures: AtomicUsize::new(usize::MAX), sounds: AtomicUsize::new(0) };
    let why = run(&never, OutputFormat::PngSequence, "linked_[####].png").expect_err("a picture is missing");
    assert!(why.contains("cut.craftlink") && why.contains("did not answer"), "{why}");
}

#[test]
fn linked_sound_that_fails_once_is_asked_again_and_one_that_keeps_failing_fails_the_job() {
    let once = Linked { pictures: AtomicUsize::new(0), sounds: AtomicUsize::new(1) };
    run(&once, OutputFormat::Wav, "linked.wav").expect("the second answer completes the file");
    let never = Linked { pictures: AtomicUsize::new(0), sounds: AtomicUsize::new(usize::MAX) };
    let why = run(&never, OutputFormat::Wav, "linked.wav").expect_err("the sound is missing");
    assert!(why.contains("cut.craftlink") && why.contains("did not answer"), "{why}");
}

#[test]
fn linked_sound_an_effect_reads_fails_the_job_when_it_keeps_failing() {
    let once = Linked { pictures: AtomicUsize::new(0), sounds: AtomicUsize::new(1) };
    export_comp(&once, OutputFormat::PngSequence, "spectrum_[####].png", true).expect("the second answer completes the file");
    let never = Linked { pictures: AtomicUsize::new(0), sounds: AtomicUsize::new(usize::MAX) };
    let why = export_comp(&never, OutputFormat::PngSequence, "spectrum_[####].png", true).expect_err("the effect's sound is missing");
    assert!(why.contains("cut.craftlink") && why.contains("did not answer"), "{why}");
}

#[test]
fn a_stopped_export_does_not_wait_for_a_linked_read() {
    let failure = OnceLock::new();
    let stop = AtomicBool::new(true);
    let linked = LinkedReads { failure: &failure, stop: Some(&stop) };
    let started = Instant::now();
    let read: Option<()> = linked.read(
        "cut.craftlink",
        || false,
        || {
            note_link_failure("FilmCraft did not answer", Duration::from_secs(60));
            None
        },
    );
    assert!(read.is_none() && failure.get().is_none());
    assert!(started.elapsed() < Duration::from_secs(30));
}

/// Linked sound that is not answered, and the render is stopped while it is waited for.
struct StoppedOnSound(AtomicBool);

impl FootageSource for StoppedOnSound {
    fn frame(&self, _: ItemId, _: &Footage, _: Tick) -> Option<Arc<Image>> {
        Some(Arc::new(Image::filled(16, 16, [0.0, 1.0, 0.0, 1.0])))
    }

    fn try_audio(&self, _: ItemId, _: &Footage, _: Tick, _: usize, _: u32) -> Result<Option<Vec<f32>>, String> {
        self.0.store(true, Ordering::SeqCst);
        note_link_failure("FilmCraft did not answer", Duration::from_secs(60));
        Err("I/O error: FilmCraft did not answer".into())
    }
}

#[test]
fn a_movie_stopped_while_it_waits_for_linked_sound_is_not_finished() {
    let source = StoppedOnSound(AtomicBool::new(false));
    let finished = Arc::new(Mutex::new(Vec::new()));
    let seen = finished.clone();
    let sink: Box<Sink> = Box::new(move |name: &str, _: Vec<u8>| seen.lock().unwrap().push(name.to_string()));
    // (5 frames: the sound is mixed after the last progress call)
    let out = export_to(&source, OutputFormat::ProRes, "stopped.mov", false, Some(&source.0), &sink);
    assert!(matches!(out, Err(ExportError::Cancelled)), "{out:?}");
    assert!(finished.lock().unwrap().is_empty(), "{finished:?}");
}
