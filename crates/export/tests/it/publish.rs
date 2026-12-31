//! What an export leaves on disk when it gives its new files their names.

use effectcraft_project::render_queue::{OutputFormat, OutputModule, RenderSettings};
use effectcraft_render::NoFootage;

use effectcraft_export::{Job, JobOptions, export};

use crate::support::{out_dir, project};

/// A file that another program puts at the output's name while the movie renders keeps that name,
/// and the finished movie is kept under a free one beside it.
#[test]
fn a_name_taken_during_the_render_keeps_both_files() {
    let (p, cid) = project(None);
    let dir = out_dir("name_taken");
    let movie = dir.join("clip.gif");
    let job = Job {
        project: &p,
        footage: &NoFootage,
        expr: None,
        accel: None,
        comp: cid,
        settings: &RenderSettings::default(),
        output: &OutputModule::for_format(OutputFormat::Gif),
        path: movie.to_str().unwrap(),
        sink: None,
        nested_switches: true,
        options: JobOptions::default(),
    };
    // Written once a frame is in, when the render has its own file open.
    let report = export(&job, &mut |p| {
        if p.done > 0 && !movie.exists() {
            std::fs::write(&movie, b"another's").unwrap();
        }
        true
    })
    .unwrap();
    assert_eq!(std::fs::read(&movie).unwrap(), b"another's");
    assert_ne!(std::path::Path::new(&report.path), movie);
    assert_eq!(std::fs::metadata(&report.path).unwrap().len(), report.bytes);
}
