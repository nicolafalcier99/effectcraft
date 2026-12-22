//! EffectCraft as the serving side of a link: [`EffectCraftHost`] answers the requests of
//! `craft_link::server`, and [`run`] is what `EffectCraft --link-serve` and
//! `effectcraft-cli link-serve` call.
//!
//! The host only passes requests on. [`ProjectCache`] holds the open projects and reads a project
//! again when its file changed, so every request asks the cache first and a save in EffectCraft
//! shows in the next frame without the client asking for `open`. Frame and audio requests also
//! have the project's footage looked at ([`crate::project_cache::Loaded::refresh_footage`]).

use std::io::Write;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

use craft_link::{App, AudioData, CreateSpec, FrameData, LinkError, LinkHost, Stamp, TargetInfo};
use effectcraft_engine::render::Accelerator;

use crate::project_cache::ProjectCache;
use crate::{audio, create, frame, targets};

/// A request names its project by an absolute path: a relative one would be read from whatever
/// folder the helper was started in.
fn absolute(project: &Path) -> Result<&Path, LinkError> {
    if project.is_absolute() { Ok(project) } else { Err(LinkError::Remote(format!("the project path is not absolute: {}", project.display()))) }
}

/// The projects FilmCraft has asked for, served from one helper process.
pub struct EffectCraftHost {
    cache: ProjectCache,
}

/// Set (to anything but nothing) to make the helper render on the CPU even where there is a GPU.
pub const CPU_ONLY_ENV: &str = "CRAFT_LINK_CPU";

impl EffectCraftHost {
    /// A host that renders on the CPU, as `effectcraft-cli` does without `--gpu`.
    pub fn new() -> Self {
        Self { cache: ProjectCache::new() }
    }

    /// A host that renders with the GPU compositor, as the EffectCraft window and
    /// `effectcraft-cli --gpu` do, where the machine has a usable GPU; on the CPU where it has
    /// none. The GPU is looked for when the first project is opened, so `hello` is answered at
    /// once, and one GPU device serves every project. The device keeps its CPU-or-GPU timings by
    /// composition id and scale, not by project: two projects whose compositions share an id
    /// share that history until the engine measures again (speed only, the picture is the same).
    pub fn with_gpu() -> Self {
        // None: not looked for yet. Some(None): looked for, and there is none.
        let mut gpu: Option<Option<Arc<dyn Accelerator>>> = None;
        let setup = move |session: &mut effectcraft_engine::Session| {
            let found: &Option<Arc<dyn Accelerator>> = gpu.get_or_insert_with(find_gpu);
            if let Some(accel) = found {
                session.accel = Some(Arc::clone(accel));
                session.accel_note = None;
            }
        };
        Self { cache: ProjectCache::with_setup(setup) }
    }
}

/// The GPU compositor, or `None` with the reason on standard error (once: the caller keeps the answer).
fn find_gpu() -> Option<Arc<dyn Accelerator>> {
    match effectcraft_gpu::Gpu::try_headless() {
        Ok(gpu) => {
            let accel: Arc<dyn Accelerator> = Arc::new(gpu);
            Some(accel)
        }
        Err(e) => {
            log::warn!("Craft Link: no usable GPU ({e}); compositions render on the CPU");
            None
        }
    }
}

/// Milliseconds, for a trace line.
fn ms(d: std::time::Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// The trace line of one frame answered: from the cache (`stages` None) or drawn.
fn trace_frame(frame: i64, f: &FrameData, transparent: bool, stages: Option<frame::Stages>, project_ms: f64, started: std::time::Instant) {
    let s = stages.unwrap_or_default();
    log_trace(&format!(
        "craft-link-trace frame {frame} {}x{} transparent={transparent} gpu={}: project {project_ms:.2} ms, render {:.2} ms, convert {:.2} ms, cache {}, host total {:.2} ms",
        f.width,
        f.height,
        s.gpu,
        ms(s.render),
        ms(s.convert),
        if stages.is_some() { "miss" } else { "hit" },
        ms(started.elapsed())
    ));
}

/// One trace line on standard error ([`frame::TRACE_ENV`]); a failed write is ignored.
fn log_trace(line: &str) {
    let _ = writeln!(std::io::stderr(), "{line}");
}

impl Default for EffectCraftHost {
    fn default() -> Self {
        Self::new()
    }
}

impl LinkHost for EffectCraftHost {
    fn app(&self) -> App {
        App::Effectcraft
    }

    fn version(&self) -> String {
        env!("CARGO_PKG_VERSION").to_string()
    }

    fn open(&mut self, project: &Path) -> Result<(Stamp, Vec<TargetInfo>), LinkError> {
        let loaded = self.cache.get(absolute(project)?)?;
        Ok((loaded.stamp, targets::targets(&loaded.session)))
    }

    fn frame(&mut self, project: &Path, target: &str, frame: i64, max_side: u32, transparent: bool) -> Result<FrameData, LinkError> {
        let started = std::time::Instant::now();
        let project = absolute(project)?;
        let loaded = self.cache.get(project)?;
        loaded.refresh_footage();
        let project_ms = ms(started.elapsed());
        // No frame cache here (lead, 02:50): FilmCraft keeps the frames it got (512 MiB), and a
        // comp's footage changes with saves this project's stamp does not see. What the session
        // itself keeps of footage is dropped by `refresh_footage`.
        let answer = frame::frame_timed(loaded, target, frame, max_side, transparent);
        match answer {
            Ok((f, stages)) => {
                if frame::tracing() {
                    trace_frame(frame, &f, transparent, Some(stages), project_ms, started);
                }
                Ok(f)
            }
            Err(e) => {
                if frame::tracing() {
                    log_trace(&format!("craft-link-trace frame {frame}: error after {:.2} ms: {e}", ms(started.elapsed())));
                }
                Err(e)
            }
        }
    }

    fn audio(&mut self, project: &Path, target: &str, start: i64, frames: u32, sample_rate: u32) -> Result<AudioData, LinkError> {
        let loaded = self.cache.get(absolute(project)?)?;
        loaded.refresh_footage();
        audio::audio(loaded, target, start, frames, sample_rate)
    }

    fn create(&mut self, project: &Path, spec: &CreateSpec) -> Result<(Stamp, Vec<TargetInfo>), LinkError> {
        create::create(absolute(project)?, spec)?;
        self.open(project)
    }

    fn close(&mut self, project: &Path) {
        self.cache.close(project);
    }
}

/// End the helpers this process started to show links (FilmCraft, for a linked sequence), at the
/// exit of the application: it does not wait for a request in progress, and no helper is started
/// afterwards. A helper that does not end in time is killed.
pub fn stop_link_helpers() {
    craft_link::client::shutdown_all();
}

/// Serve link requests on standard input and output until the client says `quit` or closes the
/// input. Nothing but answers goes to standard output; log lines go to standard error. An error
/// is a standard input or output that failed, never a request that failed (that is answered).
pub fn serve() -> std::io::Result<()> {
    // Warnings and errors to standard error (`RUST_LOG` overrides). A logger the binary already
    // installed is left alone.
    effectcraft_engine::logging::install_with("warn");
    let cpu_only = std::env::var_os(CPU_ONLY_ENV).is_some_and(|v| !v.is_empty());
    let mut host = if cpu_only { EffectCraftHost::new() } else { EffectCraftHost::with_gpu() };
    let served = craft_link::server::serve_stdio(&mut host);
    drop(host);
    // What this process started must not outlive it: the helpers of links inside the served
    // projects (a FilmCraft sequence in a composition), and external effect helpers.
    stop_link_helpers();
    effectcraft_host::stop_helpers();
    match served {
        // The client went away without `quit` (it was closed or it stopped this helper): the
        // ordinary end of a helper, with nobody left to read a message.
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        other => other,
    }
}

/// [`serve`] for a binary's `main`: a failure is one line on standard error and a failing exit code.
pub fn run() -> ExitCode {
    match serve() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "EffectCraft link-serve: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use craft_link::framing::{read_response, write_request};
    use craft_link::proto::PROTOCOL;
    use craft_link::{Op, Reply, Request};

    use super::*;

    /// A project path that names no file.
    fn missing_project() -> std::path::PathBuf {
        std::env::temp_dir().join("craft-link-host-no-such-folder").join("missing.ecproj")
    }

    #[test]
    fn a_missing_project_is_an_error_for_every_request() {
        let mut host = EffectCraftHost::new();
        let project = missing_project();
        assert!(host.open(&project).is_err());
        assert!(host.frame(&project, "1", 0, 0, false).is_err());
        assert!(host.audio(&project, "1", 0, 480, 48_000).is_err());
        assert!(host.open(Path::new("relative.ecproj")).is_err());
        // Closing what was never open is not a failure.
        host.close(&project);
        assert!(host.open(&project).is_err());
    }

    #[test]
    fn the_helper_says_who_it_is_and_goes_on_after_a_failed_request() {
        let mut input = Vec::new();
        write_request(&mut input, &Request { id: 1, op: Op::Hello }).unwrap();
        write_request(&mut input, &Request { id: 2, op: Op::Open { project: missing_project().to_string_lossy().into_owned() } }).unwrap();
        write_request(&mut input, &Request { id: 3, op: Op::Quit }).unwrap();

        let mut host = EffectCraftHost::new();
        let mut output = Vec::new();
        craft_link::server::serve(&mut host, Cursor::new(input), &mut output).unwrap();

        let mut answers = Cursor::new(output);
        let (hello, _) = read_response(&mut answers).unwrap();
        assert_eq!(hello.id, 1);
        match hello.reply {
            Reply::Hello { protocol, app, version } => {
                assert_eq!(protocol, PROTOCOL);
                assert_eq!(app, App::Effectcraft);
                assert!(!version.is_empty());
            }
            other => panic!("hello was answered with {other:?}"),
        }
        let (opened, payload) = read_response(&mut answers).unwrap();
        assert_eq!(opened.id, 2);
        assert!(matches!(opened.reply, Reply::Error { .. }), "a missing project was answered with {:?}", opened.reply);
        assert!(payload.is_empty());
        let (bye, _) = read_response(&mut answers).unwrap();
        assert_eq!(bye.id, 3);
        assert!(matches!(bye.reply, Reply::Bye));
    }
}
