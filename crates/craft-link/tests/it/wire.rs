//! The wire format of protocol 1, seen from outside the crate.
//!
//! The lines below are written by hand from the contract, as the other application (or any other
//! program) would send them: they are not made with this crate's own writer. Both applications
//! carry a copy of this crate, and a copy may be older than the other; a change that still
//! round-trips through one copy but no longer reads these lines breaks the link between them, and
//! needs a new [`PROTOCOL`] number and new lines here.
//!
//! What this crate writes is compared with the lines as JSON values, so spacing and the order of
//! members are free.

use std::path::{Path, PathBuf};

use craft_link::framing::{MAX_HEADER, MAX_PAYLOAD, read_request, read_response, write_request, write_response};
use craft_link::proto::PROTOCOL;
use craft_link::{Alpha, App, AudioInfo, CreateLayer, CreateSpec, LinkFile, Op, Rate, Reply, Request, Response, Stamp, TargetInfo};

/// The link file of the contract, to the letter.
const CONTRACT_LINK: &str = r#"{"craftLink":1,"app":"effectcraft","project":"../Graphics/intro.ecproj","target":"12","name":"Intro"}"#;

fn json(text: &[u8]) -> serde_json::Value {
    serde_json::from_slice(text).unwrap_or_else(|e| panic!("not JSON ({e}): {}", String::from_utf8_lossy(text)))
}

fn newlines(bytes: &[u8]) -> usize {
    bytes.iter().filter(|&&b| b == b'\n').count()
}

/// The stamp every line below carries. The time is odd and past 2^53: a reader that takes numbers
/// through floating point changes it.
fn stamp() -> Stamp {
    Stamp { size: 48_213, mtime_ns: 1_797_379_200_123_456_789 }
}

/// Every kind of request, each as its full line and as what it means.
fn requests() -> Vec<(&'static str, Request)> {
    let project = || "/a/b.ecproj".to_string();
    let layers = vec![
        CreateLayer {
            path: "/media/a.mov".into(),
            name: "a.mov".into(),
            start_frame: 0,
            source_in_seconds: 1.5,
            duration_frames: 90,
            track: 2,
            has_video: true,
            has_audio: false,
        },
        CreateLayer {
            path: "/media/b.wav".into(),
            name: "b.wav".into(),
            start_frame: 30,
            source_in_seconds: 0.25,
            duration_frames: 60,
            track: -1,
            has_video: false,
            has_audio: true,
        },
    ];
    let spec = CreateSpec { name: "Intro".into(), width: 1920, height: 1080, frame_rate: Rate { num: 30000, den: 1001 }, frames: 120, layers };
    vec![
        (r#"{"id":1,"op":"hello"}"#, Request { id: 1, op: Op::Hello }),
        (r#"{"id":2,"op":"open","project":"/a/b.ecproj"}"#, Request { id: 2, op: Op::Open { project: project() } }),
        (
            r#"{"id":7,"op":"frame","project":"/a/b.ecproj","target":"12","frame":40,"maxSide":960,"transparent":true}"#,
            Request { id: 7, op: Op::Frame { project: project(), target: "12".into(), frame: 40, max_side: 960, transparent: true } },
        ),
        (
            r#"{"id":8,"op":"audio","project":"/a/b.ecproj","target":"12","start":-4800,"frames":1024,"sampleRate":48000}"#,
            Request { id: 8, op: Op::Audio { project: project(), target: "12".into(), start: -4800, frames: 1024, sample_rate: 48000 } },
        ),
        (
            concat!(
                r#"{"id":9,"op":"create","project":"/a/new.ecproj","spec":{"name":"Intro","width":1920,"height":1080,"#,
                r#""frameRate":{"num":30000,"den":1001},"frames":120,"layers":["#,
                r#"{"path":"/media/a.mov","name":"a.mov","startFrame":0,"sourceInSeconds":1.5,"durationFrames":90,"track":2,"hasVideo":true,"hasAudio":false},"#,
                r#"{"path":"/media/b.wav","name":"b.wav","startFrame":30,"sourceInSeconds":0.25,"durationFrames":60,"track":-1,"hasVideo":false,"hasAudio":true}"#,
                r#"]}}"#
            ),
            Request { id: 9, op: Op::Create { project: "/a/new.ecproj".into(), spec } },
        ),
        (r#"{"id":10,"op":"close","project":"/a/b.ecproj"}"#, Request { id: 10, op: Op::Close { project: project() } }),
        (r#"{"id":11,"op":"quit"}"#, Request { id: 11, op: Op::Quit }),
    ]
}

/// 2 x 2 pixels that hold what a reader working by lines would trip on: newlines, a quote, braces.
fn pixels() -> Vec<u8> {
    vec![b'\n', b'{', 0, 255, b'\n', b'\n', b'"', b'}', 1, 2, 3, 4, 250, 251, 252, 253]
}

/// 3 stereo frames as the protocol carries them: 32-bit float, little endian, interleaved.
fn samples() -> Vec<u8> {
    [0.0f32, -1.0, 0.5, 0.25, 1.0, -0.5].iter().flat_map(|s| s.to_le_bytes()).collect()
}

fn targets() -> Vec<TargetInfo> {
    vec![
        TargetInfo {
            id: "12".into(),
            name: "Intro".into(),
            width: 1920,
            height: 1080,
            frame_rate: Rate { num: 30000, den: 1001 },
            frames: 300,
            has_alpha: true,
            audio: Some(AudioInfo { sample_rate: 48000, channels: 2 }),
        },
        TargetInfo {
            id: "13".into(),
            name: "Lower Third".into(),
            width: 1080,
            height: 1920,
            frame_rate: Rate { num: 25, den: 1 },
            frames: 75,
            has_alpha: false,
            audio: None,
        },
    ]
}

/// Every kind of response: its full line, the payload that follows the line, and what it means.
fn responses() -> Vec<(&'static str, Vec<u8>, Response)> {
    vec![
        (
            r#"{"id":1,"bytes":0,"kind":"hello","protocol":1,"app":"effectcraft","version":"0.9.0"}"#,
            Vec::new(),
            Response { id: 1, bytes: 0, reply: Reply::Hello { protocol: 1, app: App::Effectcraft, version: "0.9.0".into() } },
        ),
        (
            concat!(
                r#"{"id":2,"bytes":0,"kind":"opened","stamp":{"size":48213,"mtimeNs":1797379200123456789},"targets":["#,
                r#"{"id":"12","name":"Intro","width":1920,"height":1080,"frameRate":{"num":30000,"den":1001},"frames":300,"hasAlpha":true,"#,
                r#""audio":{"sampleRate":48000,"channels":2}},"#,
                r#"{"id":"13","name":"Lower Third","width":1080,"height":1920,"frameRate":{"num":25,"den":1},"frames":75,"hasAlpha":false}"#,
                r#"]}"#
            ),
            Vec::new(),
            Response { id: 2, bytes: 0, reply: Reply::Opened { stamp: stamp(), targets: targets() } },
        ),
        (
            r#"{"id":7,"bytes":16,"kind":"frame","stamp":{"size":48213,"mtimeNs":1797379200123456789},"width":2,"height":2,"alpha":"premultiplied"}"#,
            pixels(),
            Response { id: 7, bytes: 16, reply: Reply::Frame { stamp: stamp(), width: 2, height: 2, alpha: Alpha::Premultiplied } },
        ),
        (
            r#"{"id":8,"bytes":24,"kind":"audio","stamp":{"size":48213,"mtimeNs":1797379200123456789},"sampleRate":48000,"channels":2,"frames":3}"#,
            samples(),
            Response { id: 8, bytes: 24, reply: Reply::Audio { stamp: stamp(), sample_rate: 48000, channels: 2, frames: 3 } },
        ),
        (r#"{"id":10,"bytes":0,"kind":"closed"}"#, Vec::new(), Response { id: 10, bytes: 0, reply: Reply::Closed }),
        (r#"{"id":11,"bytes":0,"kind":"bye"}"#, Vec::new(), Response { id: 11, bytes: 0, reply: Reply::Bye }),
        (
            r#"{"id":12,"bytes":0,"kind":"error","message":"no composition \"99\" in intro.ecproj"}"#,
            Vec::new(),
            Response { id: 12, bytes: 0, reply: Reply::Error { message: "no composition \"99\" in intro.ecproj".into() } },
        ),
    ]
}

// ---- requests ----

#[test]
fn a_stream_of_request_lines_is_each_request_in_turn_then_a_clean_end() {
    let table = requests();
    let mut stream = String::new();
    for (line, _) in &table {
        stream.push_str(line);
        stream.push('\n');
    }
    let mut input = stream.as_bytes();
    for (line, expected) in &table {
        let got = read_request(&mut input).unwrap();
        assert_eq!(got.as_ref(), Some(expected), "{line}");
    }
    assert_eq!(read_request(&mut input).unwrap(), None, "the end of the input is not an error");
}

#[test]
fn a_written_request_is_one_line_with_the_members_of_its_line() {
    for (line, request) in requests() {
        let mut out = Vec::new();
        write_request(&mut out, &request).unwrap();
        assert_eq!(out.last(), Some(&b'\n'), "{line}");
        assert_eq!(newlines(&out), 1, "{line}");
        assert_eq!(json(&out), json(line.as_bytes()), "{line}");
    }
}

#[test]
fn a_frame_request_without_size_and_transparency_asks_for_a_full_size_opaque_frame() {
    // The example of the protocol's own documentation.
    let line = r#"{"id":7,"op":"frame","project":"/a/b.ecproj","target":"12","frame":40}"#;
    let request: Request = serde_json::from_str(line).unwrap();
    assert_eq!(request.id, 7);
    assert_eq!(request.op, Op::Frame { project: "/a/b.ecproj".into(), target: "12".into(), frame: 40, max_side: 0, transparent: false });
}

#[test]
fn the_order_of_members_and_the_spacing_of_a_request_do_not_matter() {
    let spaced = r#"{ "transparent" : true, "frame" : 40, "target" : "12", "maxSide" : 960, "project" : "/a/b.ecproj", "op" : "frame", "id" : 7 }"#;
    let (line, expected) = requests().into_iter().find(|(_, r)| matches!(r.op, Op::Frame { .. })).unwrap();
    let text = format!("{spaced}\n");
    let mut input = text.as_bytes();
    assert_eq!(read_request(&mut input).unwrap(), Some(expected), "the same request as {line}");
}

#[test]
fn a_frame_before_the_start_and_an_id_of_any_size_cross_unchanged() {
    let line = format!(r#"{{"id":{},"op":"frame","project":"/a/b.ecproj","target":"Intro","frame":{}}}"#, u64::MAX, i64::MIN);
    let request: Request = serde_json::from_str(&line).unwrap();
    assert_eq!(request.id, u64::MAX);
    assert_eq!(request.op, Op::Frame { project: "/a/b.ecproj".into(), target: "Intro".into(), frame: i64::MIN, max_side: 0, transparent: false });
}

#[test]
fn a_line_that_is_not_a_request_is_invalid_data() {
    let lines = [
        "not json",
        r#"[1,"hello"]"#,
        // No id, no op.
        r#"{"op":"hello"}"#,
        r#"{"id":1}"#,
        // An id is not negative.
        r#"{"id":-1,"op":"hello"}"#,
        // An op this protocol does not have; op names are lower case.
        r#"{"id":1,"op":"render","project":"/a/b.ecproj"}"#,
        r#"{"id":1,"op":"Hello"}"#,
        // A frame of no target.
        r#"{"id":1,"op":"frame","project":"/a/b.ecproj","frame":40}"#,
        // Members are camelCase: `sample_rate` is not the sample rate.
        r#"{"id":1,"op":"audio","project":"/a/b.ecproj","target":"12","start":0,"frames":1024,"sample_rate":48000}"#,
    ];
    for line in lines {
        let text = format!("{line}\n");
        let mut input = text.as_bytes();
        let error = read_request(&mut input).expect_err(line);
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData, "{line}");
    }
}

#[test]
fn the_request_after_a_bad_line_is_still_read() {
    let mut input: &[u8] = b"not json\n{\"id\":3,\"op\":\"quit\"}\n";
    assert!(read_request(&mut input).is_err());
    assert_eq!(read_request(&mut input).unwrap(), Some(Request { id: 3, op: Op::Quit }));
}

#[test]
fn text_with_a_newline_a_quote_and_kana_crosses_on_one_line() {
    let text = "/a/two\nlines/\"quoted\" back\\slash/\u{6620}\u{50cf}/\u{30a4}\u{30f3}\u{30c8}\u{30ed}.ecproj";

    let request = Request { id: 5, op: Op::Open { project: text.into() } };
    let mut out = Vec::new();
    write_request(&mut out, &request).unwrap();
    assert_eq!(newlines(&out), 1, "a raw newline inside the line would cut the request in two");
    let mut input = out.as_slice();
    assert_eq!(read_request(&mut input).unwrap(), Some(request));
    assert!(input.is_empty());

    // An error message is the text most likely to hold several lines.
    let response = Response { id: 5, bytes: 0, reply: Reply::Error { message: format!("could not read\n{text}") } };
    let mut out = Vec::new();
    write_response(&mut out, &response, &[]).unwrap();
    assert_eq!(newlines(&out), 1);
    let mut input = out.as_slice();
    assert_eq!(read_response(&mut input).unwrap(), (response, Vec::new()));
    assert!(input.is_empty());
}

// ---- responses ----

#[test]
fn a_stream_of_responses_is_each_response_with_its_payload_and_nothing_left_over() {
    let table = responses();
    let mut stream = Vec::new();
    for (line, payload, _) in &table {
        stream.extend_from_slice(line.as_bytes());
        stream.push(b'\n');
        stream.extend_from_slice(payload);
    }
    let mut input = stream.as_slice();
    for (line, payload, expected) in &table {
        let (response, got) = read_response(&mut input).unwrap();
        assert_eq!(&response, expected, "{line}");
        assert_eq!(&got, payload, "the payload of {line}");
    }
    assert!(input.is_empty(), "every byte belongs to one response");
}

#[test]
fn a_written_response_is_its_line_with_the_payload_length_then_exactly_the_payload() {
    for (line, payload, mut response) in responses() {
        // The writer, not the caller, says how long the payload is.
        response.bytes = 0;
        let mut out = Vec::new();
        write_response(&mut out, &response, &payload).unwrap();
        let end = out.iter().position(|&b| b == b'\n').expect("a header line");
        assert_eq!(json(&out[..end]), json(line.as_bytes()), "{line}");
        assert_eq!(&out[end + 1..], payload.as_slice(), "the payload of {line}");
    }
}

#[test]
fn the_hello_of_these_lines_is_the_protocol_this_crate_speaks() {
    let (line, _, response) = responses().remove(0);
    let Reply::Hello { protocol, .. } = response.reply else { panic!("the first line is the hello: {line}") };
    assert_eq!(protocol, PROTOCOL, "a change of protocol needs the lines of this file written again");
}

#[test]
fn a_response_without_a_length_has_no_payload() {
    // What a server answers to a line that is not a request, then the next answer.
    let mut input: &[u8] = b"{\"id\":0,\"kind\":\"error\",\"message\":\"not a request\"}\n{\"id\":4,\"kind\":\"bye\"}\n";
    let (first, payload) = read_response(&mut input).unwrap();
    assert_eq!(first, Response { id: 0, bytes: 0, reply: Reply::Error { message: "not a request".into() } });
    assert!(payload.is_empty());
    let (second, payload) = read_response(&mut input).unwrap();
    assert_eq!((second.id, second.reply), (4, Reply::Bye));
    assert!(payload.is_empty());
    assert!(input.is_empty());
}

#[test]
fn each_word_for_alpha_is_its_own_kind_wherever_the_members_stand() {
    for (word, alpha) in [("straight", Alpha::Straight), ("premultiplied", Alpha::Premultiplied), ("opaque", Alpha::Opaque)] {
        let mut stream = format!(r#"{{"kind":"frame","alpha":"{word}","height":1,"width":1,"stamp":{{"mtimeNs":5,"size":9}},"bytes":4,"id":7}}"#).into_bytes();
        stream.push(b'\n');
        stream.extend_from_slice(&[10, 20, 30, 40]);
        let mut input = stream.as_slice();
        let (response, payload) = read_response(&mut input).unwrap();
        assert_eq!(response.reply, Reply::Frame { stamp: Stamp { size: 9, mtime_ns: 5 }, width: 1, height: 1, alpha }, "{word}");
        assert_eq!(payload, [10, 20, 30, 40], "{word}");
    }
}

#[test]
fn a_response_cut_short_is_an_error() {
    let (line, payload, _) = responses().into_iter().find(|(_, _, r)| matches!(r.reply, Reply::Frame { .. })).unwrap();
    // The whole line but only a part of the pixels.
    let mut stream = line.as_bytes().to_vec();
    stream.push(b'\n');
    stream.extend_from_slice(&payload[..payload.len() / 2]);
    assert!(read_response(&mut stream.as_slice()).is_err(), "half a payload");
    // A part of the line.
    let mut half = &line.as_bytes()[..line.len() / 2];
    assert!(read_response(&mut half).is_err(), "half a line");
    // Nothing at all: a helper that ended instead of answering.
    let mut nothing: &[u8] = b"";
    assert!(read_response(&mut nothing).is_err(), "no answer");
}

#[test]
fn a_payload_over_the_limit_is_refused_before_any_of_it_is_read() {
    let line = format!(r#"{{"id":7,"bytes":{},"kind":"frame","stamp":{{"size":9,"mtimeNs":5}},"width":1,"height":1,"alpha":"opaque"}}"#, MAX_PAYLOAD + 1);
    let after = [1u8, 2, 3, 4, 5, 6, 7, 8];
    let mut stream = line.into_bytes();
    stream.push(b'\n');
    stream.extend_from_slice(&after);
    let mut input = stream.as_slice();
    assert!(read_response(&mut input).is_err());
    assert_eq!(input, &after[..], "the refusal comes from the length the line claims, not from running out of input");
}

#[test]
fn a_header_over_the_limit_is_refused_and_one_well_inside_it_is_read() {
    let error_line = |length: usize| {
        let mut stream = format!(r#"{{"id":1,"bytes":0,"kind":"error","message":"{}"}}"#, "a".repeat(length)).into_bytes();
        stream.push(b'\n');
        stream
    };

    let inside = error_line(MAX_HEADER / 2);
    let (response, payload) = read_response(&mut inside.as_slice()).unwrap();
    let Reply::Error { message } = response.reply else { panic!("an error reply") };
    assert_eq!(message.len(), MAX_HEADER / 2);
    assert!(payload.is_empty());

    let over = error_line(MAX_HEADER);
    assert!(over.len() > MAX_HEADER);
    assert!(read_response(&mut over.as_slice()).is_err());
}

// ---- the link file ----

/// A folder of one test's own under the system's temporary folder, with the two folders of the
/// contract's example in it. Removed when dropped.
struct Scratch {
    dir: PathBuf,
}

impl Scratch {
    fn new(test: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("craft-link-wire-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Edit")).unwrap();
        std::fs::create_dir_all(dir.join("Graphics")).unwrap();
        Self { dir }
    }

    /// Where the link file of the example goes.
    fn link(&self) -> PathBuf {
        self.dir.join("Edit").join("Intro.craftlink")
    }

    /// The project the example's link points at: a file that is there, never opened as a project.
    fn project(&self) -> PathBuf {
        let path = self.dir.join("Graphics").join("intro.ecproj");
        std::fs::write(&path, b"{}").unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The file a path leads to, however the path is written (`..`, a linked temporary folder).
fn real(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn contract_link() -> LinkFile {
    LinkFile { craft_link: 1, app: App::Effectcraft, project: "../Graphics/intro.ecproj".into(), target: "12".into(), name: "Intro".into() }
}

#[test]
fn the_link_file_of_the_contract_parses() {
    let link: LinkFile = serde_json::from_str(CONTRACT_LINK).unwrap();
    assert_eq!(link, contract_link());
}

#[test]
fn the_link_file_of_the_contract_on_disk_points_at_the_project_beside_its_folder() {
    let scratch = Scratch::new("read");
    let project = scratch.project();
    let path = scratch.link();
    std::fs::write(&path, CONTRACT_LINK).unwrap();

    let link = LinkFile::read(&path).unwrap();
    assert_eq!(link, contract_link());
    let resolved = link.project_path(&path);
    assert!(resolved.is_absolute(), "{}", resolved.display());
    assert_eq!(real(&resolved), real(&project));
}

#[test]
fn a_link_file_written_by_hand_with_an_absolute_project_parses() {
    let scratch = Scratch::new("by-hand");
    let project = scratch.dir.join("Film").join("cut.fcproj");
    let path = scratch.link();
    // Indented, in another order, for the other application.
    let text = format!(
        "{{\n  \"name\": \"Scene 4\",\n  \"target\": \"3\",\n  \"project\": {},\n  \"app\": \"filmcraft\",\n  \"craftLink\": 1\n}}\n",
        serde_json::to_string(project.to_str().unwrap()).unwrap()
    );
    std::fs::write(&path, text).unwrap();

    let link = LinkFile::read(&path).unwrap();
    assert_eq!((link.craft_link, link.app, link.target.as_str(), link.name.as_str()), (1, App::Filmcraft, "3", "Scene 4"));
    assert_eq!(Path::new(&link.project), project);
    assert_eq!(link.project_path(&path), project, "an absolute project does not depend on where the link file is");
}

#[test]
fn a_link_file_of_another_version_is_refused() {
    let scratch = Scratch::new("version");
    let path = scratch.link();
    std::fs::write(&path, CONTRACT_LINK.replace(r#""craftLink":1"#, r#""craftLink":2"#)).unwrap();
    assert!(LinkFile::read(&path).is_err());
    // The same file with the version of this crate is read: only the number was wrong.
    std::fs::write(&path, CONTRACT_LINK).unwrap();
    assert!(LinkFile::read(&path).is_ok());
}

#[test]
fn a_written_link_file_has_the_members_of_the_contract_and_a_relative_project() {
    let scratch = Scratch::new("write");
    let project = scratch.project();
    let path = scratch.link();

    let link = LinkFile::new_for(App::Effectcraft, &project, &path, "12", "Intro");
    link.write(&path).unwrap();

    let on_disk = json(&std::fs::read(&path).unwrap());
    let expected = json(CONTRACT_LINK.as_bytes());
    for member in ["craftLink", "app", "target", "name"] {
        assert_eq!(on_disk[member], expected[member], "{member} in {on_disk}");
    }
    let written_project = on_disk["project"].as_str().unwrap_or_else(|| panic!("project is text in {on_disk}"));
    assert!(Path::new(written_project).is_relative(), "{written_project}: a link moves with its folders");

    let read = LinkFile::read(&path).unwrap();
    assert_eq!(read, link);
    assert_eq!(real(&read.project_path(&path)), real(&project));
}
