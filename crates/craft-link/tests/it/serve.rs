//! The server loop over byte buffers, with a host made up here: what a helper answers to each
//! request, that a failed request does not end it, and when it does end.

use std::path::Path;

use craft_link::error::LinkError;
use craft_link::framing::{read_response, write_request};
use craft_link::proto::{Alpha, App, AudioData, AudioInfo, CreateSpec, FrameData, Op, PROTOCOL, Rate, Reply, Request, Response, Stamp, TargetInfo};
use craft_link::server::{LinkHost, serve};

/// An absolute path on the platform the tests run on: the loop refuses a relative one before
/// the host sees it.
const PROJECT: &str = if cfg!(windows) { "C:\\projects\\intro.ecproj" } else { "/projects/intro.ecproj" };
const VERSION: &str = "9.8.7-test";
const STAMP: Stamp = Stamp { size: 1234, mtime_ns: 1_700_000_000_123_456_789 };
/// The only target the host has; any other is an error.
const TARGET: &str = "12";
const WIDTH: u32 = 4;
const HEIGHT: u32 = 2;
const CHANNELS: u16 = 2;

/// A host that answers from constants and writes down every call the loop makes.
#[derive(Default)]
struct TestHost {
    calls: Vec<String>,
}

fn target() -> TargetInfo {
    TargetInfo {
        id: TARGET.to_string(),
        name: "Intro".to_string(),
        width: WIDTH,
        height: HEIGHT,
        frame_rate: Rate { num: 30000, den: 1001 },
        frames: 90,
        has_alpha: true,
        audio: Some(AudioInfo { sample_rate: 48_000, channels: CHANNELS }),
    }
}

/// The pixels the host makes for a frame: every byte differs, and the frame number is in them.
fn pixels(frame: i64) -> Vec<u8> {
    let first = u8::try_from(frame.rem_euclid(200)).unwrap_or(0);
    let count = u8::try_from(WIDTH * HEIGHT * 4).unwrap_or(0);
    (0..count).map(|i| first.wrapping_add(i)).collect()
}

/// The samples the host makes: a ramp that starts at the sample index asked for, with a value no
/// text form would keep exactly.
fn samples(start: i64, frames: u32) -> Vec<f32> {
    let mut all = Vec::new();
    for i in 0..frames {
        let at = start as f32 + i as f32;
        all.push(at / 3.0);
        all.push(-at / 3.0);
    }
    all
}

fn no_target(target: &str) -> LinkError {
    LinkError::Remote(format!("the project has no composition \"{target}\""))
}

impl LinkHost for TestHost {
    fn app(&self) -> App {
        App::Effectcraft
    }

    fn version(&self) -> String {
        VERSION.to_string()
    }

    fn open(&mut self, project: &Path) -> Result<(Stamp, Vec<TargetInfo>), LinkError> {
        self.calls.push(format!("open {}", project.display()));
        Ok((STAMP, vec![target()]))
    }

    fn frame(&mut self, project: &Path, target: &str, frame: i64, max_side: u32, transparent: bool) -> Result<FrameData, LinkError> {
        self.calls.push(format!("frame {} {target} {frame} {max_side} {transparent}", project.display()));
        if target != TARGET {
            return Err(no_target(target));
        }
        let alpha = if transparent { Alpha::Straight } else { Alpha::Opaque };
        Ok(FrameData { stamp: STAMP, width: WIDTH, height: HEIGHT, alpha, rgba: pixels(frame) })
    }

    fn audio(&mut self, project: &Path, target: &str, start: i64, frames: u32, sample_rate: u32) -> Result<AudioData, LinkError> {
        self.calls.push(format!("audio {} {target} {start} {frames} {sample_rate}", project.display()));
        if target != TARGET {
            return Err(no_target(target));
        }
        Ok(AudioData { stamp: STAMP, sample_rate, channels: CHANNELS, frames, samples: samples(start, frames) })
    }

    // `create` is left to the trait: this host is one that cannot make a project.

    fn close(&mut self, project: &Path) {
        self.calls.push(format!("close {}", project.display()));
    }
}

/// The bytes a client would send for these requests.
fn input(requests: &[Request]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for request in requests {
        write_request(&mut bytes, request).expect("a request is written to a buffer");
    }
    bytes
}

fn request(id: u64, op: Op) -> Request {
    Request { id, op }
}

fn frame_op(target: &str, frame: i64, max_side: u32, transparent: bool) -> Op {
    Op::Frame { project: PROJECT.to_string(), target: target.to_string(), frame, max_side, transparent }
}

/// Everything the loop wrote, read back as a client reads it. The loop may write nothing else,
/// so bytes that are not a whole response fail here.
fn responses(output: &[u8]) -> Vec<(Response, Vec<u8>)> {
    let mut rest = output;
    let mut all = Vec::new();
    while !rest.is_empty() {
        all.push(read_response(&mut rest).expect("the output holds whole responses and nothing else"));
    }
    all
}

/// Runs the loop over `input` until it ends by itself and returns what it answered.
fn run(host: &mut TestHost, input: &[u8]) -> Vec<(Response, Vec<u8>)> {
    let mut output = Vec::new();
    serve(host, input, &mut output).expect("the loop ends without an error");
    responses(&output)
}

/// The message of an error reply; fails on any other reply.
fn error_message(response: &Response) -> &str {
    match &response.reply {
        Reply::Error { message } => message.as_str(),
        other => panic!("expected an error reply, got {other:?}"),
    }
}

fn hello_reply() -> Reply {
    Reply::Hello { protocol: PROTOCOL, app: App::Effectcraft, version: VERSION.to_string() }
}

#[test]
fn hello_names_the_protocol_the_application_and_its_version() {
    let mut host = TestHost::default();
    let answers = run(&mut host, &input(&[request(7, Op::Hello)]));

    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].0, Response { id: 7, bytes: 0, reply: hello_reply() });
    assert!(answers[0].1.is_empty(), "hello has no payload");
    assert!(host.calls.is_empty(), "hello is answered without asking the host for a project");
}

#[test]
fn open_lists_the_targets_with_the_stamp() {
    let mut host = TestHost::default();
    let answers = run(&mut host, &input(&[request(2, Op::Open { project: PROJECT.to_string() })]));

    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].0, Response { id: 2, bytes: 0, reply: Reply::Opened { stamp: STAMP, targets: vec![target()] } });
    assert!(answers[0].1.is_empty());
    assert_eq!(host.calls, [format!("open {PROJECT}")]);
}

#[test]
fn frame_sends_the_pixels_after_its_line() {
    let mut host = TestHost::default();
    let answers = run(&mut host, &input(&[request(3, frame_op(TARGET, 40, 16, true)), request(4, frame_op(TARGET, 89, 0, false))]));

    assert_eq!(answers.len(), 2);
    let size = u64::from(WIDTH * HEIGHT * 4);
    assert_eq!(answers[0].0, Response { id: 3, bytes: size, reply: Reply::Frame { stamp: STAMP, width: WIDTH, height: HEIGHT, alpha: Alpha::Straight } });
    assert_eq!(answers[0].1, pixels(40));
    assert_eq!(answers[1].0, Response { id: 4, bytes: size, reply: Reply::Frame { stamp: STAMP, width: WIDTH, height: HEIGHT, alpha: Alpha::Opaque } });
    assert_eq!(answers[1].1, pixels(89));
    // Every part of the request reaches the host as it was sent.
    assert_eq!(host.calls, [format!("frame {PROJECT} {TARGET} 40 16 true"), format!("frame {PROJECT} {TARGET} 89 0 false")]);
}

#[test]
fn audio_sends_the_samples_as_little_endian_floats() {
    let mut host = TestHost::default();
    let op = Op::Audio { project: PROJECT.to_string(), target: TARGET.to_string(), start: 100, frames: 3, sample_rate: 44_100 };
    let answers = run(&mut host, &input(&[request(5, op)]));

    assert_eq!(answers.len(), 1);
    let expected: Vec<u8> = samples(100, 3).iter().flat_map(|sample| sample.to_le_bytes()).collect();
    assert_eq!(expected.len(), 3 * usize::from(CHANNELS) * 4);
    assert_eq!(answers[0].0, Response { id: 5, bytes: 24, reply: Reply::Audio { stamp: STAMP, sample_rate: 44_100, channels: CHANNELS, frames: 3 } });
    assert_eq!(answers[0].1, expected);
    assert_eq!(host.calls, [format!("audio {PROJECT} {TARGET} 100 3 44100")]);
}

#[test]
fn a_request_the_host_refuses_is_answered_and_the_loop_goes_on() {
    let mut host = TestHost::default();
    let audio = Op::Audio { project: PROJECT.to_string(), target: "nothing".to_string(), start: 0, frames: 8, sample_rate: 48_000 };
    let answers = run(&mut host, &input(&[request(10, frame_op("nothing", 0, 0, false)), request(11, audio), request(12, frame_op(TARGET, 1, 0, false))]));

    assert_eq!(answers.len(), 3, "a failed request is answered and so is the one after it");
    for (answer, id) in answers.iter().zip([10, 11]) {
        assert_eq!(answer.0.id, id);
        assert!(error_message(&answer.0).contains("no composition \"nothing\""), "the host's own words reach the client: {:?}", answer.0);
        assert_eq!(answer.0.bytes, 0);
        assert!(answer.1.is_empty(), "an error has no payload");
    }
    assert_eq!(answers[2].0.id, 12);
    assert_eq!(answers[2].1, pixels(1));
}

#[test]
fn create_is_refused_by_a_host_that_does_not_serve_it() {
    let mut host = TestHost::default();
    let spec = CreateSpec { name: "New".to_string(), width: 1920, height: 1080, frame_rate: Rate { num: 25, den: 1 }, frames: 100, layers: Vec::new() };
    let answers = run(&mut host, &input(&[request(20, Op::Create { project: PROJECT.to_string(), spec }), request(21, Op::Hello)]));

    assert_eq!(answers.len(), 2);
    assert_eq!(answers[0].0.id, 20);
    let message = error_message(&answers[0].0);
    assert!(message.contains("EffectCraft") && message.contains("cannot create"), "the refusal says who cannot do what: {message}");
    assert_eq!(answers[1].0, Response { id: 21, bytes: 0, reply: hello_reply() });
}

#[test]
fn close_reaches_the_host() {
    let mut host = TestHost::default();
    let answers = run(&mut host, &input(&[request(30, Op::Close { project: PROJECT.to_string() })]));

    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].0, Response { id: 30, bytes: 0, reply: Reply::Closed });
    assert_eq!(host.calls, [format!("close {PROJECT}")]);
}

#[test]
fn quit_is_answered_and_ends_the_loop() {
    let mut host = TestHost::default();
    let after = Op::Open { project: PROJECT.to_string() };
    let answers = run(&mut host, &input(&[request(40, Op::Hello), request(41, Op::Quit), request(42, after)]));

    assert_eq!(answers.len(), 2, "nothing after quit is answered");
    assert_eq!(answers[0].0.id, 40);
    assert_eq!(answers[1].0, Response { id: 41, bytes: 0, reply: Reply::Bye });
    assert!(host.calls.is_empty(), "nothing after quit reaches the host");
}

#[test]
fn the_end_of_the_input_ends_the_loop() {
    let mut host = TestHost::default();
    assert!(run(&mut host, &[]).is_empty(), "no request, no answer");

    // The client went away without a quit: what it asked before is answered, then the loop ends.
    let answers = run(&mut host, &input(&[request(50, Op::Hello), request(51, Op::Close { project: PROJECT.to_string() })]));
    assert_eq!(answers.len(), 2);
    assert_eq!(answers[1].0, Response { id: 51, bytes: 0, reply: Reply::Closed });
}

#[test]
fn a_line_that_is_not_a_request_is_answered_with_id_0() {
    // Words that are not JSON, then JSON with an operation this protocol does not have (what a
    // newer client could send).
    let mut host = TestHost::default();
    let mut bytes = b"this is not a request\n{\"id\":60,\"op\":\"paint\"}\n".to_vec();
    bytes.extend(input(&[request(61, Op::Hello)]));
    let answers = run(&mut host, &bytes);

    assert_eq!(answers.len(), 3, "each bad line is answered and the loop goes on to the next line");
    assert_eq!(answers[0].0.id, 0, "a line with no id to answer to is answered with id 0");
    for answer in &answers[..2] {
        assert!(!error_message(&answer.0).is_empty(), "the error says what was wrong");
        assert!(answer.1.is_empty());
    }
    assert_eq!(answers[2].0, Response { id: 61, bytes: 0, reply: hello_reply() });
    assert!(host.calls.is_empty());
}

#[test]
fn the_bytes_are_the_documented_lines() {
    // A request as the protocol's documentation writes it, not as this crate's writer does:
    // `maxSide` and `transparent` left out mean full size and opaque.
    let line = format!("{}\n", serde_json::json!({"id": 7, "op": "frame", "project": PROJECT, "target": TARGET, "frame": 40}));
    let mut host = TestHost::default();
    let mut output = Vec::new();
    serve(&mut host, line.as_bytes(), &mut output).expect("the loop ends without an error");
    assert_eq!(host.calls, [format!("frame {PROJECT} {TARGET} 40 0 false")]);

    // The answer: one line of JSON, a newline, then exactly the payload.
    let end = output.iter().position(|byte| *byte == b'\n').expect("the answer starts with a line");
    let header: serde_json::Value = serde_json::from_slice(&output[..end]).expect("the line is JSON");
    assert_eq!(header["id"], 7);
    assert_eq!(header["kind"], "frame");
    assert_eq!(header["bytes"], 32);
    assert_eq!(header["width"], WIDTH);
    assert_eq!(header["height"], HEIGHT);
    assert_eq!(header["alpha"], "opaque");
    assert_eq!(header["stamp"]["size"], STAMP.size);
    assert_eq!(header["stamp"]["mtimeNs"], STAMP.mtime_ns);
    assert_eq!(&output[end + 1..], pixels(40).as_slice());
}
