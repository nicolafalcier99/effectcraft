//! The loop a helper runs: read a request, ask the host, write the answer.
//!
//! Each application implements [`LinkHost`] over its own projects and renderer. Its binary, when
//! started with [`crate::proto::SERVE_FLAG`] (or [`crate::proto::SERVE_SUBCOMMAND`]), calls
//! [`serve_stdio`] and does nothing else: no window, and nothing but answers on standard output.

use std::io::{self, BufRead, BufWriter, Write};
use std::path::Path;

use crate::error::LinkError;
use crate::framing;
use crate::proto::{App, AudioData, CreateSpec, FrameData, Op, PROTOCOL, Reply, Response, Stamp, TargetInfo};

/// What an application does for the other one. One host serves any number of projects, each named
/// by the absolute path of its file; [`serve`] never passes a relative path.
///
/// A host checks the project file's stamp before every `frame` and `audio` and reads the file again
/// when it changed, so a save in the real application shows without the client asking for `open`.
pub trait LinkHost {
    /// The application whose projects this host serves.
    fn app(&self) -> App;

    /// The application's version, answered by `hello`.
    fn version(&self) -> String;

    /// Reads the project (again, if its file changed) and lists its targets.
    fn open(&mut self, project: &Path) -> Result<(Stamp, Vec<TargetInfo>), LinkError>;

    /// One frame of a target, see [`Op::Frame`]. `rgba` must hold `width * height * 4` bytes.
    fn frame(&mut self, project: &Path, target: &str, frame: i64, max_side: u32, transparent: bool) -> Result<FrameData, LinkError>;

    /// Audio of a target, see [`Op::Audio`]. `samples` must hold `frames * channels` values, and
    /// the answer may hold fewer frames than were asked for (its `frames` says how many), never
    /// more. [`serve`] asks for at most [`MAX_AUDIO_FRAMES`] frames, at a sample rate from
    /// [`MIN_SAMPLE_RATE`] to [`MAX_SAMPLE_RATE`].
    fn audio(&mut self, project: &Path, target: &str, start: i64, frames: u32, sample_rate: u32) -> Result<AudioData, LinkError>;

    /// Writes a new project holding one composition made from `spec`, see [`Op::Create`]. Only
    /// EffectCraft does this; the default refuses.
    fn create(&mut self, _project: &Path, _spec: &CreateSpec) -> Result<(Stamp, Vec<TargetInfo>), LinkError> {
        Err(LinkError::Remote(format!("{} cannot create a project over a link", self.app().display_name())))
    }

    /// Forgets the project and frees what was loaded for it. A project that is not open is not an
    /// error.
    fn close(&mut self, project: &Path);
}

/// Answers requests from `input` on `output` until [`Op::Quit`] or the end of the input.
///
/// A request the host fails is answered with [`Reply::Error`] under the request's id, and a line
/// that is not a request with [`Reply::Error`] under id 0; the loop goes on after both. An error
/// is returned only when reading or writing itself fails: the client is gone, or its input ended
/// in the middle of a line.
pub fn serve(host: &mut dyn LinkHost, mut input: impl BufRead, mut output: impl Write) -> io::Result<()> {
    loop {
        let request = match framing::read_request(&mut input) {
            Ok(Some(request)) => request,
            Ok(None) => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                send(&mut output, 0, Reply::Error { message: format!("not a Craft Link request: {e}") }, &[])?;
                continue;
            }
            Err(e) => return Err(e),
        };
        let quit = matches!(request.op, Op::Quit);
        let (reply, payload) = match answer(host, &request.op) {
            Ok(answered) => answered,
            Err(e) => (Reply::Error { message: e.to_string() }, Vec::new()),
        };
        send(&mut output, request.id, reply, &payload)?;
        if quit {
            return Ok(());
        }
    }
}

/// [`serve`] over the process's standard input and output, both locked for the whole run. While
/// it runs nothing else may print to standard output: logs go to standard error.
pub fn serve_stdio(host: &mut dyn LinkHost) -> io::Result<()> {
    let input = io::stdin().lock();
    let output = BufWriter::new(io::stdout().lock());
    serve(host, input, output)
}

/// Writes one answer. An answer the protocol cannot carry (a line over [`framing::MAX_HEADER`], such
/// as a project with a great many targets) is refused by [`framing::write_response`] before a byte
/// of it is written; an error goes out in its place, so the client is not left waiting.
fn send(output: &mut impl Write, id: u64, reply: Reply, payload: &[u8]) -> io::Result<()> {
    match framing::write_response(&mut *output, &Response { id, bytes: 0, reply }, payload) {
        Err(e) if e.kind() == io::ErrorKind::InvalidInput => {
            let reply = Reply::Error { message: format!("Craft Link cannot send the answer: {e}") };
            framing::write_response(&mut *output, &Response { id, bytes: 0, reply }, &[])
        }
        sent => sent,
    }
}

/// The reply to one request and the payload that follows it.
type Answer = (Reply, Vec<u8>);

fn answer(host: &mut dyn LinkHost, op: &Op) -> Result<Answer, LinkError> {
    match op {
        Op::Hello => Ok((Reply::Hello { protocol: PROTOCOL, app: host.app(), version: host.version() }, Vec::new())),
        Op::Open { project } => {
            let (stamp, targets) = host.open(absolute(project)?)?;
            Ok((Reply::Opened { stamp, targets }, Vec::new()))
        }
        Op::Frame { project, target, frame, max_side, transparent } => frame_answer(host.frame(absolute(project)?, target, *frame, *max_side, *transparent)?),
        Op::Audio { project, target, start, frames, sample_rate } => {
            let project = absolute(project)?;
            check_audio_request(*frames, *sample_rate)?;
            audio_answer(host.audio(project, target, *start, *frames, *sample_rate)?)
        }
        Op::Create { project, spec } => {
            let (stamp, targets) = host.create(absolute(project)?, spec)?;
            Ok((Reply::Opened { stamp, targets }, Vec::new()))
        }
        Op::Close { project } => {
            host.close(absolute(project)?);
            Ok((Reply::Closed, Vec::new()))
        }
        Op::Quit => Ok((Reply::Bye, Vec::new())),
    }
}

/// A project is named by an absolute path: the helper's working folder means nothing to the client.
fn absolute(project: &str) -> Result<&Path, LinkError> {
    let path = Path::new(project);
    if !path.is_absolute() {
        return Err(LinkError::Remote(format!("Craft Link needs the full path of the project, not \"{project}\"")));
    }
    Ok(path)
}

/// Refuses a payload the client would refuse to read.
fn check_size(what: &str, bytes: u64) -> Result<(), LinkError> {
    if bytes > framing::MAX_PAYLOAD {
        return Err(LinkError::Remote(format!("the {what} is too large for Craft Link ({bytes} bytes)")));
    }
    Ok(())
}

/// The most audio frames one request may ask for (about 22 s at 48 kHz). A client asks for a longer
/// run in pieces; a host may answer a request with fewer frames than it asks for, never more.
pub const MAX_AUDIO_FRAMES: u32 = 1 << 20;
/// The lowest sample rate a request may ask for.
pub const MIN_SAMPLE_RATE: u32 = 8_000;
/// The highest sample rate a request may ask for.
pub const MAX_SAMPLE_RATE: u32 = 384_000;

/// Refuses, before the host allocates anything, more audio than one request may ask for (`frames`
/// comes from the client and could be four thousand million) and a sample rate outside
/// [`MIN_SAMPLE_RATE`] to [`MAX_SAMPLE_RATE`] (0 would be a division by zero in a mixer).
fn check_audio_request(frames: u32, sample_rate: u32) -> Result<(), LinkError> {
    if !(MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE).contains(&sample_rate) {
        let message = format!("Craft Link was asked for audio at {sample_rate} Hz (it carries {MIN_SAMPLE_RATE} to {MAX_SAMPLE_RATE} Hz)");
        return Err(LinkError::Remote(message));
    }
    if frames > MAX_AUDIO_FRAMES {
        let message = format!("Craft Link was asked for {frames} audio frames in one request (it carries at most {MAX_AUDIO_FRAMES})");
        return Err(LinkError::Remote(message));
    }
    Ok(())
}

fn byte_count(len: usize) -> u64 {
    u64::try_from(len).unwrap_or(u64::MAX)
}

fn frame_answer(frame: FrameData) -> Result<Answer, LinkError> {
    let FrameData { stamp, width, height, alpha, rgba } = frame;
    let have = byte_count(rgba.len());
    let want = u64::from(width).checked_mul(u64::from(height)).and_then(|pixels| pixels.checked_mul(4));
    if want != Some(have) {
        return Err(LinkError::Remote(format!("the renderer gave {have} bytes for a frame of {width} x {height}")));
    }
    check_size("frame", have)?;
    Ok((Reply::Frame { stamp, width, height, alpha }, rgba))
}

fn audio_answer(audio: AudioData) -> Result<Answer, LinkError> {
    let AudioData { stamp, sample_rate, channels, frames, samples } = audio;
    let have = byte_count(samples.len());
    let want = u64::from(frames) * u64::from(channels);
    if want != have {
        return Err(LinkError::Remote(format!("the mixer gave {have} samples for {frames} frames of {channels} channels")));
    }
    check_size("audio", have.saturating_mul(4))?;
    let mut bytes = Vec::with_capacity(samples.len().saturating_mul(4));
    for sample in &samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    Ok((Reply::Audio { stamp, sample_rate, channels, frames }, bytes))
}

#[cfg(test)]
mod tests {
    use std::io::{self, Cursor, Write};
    use std::path::Path;

    use super::{LinkHost, MAX_AUDIO_FRAMES, MAX_SAMPLE_RATE, MIN_SAMPLE_RATE, serve};
    use crate::error::LinkError;
    use crate::framing;
    use crate::proto::{Alpha, App, AudioData, CreateSpec, FrameData, Op, PROTOCOL, Rate, Reply, Request, Response, Stamp, TargetInfo};

    const STAMP: Stamp = Stamp { size: 321, mtime_ns: 654 };

    /// Serves one composition. A project whose file name starts with `missing` cannot be opened,
    /// one that starts with `wordy` fails with a message longer than a line may be, and the target
    /// `short` renders a frame with too few bytes.
    #[derive(Default)]
    struct FakeHost {
        calls: Vec<String>,
    }

    impl FakeHost {
        fn target() -> TargetInfo {
            TargetInfo {
                id: "12".to_owned(),
                name: "Intro".to_owned(),
                width: 2,
                height: 1,
                frame_rate: Rate { num: 25, den: 1 },
                frames: 50,
                has_alpha: true,
                audio: None,
            }
        }

        fn pixels() -> Vec<u8> {
            vec![10, 20, 30, 255, 10, 13, 10, 0]
        }

        fn samples(frames: u32) -> Vec<f32> {
            (0..frames * 2).map(|index| f64::from(index) as f32 * 0.25 - 1.0).collect()
        }
    }

    impl LinkHost for FakeHost {
        fn app(&self) -> App {
            App::Filmcraft
        }

        fn version(&self) -> String {
            "9.8.7".to_owned()
        }

        fn open(&mut self, project: &Path) -> Result<(Stamp, Vec<TargetInfo>), LinkError> {
            self.calls.push(format!("open {}", project.display()));
            let name = project.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            if name.starts_with("missing") {
                return Err(LinkError::NotFound("the project file is not there".to_owned()));
            }
            if name.starts_with("wordy") {
                return Err(LinkError::Remote("x".repeat(framing::MAX_HEADER + 1)));
            }
            Ok((STAMP, vec![Self::target()]))
        }

        fn frame(&mut self, project: &Path, target: &str, frame: i64, max_side: u32, transparent: bool) -> Result<FrameData, LinkError> {
            self.calls.push(format!("frame {} {target} {frame} {max_side} {transparent}", project.display()));
            let mut rgba = Self::pixels();
            if target == "short" {
                rgba.truncate(3);
            }
            Ok(FrameData { stamp: STAMP, width: 2, height: 1, alpha: Alpha::Straight, rgba })
        }

        fn audio(&mut self, project: &Path, target: &str, start: i64, frames: u32, sample_rate: u32) -> Result<AudioData, LinkError> {
            self.calls.push(format!("audio {} {target} {start} {frames} {sample_rate}", project.display()));
            Ok(AudioData { stamp: STAMP, sample_rate, channels: 2, frames, samples: Self::samples(frames) })
        }

        fn close(&mut self, project: &Path) {
            self.calls.push(format!("close {}", project.display()));
        }
    }

    /// A writer whose other end is gone.
    struct Gone;

    impl Write for Gone {
        fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "gone"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "gone"))
        }
    }

    /// An absolute path on the platform the tests run on.
    fn project(file: &str) -> String {
        if cfg!(windows) { format!("C:\\craft link\\{file}") } else { format!("/craft link/{file}") }
    }

    /// The requests as a client writes them, with ids 1, 2, 3...
    fn requests(ops: Vec<Op>) -> Vec<u8> {
        let mut bytes: Vec<u8> = Vec::new();
        let mut id: u64 = 0;
        for op in ops {
            id += 1;
            framing::write_request(&mut bytes, &Request { id, op }).unwrap();
        }
        bytes
    }

    /// Runs the loop over `input` and reads back everything it answered.
    fn run(host: &mut FakeHost, input: Vec<u8>) -> Vec<(Response, Vec<u8>)> {
        let mut output: Vec<u8> = Vec::new();
        serve(host, Cursor::new(input), &mut output).unwrap();
        let end = output.len() as u64;
        let mut reader = Cursor::new(output);
        let mut answers = Vec::new();
        while reader.position() < end {
            answers.push(framing::read_response(&mut reader).unwrap());
        }
        answers
    }

    fn is_error(reply: &Reply) -> bool {
        matches!(reply, Reply::Error { .. })
    }

    #[test]
    fn hello_names_the_host_and_the_protocol() {
        let mut host = FakeHost::default();
        let answers = run(&mut host, requests(vec![Op::Hello]));
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0].0.id, 1);
        assert_eq!(answers[0].0.reply, Reply::Hello { protocol: PROTOCOL, app: host.app(), version: host.version() });
        assert!(answers[0].1.is_empty());
    }

    #[test]
    fn open_lists_the_targets_and_close_forgets() {
        let mut host = FakeHost::default();
        let path = project("a.ecproj");
        let answers = run(&mut host, requests(vec![Op::Open { project: path.clone() }, Op::Close { project: path.clone() }]));
        assert_eq!(answers[0].0.reply, Reply::Opened { stamp: STAMP, targets: vec![FakeHost::target()] });
        assert_eq!(answers[1].0.reply, Reply::Closed);
        assert_eq!(host.calls, vec![format!("open {path}"), format!("close {path}")]);
    }

    #[test]
    fn a_frame_is_followed_by_its_pixels() {
        let mut host = FakeHost::default();
        let path = project("a.ecproj");
        let op = Op::Frame { project: path.clone(), target: "12".to_owned(), frame: 40, max_side: 960, transparent: true };
        let answers = run(&mut host, requests(vec![op]));
        assert_eq!(answers[0].0.reply, Reply::Frame { stamp: STAMP, width: 2, height: 1, alpha: Alpha::Straight });
        assert_eq!(answers[0].1, FakeHost::pixels());
        assert_eq!(host.calls, vec![format!("frame {path} 12 40 960 true")]);
    }

    #[test]
    fn audio_is_followed_by_its_samples_as_little_endian_floats() {
        let mut host = FakeHost::default();
        let path = project("a.ecproj");
        let op = Op::Audio { project: path.clone(), target: "12".to_owned(), start: -5, frames: 3, sample_rate: 48_000 };
        let answers = run(&mut host, requests(vec![op]));
        assert_eq!(answers[0].0.reply, Reply::Audio { stamp: STAMP, sample_rate: 48_000, channels: 2, frames: 3 });
        let heard: Vec<f32> = answers[0].1.as_chunks::<4>().0.iter().map(|four| f32::from_le_bytes(*four)).collect();
        assert_eq!(heard, FakeHost::samples(3));
        assert_eq!(answers[0].1.len(), heard.len() * 4);
        assert_eq!(host.calls, vec![format!("audio {path} 12 -5 3 48000")]);
    }

    #[test]
    fn a_host_error_is_answered_under_the_same_id_and_the_loop_goes_on() {
        let mut host = FakeHost::default();
        let answers = run(&mut host, requests(vec![Op::Open { project: project("missing.ecproj") }, Op::Open { project: project("a.ecproj") }]));
        assert_eq!(answers.len(), 2);
        assert_eq!(answers[0].0.id, 1);
        let Reply::Error { message } = &answers[0].0.reply else { panic!("expected an error, got {:?}", answers[0].0.reply) };
        assert!(message.contains("the project file is not there"), "{message}");
        assert!(answers[0].1.is_empty());
        assert_eq!(answers[1].0.id, 2);
        assert!(matches!(answers[1].0.reply, Reply::Opened { .. }));
    }

    #[test]
    fn an_answer_too_long_for_a_line_becomes_an_error_under_the_same_id() {
        let mut host = FakeHost::default();
        let answers = run(&mut host, requests(vec![Op::Open { project: project("wordy.ecproj") }, Op::Hello]));
        assert_eq!(answers.len(), 2);
        assert_eq!(answers[0].0.id, 1);
        let Reply::Error { message } = &answers[0].0.reply else { panic!("expected an error, got {:?}", answers[0].0.reply) };
        assert!(message.len() < framing::MAX_HEADER, "{} bytes", message.len());
        assert!(matches!(answers[1].0.reply, Reply::Hello { .. }));
    }

    #[test]
    fn a_line_that_is_not_a_request_is_answered_under_id_0_and_the_loop_goes_on() {
        let mut host = FakeHost::default();
        let mut input = b"this is not a request\n".to_vec();
        input.extend(requests(vec![Op::Hello]));
        let answers = run(&mut host, input);
        assert_eq!(answers.len(), 2);
        assert_eq!(answers[0].0.id, 0);
        assert!(is_error(&answers[0].0.reply));
        assert_eq!(answers[1].0.id, 1);
        assert!(matches!(answers[1].0.reply, Reply::Hello { .. }));
    }

    #[test]
    fn quit_says_bye_and_reads_no_further() {
        let mut host = FakeHost::default();
        let answers = run(&mut host, requests(vec![Op::Hello, Op::Quit, Op::Open { project: project("a.ecproj") }]));
        assert_eq!(answers.len(), 2);
        assert_eq!(answers[1].0.id, 2);
        assert_eq!(answers[1].0.reply, Reply::Bye);
        assert!(host.calls.is_empty());
    }

    #[test]
    fn the_end_of_the_input_ends_the_loop_quietly() {
        let mut host = FakeHost::default();
        assert!(run(&mut host, Vec::new()).is_empty());
    }

    #[test]
    fn a_relative_project_path_is_refused_before_the_host_sees_it() {
        let mut host = FakeHost::default();
        let relative = "Graphics/a.ecproj".to_owned();
        let spec = CreateSpec { name: "New".to_owned(), width: 2, height: 1, frame_rate: Rate { num: 25, den: 1 }, frames: 50, layers: Vec::new() };
        let ops = vec![
            Op::Open { project: relative.clone() },
            Op::Frame { project: relative.clone(), target: "12".to_owned(), frame: 0, max_side: 0, transparent: false },
            Op::Audio { project: relative.clone(), target: "12".to_owned(), start: 0, frames: 1, sample_rate: 48_000 },
            Op::Create { project: relative.clone(), spec },
            Op::Close { project: relative },
            Op::Open { project: String::new() },
        ];
        let asked = ops.len();
        let answers = run(&mut host, requests(ops));
        assert_eq!(answers.len(), asked);
        assert!(answers.iter().all(|(response, payload)| is_error(&response.reply) && payload.is_empty()));
        assert!(host.calls.is_empty());
    }

    #[test]
    fn a_host_without_create_says_so() {
        let mut host = FakeHost::default();
        let spec = CreateSpec { name: "New".to_owned(), width: 2, height: 1, frame_rate: Rate { num: 25, den: 1 }, frames: 50, layers: Vec::new() };
        let answers = run(&mut host, requests(vec![Op::Create { project: project("new.ecproj"), spec }]));
        let Reply::Error { message } = &answers[0].0.reply else { panic!("expected an error, got {:?}", answers[0].0.reply) };
        assert!(message.contains(host.app().display_name()), "{message}");
    }

    #[test]
    fn a_frame_with_the_wrong_number_of_bytes_is_an_error_not_a_picture() {
        let mut host = FakeHost::default();
        let short = Op::Frame { project: project("a.ecproj"), target: "short".to_owned(), frame: 0, max_side: 0, transparent: false };
        let answers = run(&mut host, requests(vec![short, Op::Hello]));
        assert!(is_error(&answers[0].0.reply));
        assert!(answers[0].1.is_empty());
        assert!(matches!(answers[1].0.reply, Reply::Hello { .. }));
    }

    #[test]
    fn audio_no_answer_could_carry_is_refused_before_the_host_sees_it() {
        let mut host = FakeHost::default();
        let audio = |frames: u32, sample_rate: u32| Op::Audio { project: project("a.ecproj"), target: "12".to_owned(), start: 0, frames, sample_rate };
        let too_much = vec![audio(u32::MAX, 48_000), audio(MAX_AUDIO_FRAMES + 1, 48_000)];
        let no_such_rate = vec![audio(1, 0), audio(1, MIN_SAMPLE_RATE - 1), audio(1, MAX_SAMPLE_RATE + 1)];
        let asked = too_much.len() + no_such_rate.len();
        let mut answers = run(&mut host, requests(too_much));
        answers.extend(run(&mut host, requests(no_such_rate)));
        assert_eq!(answers.len(), asked);
        assert!(answers.iter().all(|(response, payload)| is_error(&response.reply) && payload.is_empty()));
        assert!(host.calls.is_empty());

        // The most a request may ask for, and both ends of the rates, are the host's to answer.
        let answers = run(&mut host, requests(vec![audio(MAX_AUDIO_FRAMES, MIN_SAMPLE_RATE), audio(1, MAX_SAMPLE_RATE)]));
        assert!(answers.iter().all(|(response, _)| !is_error(&response.reply)));
        assert_eq!(host.calls.len(), 2);
    }

    #[test]
    fn a_client_that_is_gone_ends_the_loop_with_its_error() {
        let mut host = FakeHost::default();
        let input = requests(vec![Op::Hello, Op::Open { project: project("a.ecproj") }]);
        let ended = serve(&mut host, Cursor::new(input), Gone);
        assert!(ended.is_err());
        assert!(host.calls.is_empty());
    }
}
