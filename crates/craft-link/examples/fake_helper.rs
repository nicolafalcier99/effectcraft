//! A stand-in helper for tests of the link: it answers the protocol with made-up data, so a client
//! can be tested with neither application installed.
//!
//! Start it the way a real helper is started, `fake_helper --link-serve` (or `link-serve`). It
//! then serves any project path whose file exists:
//!
//! - one target, id `1`, named `Fake`: 64x36, 25 frames a second, 50 frames, stereo at 48000;
//! - frame `n` (held to 0..=49) is one solid colour, `[5n, 255 - 5n, n, 255]`; asked for with
//!   `transparent` the alpha is 128 and the frame is [`Alpha::Straight`];
//! - audio frame `i` of the target is `(i % 1000) / 1000` on the left and the same value negated
//!   on the right, silence outside the target;
//! - the stamp is the real one of the file at `project`, so a test changes the file and sees the
//!   stamp change;
//! - `create` writes the specification as JSON to the new file (which must not exist and must be
//!   named `.ecproj`), and a project file that holds one is served with that specification's
//!   name, size, rate and length.
//!
//! `CRAFT_LINK_FAKE_APP=filmcraft` makes it answer as FilmCraft (which does not serve `create`).

use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

use craft_link::error::LinkError;
use craft_link::linkfile;
use craft_link::proto::{Alpha, App, AudioData, AudioInfo, CreateSpec, FrameData, Rate, SERVE_FLAG, SERVE_SUBCOMMAND, Stamp, TargetInfo};
use craft_link::server::{self, LinkHost};

/// Environment variable that chooses the application the helper answers as.
const APP_VARIABLE: &str = "CRAFT_LINK_FAKE_APP";

const TARGET_ID: &str = "1";
const TARGET_NAME: &str = "Fake";
const WIDTH: u32 = 64;
const HEIGHT: u32 = 36;
const FRAME_RATE: Rate = Rate { num: 25, den: 1 };
const FRAMES: i64 = 50;
const SAMPLE_RATE: u32 = 48_000;
const CHANNELS: u16 = 2;

/// The largest side of a picture this helper makes, whatever a specification asks for.
const MAX_SIDE: u32 = 4096;
/// The most audio frames one request gets.
const MAX_AUDIO_FRAMES: u32 = 1 << 20;
/// A project file above this size is not read as a specification.
const MAX_SPEC_BYTES: u64 = 64 * 1024;
/// Length of the audio ramp, in audio frames.
const RAMP: i64 = 1000;

struct FakeHost {
    app: App,
}

impl FakeHost {
    /// The stamp of the project file, or the error a missing project is answered with. Only a
    /// regular file is a project: a folder is not one, and reading a pipe would never end.
    fn stamp(project: &Path) -> Result<Stamp, LinkError> {
        let missing = || LinkError::NotFound(format!("{} was not found", project.display()));
        if !project.is_file() {
            return Err(missing());
        }
        linkfile::stamp_of(project).ok_or_else(missing)
    }

    /// The one target of a project: `Fake`, or what the specification in the file says.
    fn target(project: &Path, stamp: Stamp) -> TargetInfo {
        let spec =
            if stamp.size <= MAX_SPEC_BYTES { std::fs::read(project).ok().and_then(|bytes| serde_json::from_slice::<CreateSpec>(&bytes).ok()) } else { None };
        let audio = Some(AudioInfo { sample_rate: SAMPLE_RATE, channels: CHANNELS });
        match spec {
            Some(spec) => TargetInfo {
                id: TARGET_ID.to_string(),
                name: spec.name,
                width: spec.width.clamp(1, MAX_SIDE),
                height: spec.height.clamp(1, MAX_SIDE),
                frame_rate: spec.frame_rate,
                frames: spec.frames.max(1),
                has_alpha: true,
                audio,
            },
            None => TargetInfo {
                id: TARGET_ID.to_string(),
                name: TARGET_NAME.to_string(),
                width: WIDTH,
                height: HEIGHT,
                frame_rate: FRAME_RATE,
                frames: FRAMES,
                has_alpha: true,
                audio,
            },
        }
    }

    /// The target a request names, by id or by name.
    fn find(&self, project: &Path, stamp: Stamp, target: &str) -> Result<TargetInfo, LinkError> {
        let info = Self::target(project, stamp);
        if target == info.id || target == info.name {
            Ok(info)
        } else {
            Err(LinkError::Remote(format!("{} has no {} \"{target}\"", project.display(), self.app.target_noun())))
        }
    }
}

/// The size of a picture whose longest side is at most `max_side` (0: as it is).
fn fit(width: u32, height: u32, max_side: u32) -> (u32, u32) {
    let longest = width.max(height);
    if max_side == 0 || longest <= max_side {
        return (width, height);
    }
    let scale = |side: u32| -> u32 {
        let scaled = (u64::from(side) * u64::from(max_side) + u64::from(longest) / 2) / u64::from(longest);
        u32::try_from(scaled).unwrap_or(max_side).max(1)
    };
    (scale(width), scale(height))
}

/// The colour of every pixel of frame `n`.
fn colour(n: i64, transparent: bool) -> [u8; 4] {
    let step = u8::try_from(n.rem_euclid(51)).unwrap_or(0);
    let alpha = if transparent { 128 } else { 255 };
    [step * 5, 255 - step * 5, step, alpha]
}

/// The left sample of audio frame `at` of the target.
fn ramp(at: i64) -> f32 {
    f32::from(u16::try_from(at.rem_euclid(RAMP)).unwrap_or(0)) / 1000.0
}

/// Length of a target in audio frames at `sample_rate`.
fn audio_length(info: &TargetInfo, sample_rate: u32) -> i64 {
    if info.frame_rate.num == 0 {
        return 0;
    }
    info.frames.saturating_mul(i64::from(info.frame_rate.den)).saturating_mul(i64::from(sample_rate)) / i64::from(info.frame_rate.num)
}

impl LinkHost for FakeHost {
    fn app(&self) -> App {
        self.app
    }

    fn version(&self) -> String {
        "0.0.0-fake".to_string()
    }

    fn open(&mut self, project: &Path) -> Result<(Stamp, Vec<TargetInfo>), LinkError> {
        let stamp = Self::stamp(project)?;
        Ok((stamp, vec![Self::target(project, stamp)]))
    }

    fn frame(&mut self, project: &Path, target: &str, frame: i64, max_side: u32, transparent: bool) -> Result<FrameData, LinkError> {
        let stamp = Self::stamp(project)?;
        let info = self.find(project, stamp, target)?;
        let (width, height) = fit(info.width, info.height, max_side);
        let pixel = colour(frame.clamp(0, info.frames - 1), transparent);
        let pixels = usize::try_from(u64::from(width) * u64::from(height)).map_err(|_| LinkError::Remote("the frame is too large".to_string()))?;
        let rgba = pixel.repeat(pixels);
        let alpha = if transparent { Alpha::Straight } else { Alpha::Opaque };
        Ok(FrameData { stamp, width, height, alpha, rgba })
    }

    fn audio(&mut self, project: &Path, target: &str, start: i64, frames: u32, sample_rate: u32) -> Result<AudioData, LinkError> {
        let stamp = Self::stamp(project)?;
        let info = self.find(project, stamp, target)?;
        if sample_rate == 0 {
            return Err(LinkError::Remote("the sample rate cannot be 0".to_string()));
        }
        if frames > MAX_AUDIO_FRAMES {
            return Err(LinkError::Remote(format!("{frames} audio frames in one request are too many")));
        }
        let length = audio_length(&info, sample_rate);
        let mut samples = Vec::new();
        for i in 0..i64::from(frames) {
            let at = start.saturating_add(i);
            let left = if (0..length).contains(&at) { ramp(at) } else { 0.0 };
            samples.push(left);
            samples.push(-left);
        }
        Ok(AudioData { stamp, sample_rate, channels: CHANNELS, frames, samples })
    }

    fn create(&mut self, project: &Path, spec: &CreateSpec) -> Result<(Stamp, Vec<TargetInfo>), LinkError> {
        if self.app != App::Effectcraft {
            return Err(LinkError::Remote(format!("{} cannot create a project over a link", self.app.display_name())));
        }
        // As the real application: a new project has the application's own extension.
        let extension = self.app.project_extension();
        let named_as_a_project = project.extension().is_some_and(|x| x.eq_ignore_ascii_case(extension));
        if !named_as_a_project {
            return Err(LinkError::Remote(format!("{} cannot be made: the file name must end in .{extension}", project.display())));
        }
        let sides = 1..=MAX_SIDE;
        if !sides.contains(&spec.width) || !sides.contains(&spec.height) || spec.frame_rate.num == 0 || spec.frame_rate.den == 0 || spec.frames < 1 {
            return Err(LinkError::Remote(format!("\"{}\" cannot be made: its size, frame rate or length is not usable", spec.name)));
        }
        // JSON has no word for such a number: the file written below would not read back as a
        // specification, and the answer would be `Fake` instead of what was asked for.
        if spec.layers.iter().any(|layer| !layer.source_in_seconds.is_finite()) {
            return Err(LinkError::Remote(format!("\"{}\" cannot be made: a layer starts at a time that is not a number", spec.name)));
        }
        let json = serde_json::to_vec_pretty(spec)?;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(project)
            .map_err(|e| LinkError::Remote(format!("{} could not be made: {e}", project.display())))?;
        file.write_all(&json)?;
        file.flush()?;
        drop(file);
        self.open(project)
    }

    fn close(&mut self, _project: &Path) {}
}

fn main() -> ExitCode {
    let asked_to_serve = std::env::args_os().skip(1).any(|arg| arg == SERVE_FLAG || arg == SERVE_SUBCOMMAND);
    if !asked_to_serve {
        eprintln!("fake_helper: start it with {SERVE_FLAG} (or {SERVE_SUBCOMMAND}); it then answers the link protocol on its standard output");
        return ExitCode::from(2);
    }
    let app = match std::env::var(APP_VARIABLE) {
        Ok(value) if value.eq_ignore_ascii_case("filmcraft") => App::Filmcraft,
        _ => App::Effectcraft,
    };
    let mut host = FakeHost { app };
    match server::serve_stdio(&mut host) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("fake_helper: {e}");
            ExitCode::FAILURE
        }
    }
}
