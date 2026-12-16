//! The messages of the link, version [`PROTOCOL`].
//!
//! A request is one line of JSON. A response is one line of JSON, with `bytes` saying how many
//! bytes of payload follow it directly (pixels or samples). See [`crate::framing`].
//!
//! Frames are counted from 0 at the target's own frame rate. A target is a composition
//! (EffectCraft) or a sequence (FilmCraft), named by its id in the project file; a server also
//! accepts its name where no id matches.

use serde::{Deserialize, Serialize};

/// Protocol version, answered by `hello`. A client refuses a server with another version.
pub const PROTOCOL: u32 = 1;
/// Extension of a link file, without the dot.
pub const LINK_EXTENSION: &str = "craftlink";
/// The flag that makes an application binary run as a helper: `EffectCraft --link-serve`.
pub const SERVE_FLAG: &str = "--link-serve";
/// The subcommand that makes a command line tool run as a helper: `effectcraft-cli link-serve`.
pub const SERVE_SUBCOMMAND: &str = "link-serve";
/// The environment variable Edit Original sets when it starts the other application with a
/// project: the composition or sequence to show once that project is open (a link file's
/// `target`). An environment variable, not an option, so a build without Craft Link still opens
/// the project.
pub const OPEN_TARGET_ENV: &str = "CRAFT_LINK_OPEN_TARGET";

/// Which application a project belongs to (the one that serves it).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum App {
    Effectcraft,
    Filmcraft,
}

impl App {
    /// The other application: the client of this one's projects.
    pub fn other(self) -> Self {
        match self {
            Self::Effectcraft => Self::Filmcraft,
            Self::Filmcraft => Self::Effectcraft,
        }
    }

    /// Name shown to people.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Effectcraft => "EffectCraft",
            Self::Filmcraft => "FilmCraft",
        }
    }

    /// Extension of the application's project file, without the dot.
    pub fn project_extension(self) -> &'static str {
        match self {
            Self::Effectcraft => "ecproj",
            Self::Filmcraft => "fcproj",
        }
    }

    /// What a target is called in the application.
    pub fn target_noun(self) -> &'static str {
        match self {
            Self::Effectcraft => "composition",
            Self::Filmcraft => "sequence",
        }
    }
}

/// Size and modification time of a project file when it was read. Two different stamps mean the
/// file was saved in between: frames rendered from the older one are out of date.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stamp {
    pub size: u64,
    /// Nanoseconds since the Unix epoch.
    pub mtime_ns: u64,
}

/// A frame rate as a fraction: 25 = 25/1, 29.97 = 30000/1001.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Rate {
    pub num: u32,
    pub den: u32,
}

impl Rate {
    pub fn fps(self) -> f64 {
        if self.den == 0 { 0.0 } else { f64::from(self.num) / f64::from(self.den) }
    }
}

/// The audio of a target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioInfo {
    pub sample_rate: u32,
    pub channels: u16,
}

/// A composition or a sequence a project holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetInfo {
    /// The id in the project file, as text. Stable across saves and renames.
    pub id: String,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub frame_rate: Rate,
    /// Length in frames at `frame_rate`.
    pub frames: i64,
    /// Whether frames can carry transparency (asked for with `transparent`).
    pub has_alpha: bool,
    /// None when the target has no sound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<AudioInfo>,
}

/// How the colour of a frame's pixels relates to their alpha.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Alpha {
    /// Colour is not multiplied by alpha.
    Straight,
    /// Colour is multiplied by alpha.
    Premultiplied,
    /// Every pixel is opaque (alpha 255).
    Opaque,
}

/// One piece of footage of a new composition ([`Op::Create`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateLayer {
    /// Absolute path of the media file.
    pub path: String,
    pub name: String,
    /// Where the layer starts in the new composition, in the composition's frames.
    pub start_frame: i64,
    /// Where in the media the layer starts, in seconds of the media.
    pub source_in_seconds: f64,
    /// Length of the layer, in the composition's frames.
    pub duration_frames: i64,
    /// Stacking order: a higher track is in front (FilmCraft's V2 is above V1).
    pub track: i32,
    pub has_video: bool,
    pub has_audio: bool,
}

/// A new project with one composition made from footage: "Replace With EffectCraft Composition".
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateSpec {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub frame_rate: Rate,
    pub frames: i64,
    pub layers: Vec<CreateLayer>,
}

/// What a client asks for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Op {
    /// Who are you? Answered with [`Reply::Hello`].
    Hello,
    /// Read the project (again, if its file changed) and list its targets. `project` is an
    /// absolute path. Answered with [`Reply::Opened`].
    Open { project: String },
    /// One frame of a target as RGBA, 8 bits a channel, rows from the top. `max_side` 0 is full
    /// size, else the longest side is at most that many pixels. With `transparent` false the
    /// frame is drawn over the target's background and is opaque. A frame before 0 or past the
    /// end is the first or the last frame. Answered with [`Reply::Frame`] and the pixels.
    Frame {
        project: String,
        target: String,
        frame: i64,
        #[serde(default)]
        max_side: u32,
        #[serde(default)]
        transparent: bool,
    },
    /// `frames` audio frames of a target from sample index `start` at `sample_rate`, as 32-bit
    /// float, little endian, channels interleaved. Outside the target it is silence. Answered
    /// with [`Reply::Audio`] and the samples.
    Audio { project: String, target: String, start: i64, frames: u32, sample_rate: u32 },
    /// Write a new project file at `project` (which must not exist) holding one composition made
    /// from `spec`, then answer as `open` does. Only EffectCraft serves this.
    Create { project: String, spec: CreateSpec },
    /// Forget the project: free what was loaded for it. Answered with [`Reply::Closed`].
    Close { project: String },
    /// End the helper. Answered with [`Reply::Bye`]; the helper also ends when its input closes.
    Quit,
}

/// A request: `{"id":7,"op":"frame","project":"/a/b.ecproj","target":"12","frame":40}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Request {
    /// Chosen by the client; the response carries the same id.
    pub id: u64,
    #[serde(flatten)]
    pub op: Op,
}

/// What a server answers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Reply {
    Hello {
        protocol: u32,
        app: App,
        version: String,
    },
    Opened {
        stamp: Stamp,
        targets: Vec<TargetInfo>,
    },
    /// Payload: `width * height * 4` bytes.
    Frame {
        stamp: Stamp,
        width: u32,
        height: u32,
        alpha: Alpha,
    },
    /// Payload: `frames * channels * 4` bytes.
    Audio {
        stamp: Stamp,
        sample_rate: u32,
        channels: u16,
        frames: u32,
    },
    Closed,
    Bye,
    /// The request failed; the helper goes on. No payload.
    Error {
        message: String,
    },
}

/// A response: `{"id":7,"bytes":8294400,"kind":"frame","stamp":{...},"width":1920,...}` and then
/// `bytes` bytes of payload.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub id: u64,
    /// Length of the payload that follows the line. [`crate::framing::write_response`] sets it.
    #[serde(default)]
    pub bytes: u64,
    #[serde(flatten)]
    pub reply: Reply,
}

/// A frame as a host renders it and a client receives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameData {
    pub stamp: Stamp,
    pub width: u32,
    pub height: u32,
    pub alpha: Alpha,
    /// `width * height * 4` bytes, RGBA, rows from the top.
    pub rgba: Vec<u8>,
}

/// Audio as a host renders it and a client receives it.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioData {
    pub stamp: Stamp,
    pub sample_rate: u32,
    pub channels: u16,
    /// Number of audio frames: `samples.len() == frames * channels`.
    pub frames: u32,
    /// Interleaved.
    pub samples: Vec<f32>,
}
