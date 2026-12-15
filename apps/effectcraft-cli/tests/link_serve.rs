//! Craft Link, the serving side, as FilmCraft meets it: `effectcraft-cli link-serve` started as a
//! real process and asked over its standard input and output.
//!
//! The project is built and later changed with the same binary's ordinary commands, the way a
//! person saves in EffectCraft while FilmCraft shows the composition. Checked here: the helper
//! answers `hello` with protocol 1, lists the composition, sends frames of the right size, shows
//! a saved change in the next frame (new stamp, new pixels) without being asked to open again,
//! writes nothing beside the project (no `.lock` file), and ends when the client quits.

use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::{Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant};

use craft_link::locate::Helper;
use craft_link::proto::{PROTOCOL, SERVE_SUBCOMMAND};
use craft_link::{App, FrameData, LinkClient, LinkError, Op, Reply, Request, Response, Stamp, TargetInfo};
use serde_json::{Value, json};

/// The composition of the test project.
const COMP: &str = "Link";
const WIDTH: u32 = 64;
const HEIGHT: u32 = 36;
const FPS: u32 = 25;
/// How long a raw answer or the end of the helper may take.
const WAIT: Duration = Duration::from_secs(60);

/// Nextest archives relocate binaries; plain Cargo keeps the compile-time path valid.
/// (Under `tests/it/` this is `crate::binary()`.)
fn binary() -> std::ffi::OsString {
    std::env::var_os("NEXTEST_BIN_EXE_effectcraft_cli").unwrap_or_else(|| env!("CARGO_BIN_EXE_effectcraft-cli").into())
}

/// The tests here count this process's helpers, so one runs at a time.
static HELPERS: Mutex<()> = Mutex::new(());

fn one_at_a_time() -> MutexGuard<'static, ()> {
    HELPERS.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn helper() -> Helper {
    Helper { program: PathBuf::from(binary()), args: vec![SERVE_SUBCOMMAND.to_string()] }
}

/// `std::fs::canonicalize` without Windows' `\\?\` verbatim prefix.
fn canonical(path: &Path) -> PathBuf {
    let Ok(full) = std::fs::canonicalize(path) else { return path.to_path_buf() };
    let plain = full.to_str().and_then(|s| s.strip_prefix(r"\\?\")).filter(|s| s.as_bytes().get(1) == Some(&b':'));
    plain.map(PathBuf::from).unwrap_or(full)
}

/// A new, empty folder of this test run.
fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ec-link-serve-test-{}", std::process::id())).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    canonical(&dir)
}

/// Run the CLI with `--json`; the run must succeed. Returns its parsed output.
fn cli(args: &[&str]) -> Value {
    let out = Command::new(binary()).args(args).arg("--json").output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(out.status.success(), "{args:?}: {stdout}\nstderr: {}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_str(stdout.trim()).unwrap_or_else(|e| panic!("{args:?}: not JSON ({e}): {stdout}"))
}

/// A project with one composition, 64 x 36 at 25 fps, one second long, on a blue background, with
/// a red solid of half its size in the middle. The project is alone in its folder. Returns its
/// path and the composition's id as the link names it.
fn build_project(root: &Path) -> (PathBuf, String) {
    let dir = root.join("project");
    std::fs::create_dir_all(&dir).unwrap();
    let project = dir.join("link.ecproj");
    let steps = json!([
        {"command": "comp.new", "params": {"name": COMP, "width": WIDTH, "height": HEIGHT, "frameRate": FPS, "duration": 1, "background": "#0000ff"}},
        {"command": "layer.newSolid", "params": {"name": "Red", "color": "#ff0000", "width": WIDTH / 2, "height": HEIGHT / 2}},
    ]);
    // The steps file lives outside the project's folder: that folder is listed below.
    let steps_file = root.join("build-steps.json");
    std::fs::write(&steps_file, steps.to_string()).unwrap();
    let v = cli(&["run", "--empty", "--commands", steps_file.to_str().unwrap(), "--save-as", project.to_str().unwrap()]);
    let id = v["result"][0]["result"]["comp"].as_u64().unwrap_or_else(|| panic!("comp.new gave no id: {v}"));
    assert!(project.is_file(), "{v}");
    (project, id.to_string())
}

/// Save a change over the project the way a person does in EffectCraft: a green solid as large as
/// the composition, on top. The saving run leaves its own lock file beside the project
/// (`src/project_lock.rs` keeps it on purpose); it is removed here, so that whatever is beside the
/// project afterwards is the helper's doing.
fn save_a_change(project: &Path) {
    cli(&["exec", "layer.newSolid", r##"{"color":"#00ff00","name":"Green"}"##, project.to_str().unwrap(), "--save"]);
    let _ = std::fs::remove_file(lock_file(project));
}

/// The lock file of a saving CLI run, as `src/project_lock.rs` names it.
fn lock_file(project: &Path) -> PathBuf {
    let name = project.file_name().unwrap().to_string_lossy().into_owned();
    project.with_file_name(format!(".{name}.lock"))
}

/// Names of everything in the project's folder, sorted.
fn beside(project: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(project.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

fn stamp_of(project: &Path) -> Stamp {
    craft_link::linkfile::stamp_of(project).unwrap_or_else(|| panic!("{} is missing", project.display()))
}

/// Bytes of an RGBA frame, 8 bits a channel.
fn frame_bytes(width: u32, height: u32) -> usize {
    usize::try_from(u64::from(width) * u64::from(height) * 4).unwrap()
}

fn pixel(frame: &FrameData, x: u32, y: u32) -> [u8; 4] {
    let i = frame_bytes(frame.width, y) + frame_bytes(x, 1);
    [frame.rgba[i], frame.rgba[i + 1], frame.rgba[i + 2], frame.rgba[i + 3]]
}

fn is_red(p: [u8; 4]) -> bool {
    p[0] > 200 && p[1] < 60 && p[2] < 60
}

fn is_green(p: [u8; 4]) -> bool {
    p[0] < 60 && p[1] > 200 && p[2] < 60
}

fn is_blue(p: [u8; 4]) -> bool {
    p[0] < 60 && p[1] < 60 && p[2] > 200
}

/// The same picture: the helper may render one frame on the processor and the next on the graphics
/// card (it keeps the faster one), so a channel may differ by a rounding step.
fn same_picture(a: &FrameData, b: &FrameData) -> bool {
    (a.width, a.height) == (b.width, b.height) && a.rgba.len() == b.rgba.len() && a.rgba.iter().zip(&b.rgba).all(|(x, y)| x.abs_diff(*y) <= 3)
}

/// A full-size frame has the composition's size and exactly its bytes.
fn assert_full_size(frame: &FrameData, what: &str) {
    assert_eq!((frame.width, frame.height), (WIDTH, HEIGHT), "{what}");
    assert_eq!(frame.rgba.len(), frame_bytes(WIDTH, HEIGHT), "{what}");
}

/// Process ids of this process's children that run as a link helper (the subcommand is the last
/// word of their command line), from `ps`. A child that has ended and is not yet reaped no longer
/// shows its arguments, so it is not counted. `None` when `ps` cannot be run here.
#[cfg(unix)]
fn running_helpers() -> Option<Vec<u32>> {
    // One `-o` a column: `pid=,ppid=` in one option is a single column with a header on some systems.
    let out = Command::new("ps").args(["-A", "-ww", "-o", "pid=", "-o", "ppid=", "-o", "args="]).output().ok().filter(|o| o.status.success())?;
    let me = std::process::id().to_string();
    let mut pids = vec![];
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut words = line.split_whitespace();
        let (Some(pid), Some(parent)) = (words.next(), words.next()) else { continue };
        if parent == me
            && words.next_back() == Some(SERVE_SUBCOMMAND)
            && let Ok(pid) = pid.parse::<u32>()
        {
            pids.push(pid);
        }
    }
    Some(pids)
}

/// The helper of a client that has answered: it must be running now.
#[cfg(unix)]
fn the_running_helper() -> Option<Vec<u32>> {
    let Some(pids) = running_helpers() else {
        eprintln!("`ps` can't be run here: the end of the helper process is checked by the raw test only");
        return None;
    };
    assert_eq!(pids.len(), 1, "one client is one helper process: {pids:?}");
    Some(pids)
}

/// The helper is gone within ten seconds.
#[cfg(unix)]
fn assert_ended(helper: Option<Vec<u32>>, after: &str) {
    let Some(helper) = helper else { return };
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        let left: Vec<u32> = running_helpers().unwrap_or_default().into_iter().filter(|pid| helper.contains(pid)).collect();
        if left.is_empty() {
            return;
        }
        assert!(Instant::now() < until, "the helper process {left:?} still runs after {after}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(not(unix))]
fn the_running_helper() -> Option<Vec<u32>> {
    None
}

#[cfg(not(unix))]
fn assert_ended(_helper: Option<Vec<u32>>, _after: &str) {}

/// `hello`: protocol 1 and a version.
fn check_hello(client: &LinkClient) {
    assert_eq!(client.app(), App::Effectcraft);
    let (protocol, version) = client.hello().unwrap();
    assert_eq!(protocol, 1);
    assert_eq!(protocol, PROTOCOL);
    assert!(!version.trim().is_empty(), "hello carries the application's version");
}

/// `open`: the stamp of the file and the one composition.
fn check_open(client: &LinkClient, project: &Path, comp_id: &str) -> (Stamp, TargetInfo) {
    let (stamp, targets) = client.open(project).unwrap();
    assert_eq!(stamp, stamp_of(project), "open answers the stamp of the project file");
    assert_eq!(targets.len(), 1, "{targets:?}");
    let target = targets[0].clone();
    assert_eq!(target.id, comp_id, "{target:?}");
    assert_eq!(target.name, COMP);
    assert_eq!((target.width, target.height), (WIDTH, HEIGHT));
    assert!((target.frame_rate.fps() - f64::from(FPS)).abs() < 1e-6, "{target:?}");
    assert_eq!(target.frames, i64::from(FPS), "one second at {FPS} fps: {target:?}");
    assert!(target.has_alpha, "a composition can be asked for with transparency");
    assert_eq!(target.audio, None, "a solid makes no sound");
    (stamp, target)
}

/// Frames of the project as built: red in the middle, the blue background around it.
fn check_first_frames(client: &LinkClient, project: &Path, target: &TargetInfo, stamp: Stamp) -> FrameData {
    let first = client.frame(project, &target.id, 0, 0, false).unwrap();
    assert_full_size(&first, "frame 0");
    assert_eq!(first.stamp, stamp);
    assert!(is_red(pixel(&first, WIDTH / 2, HEIGHT / 2)), "the solid: {:?}", pixel(&first, WIDTH / 2, HEIGHT / 2));
    assert!(is_blue(pixel(&first, 2, 2)), "the background: {:?}", pixel(&first, 2, 2));
    assert!(first.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255), "a frame over the background is opaque");

    // With transparency the background is not drawn.
    let clear = client.frame(project, &target.id, 0, 0, true).unwrap();
    assert_full_size(&clear, "transparent frame 0");
    assert_eq!(pixel(&clear, 2, 2)[3], 0, "nothing is beside the solid");
    assert_eq!(pixel(&clear, WIDTH / 2, HEIGHT / 2)[3], 255, "the solid is opaque");

    // A smaller frame: the longest side is at most `max_side`, the bytes follow the size answered.
    let small = client.frame(project, &target.id, 0, WIDTH / 2, false).unwrap();
    assert!(small.width >= 1 && small.height >= 1 && small.width.max(small.height) <= WIDTH / 2, "{} x {}", small.width, small.height);
    assert_eq!(small.rgba.len(), frame_bytes(small.width, small.height));
    assert!(small.rgba.len() < first.rgba.len());

    // The composition's name stands for its id; a frame before 0 is the first, past the end the last.
    let named = client.frame(project, COMP, 0, 0, false).unwrap();
    assert!(same_picture(&named, &first), "the frame asked for by name is the frame asked for by id");
    let before = client.frame(project, &target.id, -5, 0, false).unwrap();
    assert!(same_picture(&before, &first), "a frame before 0 is the first frame");
    let past = client.frame(project, &target.id, target.frames + 1000, 0, false).unwrap();
    assert_full_size(&past, "a frame past the end");
    first
}

/// A request that fails is answered with the reason, and the helper goes on.
fn check_errors(client: &LinkClient, project: &Path) {
    match client.frame(project, "no such composition", 0, 0, false) {
        Err(LinkError::Remote(message)) => assert!(!message.trim().is_empty()),
        other => panic!("a missing composition is the helper's error: {other:?}"),
    }
    let missing = project.with_file_name("missing.ecproj");
    match client.open(&missing) {
        Err(LinkError::Remote(message)) => assert!(!message.trim().is_empty()),
        Err(LinkError::NotFound(message)) => assert!(!message.trim().is_empty()),
        other => panic!("a missing project is an error: {other:?}"),
    }
    assert!(!missing.exists(), "asking for a missing project created it");
    assert_eq!(client.hello().unwrap().0, PROTOCOL, "the helper goes on after an error");
}

/// After a save the next frame carries the new stamp and the new picture, with no `open` between.
fn check_frame_after_save(client: &LinkClient, project: &Path, target: &TargetInfo, first: &FrameData) {
    let saved = stamp_of(project);
    assert_ne!(saved, first.stamp, "saving changes the stamp of the file");
    let second = client.frame(project, &target.id, 0, 0, false).unwrap();
    assert_full_size(&second, "frame 0 after the save");
    assert_eq!(second.stamp, saved, "the frame is rendered from the saved file");
    assert!(!same_picture(&second, first), "the saved change shows in the next frame");
    assert!(is_green(pixel(&second, 2, 2)), "the new solid covers the background: {:?}", pixel(&second, 2, 2));
    assert!(is_green(pixel(&second, WIDTH / 2, HEIGHT / 2)), "the new solid is on top: {:?}", pixel(&second, WIDTH / 2, HEIGHT / 2));

    // The composition keeps its id across the save.
    let (stamp, targets) = client.open(project).unwrap();
    assert_eq!(stamp, saved);
    assert_eq!(targets.len(), 1, "{targets:?}");
    assert_eq!(targets[0].id, target.id);
}

/// The whole of what FilmCraft does with a linked composition, through the real client.
#[test]
fn a_saved_change_shows_in_the_next_frame_and_nothing_is_written() {
    let _one = one_at_a_time();
    let root = folder("client");
    let (project, comp_id) = build_project(&root);
    let built = beside(&project);
    assert_eq!(built, ["link.ecproj"], "the project is alone in its folder");

    let client = LinkClient::new(App::Effectcraft, helper());
    check_hello(&client);
    let (stamp, target) = check_open(&client, &project, &comp_id);
    let first = check_first_frames(&client, &project, &target, stamp);
    check_errors(&client, &project);
    // The helper opens projects read only: no lock file, nothing else beside the project.
    assert!(!lock_file(&project).exists(), "the helper left a lock file beside the project");
    assert_eq!(beside(&project), built, "the helper wrote beside the project");
    assert_eq!(stamp_of(&project), stamp, "the helper touched the project file");

    save_a_change(&project);
    let saved = beside(&project);
    check_frame_after_save(&client, &project, &target, &first);
    assert!(!lock_file(&project).exists(), "the helper left a lock file beside the project");
    assert_eq!(beside(&project), saved, "the helper wrote beside the project");

    client.close(&project).unwrap();
    assert_eq!(beside(&project), saved, "closing wrote beside the project");

    // Quitting the client ends the helper process.
    let running = the_running_helper();
    client.shutdown();
    assert_ended(running, "shutdown");
    drop(client);
    let _ = std::fs::remove_dir_all(&root);
    // The run's own folder too, once it is empty.
    if let Some(run) = root.parent() {
        let _ = std::fs::remove_dir(run);
    }
}

/// A client that is dropped without `shutdown` takes its helper with it.
#[test]
fn dropping_the_client_ends_the_helper() {
    let _one = one_at_a_time();
    let client = LinkClient::new(App::Effectcraft, helper());
    assert_eq!(client.hello().unwrap().0, PROTOCOL);
    let running = the_running_helper();
    drop(client);
    assert_ended(running, "the client was dropped");
}

/// A helper started by hand, its pipes in this test's hands.
struct RawHelper {
    child: Child,
    input: Option<std::process::ChildStdin>,
    /// Each answer as it comes; an error is the end of the helper's output or a bad answer.
    answers: mpsc::Receiver<std::io::Result<(Response, Vec<u8>)>>,
    /// What the helper printed after the answers that were asked for.
    rest: Option<std::thread::JoinHandle<Vec<u8>>>,
}

impl RawHelper {
    /// Start the helper. Its first `answers` answers are read as answers; whatever it prints after
    /// them is kept for `rest()`.
    fn start(answers: usize) -> Self {
        let mut child = Command::new(binary()).arg(SERVE_SUBCOMMAND).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().unwrap();
        let input = child.stdin.take();
        let output = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        let rest = std::thread::spawn(move || read_answers(output, answers, &tx));
        Self { child, input, answers: rx, rest: Some(rest) }
    }

    fn ask(&mut self, id: u64, op: Op) -> Reply {
        craft_link::framing::write_request(self.input.as_mut().unwrap(), &Request { id, op }).unwrap();
        let (response, payload) = self.answer();
        assert_eq!(response.id, id, "{response:?}");
        assert_eq!(u64::try_from(payload.len()).unwrap(), response.bytes, "{response:?}");
        response.reply
    }

    fn answer(&mut self) -> (Response, Vec<u8>) {
        match self.answers.recv_timeout(WAIT) {
            Ok(Ok(answer)) => answer,
            Ok(Err(e)) => self.fail(&format!("the helper's answer can't be read: {e}")),
            Err(_) => self.fail("the helper did not answer"),
        }
    }

    fn fail(&mut self, why: &str) -> ! {
        let _ = self.child.kill();
        let _ = self.child.wait();
        panic!("{why}");
    }

    /// Wait for the helper to end by itself.
    fn ended(&mut self, after: &str) -> ExitStatus {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            if Instant::now() > until {
                self.fail(&format!("the helper still runs after {after}"));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Everything the helper printed after its answers, once it has ended.
    fn rest(&mut self) -> Vec<u8> {
        self.rest.take().unwrap().join().unwrap()
    }
}

impl Drop for RawHelper {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Read `count` answers from the helper's output and pass them on, then read to its end.
fn read_answers(output: ChildStdout, count: usize, to: &mpsc::Sender<std::io::Result<(Response, Vec<u8>)>>) -> Vec<u8> {
    let mut output = BufReader::new(output);
    for _ in 0..count {
        let answer = craft_link::framing::read_response(&mut output);
        let failed = answer.is_err();
        if to.send(answer).is_err() || failed {
            break;
        }
    }
    let mut rest = vec![];
    let _ = output.read_to_end(&mut rest);
    rest
}

fn assert_hello(reply: Reply) {
    match reply {
        Reply::Hello { protocol, app, version } => {
            assert_eq!(protocol, 1);
            assert_eq!(app, App::Effectcraft);
            assert!(!version.trim().is_empty());
        }
        other => panic!("hello was answered with {other:?}"),
    }
}

/// `quit` is answered with `bye`, the process ends well, and its standard output held the
/// answers and nothing else.
#[test]
fn quit_ends_the_helper_and_its_output_is_answers_only() {
    let _one = one_at_a_time();
    let mut helper = RawHelper::start(4);
    assert_hello(helper.ask(1, Op::Hello));

    // A line that is not a request is answered as an error with id 0, and the helper goes on.
    let input = helper.input.as_mut().unwrap();
    input.write_all(b"this is not a request\n").unwrap();
    input.flush().unwrap();
    let (response, payload) = helper.answer();
    assert_eq!(response.id, 0, "{response:?}");
    assert!(matches!(response.reply, Reply::Error { .. }), "{response:?}");
    assert!(payload.is_empty());
    assert_hello(helper.ask(2, Op::Hello));

    assert_eq!(helper.ask(3, Op::Quit), Reply::Bye);
    let status = helper.ended("quit");
    assert!(status.success(), "{status}");
    let rest = helper.rest();
    assert!(rest.is_empty(), "the helper printed more than its answers: {:?}", String::from_utf8_lossy(&rest));
}

/// The helper also ends when its input closes: a FilmCraft that crashed leaves no helper behind.
#[test]
fn the_helper_ends_when_its_input_closes() {
    let _one = one_at_a_time();
    let mut helper = RawHelper::start(1);
    assert_hello(helper.ask(1, Op::Hello));
    drop(helper.input.take());
    let status = helper.ended("its input closed");
    assert!(status.success(), "{status}");
    let rest = helper.rest();
    assert!(rest.is_empty(), "the helper printed more than its answers: {:?}", String::from_utf8_lossy(&rest));
}
