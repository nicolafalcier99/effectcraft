//! [`LinkClient`] against a real helper process: the example `fake_helper` (one target with the id
//! "1" and stereo sound; the colour of a frame depends on its number; the stamp is the one of the
//! project file on disk).
//!
//! A plain `cargo test -p craft-link` builds the crate's examples next to the test binary: this
//! binary is `target/<profile>/deps/it-…`, the helper `target/<profile>/examples/fake_helper`.
//! A run that names its targets builds NO examples: `cargo test --test it`, and `cargo xtask ci`
//! in both applications (`--lib --bins --tests`, also under nextest). Build the helper first
//! there: `cargo build -p craft-link --examples`. Where the helper is missing, every test here
//! checks nothing and one line on standard error says so; with `CRAFT_LINK_REQUIRE_HELPER=1` in the
//! environment they fail instead.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Once;

use craft_link::linkfile::stamp_of;
use craft_link::locate::Helper;
use craft_link::proto::{PROTOCOL, SERVE_FLAG};
use craft_link::{App, LinkClient, TargetInfo};

/// The id of the one target `fake_helper` serves.
const TARGET: &str = "1";

/// Environment variable: set (to anything but nothing or `0`) and a missing helper fails every
/// test of this file instead of skipping it. A runner that hides the output of a passing test
/// (nextest) shows a skip no other way.
const REQUIRE_HELPER: &str = "CRAFT_LINK_REQUIRE_HELPER";

static NO_HELPER: Once = Once::new();

/// Says `text` once, on the real standard error. `println!` in a test that passes is swallowed by
/// the test harness, and a skip nobody reads looks like a pass; a write to the stream itself is
/// not swallowed.
fn note_once(once: &Once, text: &str) {
    once.call_once(|| {
        let mut out = std::io::stderr().lock();
        let _ = out.write_all(text.as_bytes());
        let _ = out.write_all(b"\n");
    });
}

/// Where cargo puts the built example: `target/<profile>/deps/it-…` -> `target/<profile>/examples`.
fn helper_path() -> Option<PathBuf> {
    // Named outright, or the first `examples/fake_helper` above this test binary: cargo may run
    // it from `target/<profile>/deps` or from deeper inside `target/<profile>/build`.
    if let Some(named) = std::env::var_os("CRAFT_LINK_FAKE_HELPER").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(named));
    }
    let exe = std::env::current_exe().ok()?;
    let name = format!("fake_helper{}", std::env::consts::EXE_SUFFIX);
    let nearest = exe.parent()?.parent()?.join("examples").join(&name);
    Some(exe.ancestors().skip(1).take(6).map(|folder| folder.join("examples").join(&name)).find(|helper| helper.is_file()).unwrap_or(nearest))
}

/// The built example, or None (with a note) when cargo did not build it.
fn fake_helper() -> Option<PathBuf> {
    let missing = match helper_path() {
        Some(helper) if helper.is_file() => return Some(helper),
        Some(helper) => format!("no {}", helper.display()),
        None => "the folder of this test binary is not known".to_string(),
    };
    let build = "cargo build -p craft-link --examples";
    let required = std::env::var_os(REQUIRE_HELPER).is_some_and(|v| !v.is_empty() && v != "0");
    assert!(!required, "{REQUIRE_HELPER} is set and the helper is not built: {missing} (run `{build}`)");
    note_once(&NO_HELPER, &format!("craft-link: the process tests are SKIPPED, they check nothing: {missing} (run `{build}`, then the tests again)"));
    None
}

fn client_for(program: &Path) -> LinkClient {
    LinkClient::new(App::Effectcraft, Helper { program: program.to_path_buf(), args: vec![SERVE_FLAG.to_string()] })
}

/// A folder of this test's own, removed at the end of the test.
struct Scratch {
    dir: PathBuf,
}

impl Scratch {
    fn new(test: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("craft-link-process-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self { dir }
    }

    /// A project file holding `text`. The fake helper only looks at the file's size and time.
    fn project(&self, text: &str) -> PathBuf {
        let path = self.dir.join("project.ecproj");
        std::fs::write(&path, text).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Opens `project` and gives the helper's one target.
fn open_target(client: &LinkClient, project: &Path) -> TargetInfo {
    let (_, targets) = client.open(project).unwrap();
    targets.into_iter().find(|t| t.id == TARGET).expect("the fake helper lists target 1")
}

#[test]
fn hello_answers_with_this_protocol() {
    let Some(helper) = fake_helper() else { return };
    let client = client_for(&helper);
    let (protocol, _version) = client.hello().unwrap();
    assert_eq!(protocol, PROTOCOL);
}

#[test]
fn open_lists_the_target_and_stamps_the_project_file() {
    let Some(helper) = fake_helper() else { return };
    let scratch = Scratch::new("open");
    let project = scratch.project("a project");
    let client = client_for(&helper);
    let (stamp, targets) = client.open(&project).unwrap();
    assert_eq!(Some(stamp), stamp_of(&project), "the stamp is the project file's own");
    let target = targets.iter().find(|t| t.id == TARGET).expect("the fake helper lists target 1");
    assert!(target.width > 0 && target.height > 0, "{target:?}");
    assert!(target.frames > 1, "{target:?}");
    assert!(target.frame_rate.fps() > 0.0, "{target:?}");
    assert!(target.audio.is_some(), "{target:?}");
}

#[test]
fn two_frames_are_two_pictures() {
    let Some(helper) = fake_helper() else { return };
    let scratch = Scratch::new("frames");
    let project = scratch.project("a project");
    let client = client_for(&helper);
    let target = open_target(&client, &project);
    let last = target.frames - 1;
    let first = client.frame(&project, TARGET, 0, 0, false).unwrap();
    let other = client.frame(&project, TARGET, last, 0, false).unwrap();
    assert_ne!(first.rgba, other.rgba, "frame 0 and frame {last} are the same picture");
    // The pixels belong to the reply they came with: asking again gives the first picture again.
    let again = client.frame(&project, TARGET, 0, 0, false).unwrap();
    assert_eq!(first.rgba, again.rgba, "frame 0 changed between two requests");
}

#[test]
fn a_frame_holds_four_bytes_a_pixel() {
    let Some(helper) = fake_helper() else { return };
    let scratch = Scratch::new("pixels");
    let project = scratch.project("a project");
    let client = client_for(&helper);
    let target = open_target(&client, &project);
    let frame = client.frame(&project, TARGET, 1, 0, false).unwrap();
    assert_eq!((frame.width, frame.height), (target.width, target.height), "max_side 0 is the target's full size");
    assert_eq!(frame.rgba.len() as u64, u64::from(frame.width) * u64::from(frame.height) * 4);
    // A smaller picture asked for: `max_side` reaches the helper and the pixels still fit the reply.
    let max_side = target.width.max(target.height) / 2;
    let small = client.frame(&project, TARGET, 1, max_side, false).unwrap();
    assert!(small.width.max(small.height) <= max_side, "{}x{} for max_side {max_side}", small.width, small.height);
    assert_eq!(small.rgba.len() as u64, u64::from(small.width) * u64::from(small.height) * 4);
    // `transparent` reaches the helper too: the fake helper draws that frame half transparent.
    let transparent = client.frame(&project, TARGET, 1, 0, true).unwrap();
    assert_ne!(transparent.rgba, frame.rgba, "the transparent frame is the opaque one");
}

#[test]
fn audio_holds_the_frames_asked_for() {
    let Some(helper) = fake_helper() else { return };
    let scratch = Scratch::new("audio");
    let project = scratch.project("a project");
    let client = client_for(&helper);
    let info = open_target(&client, &project).audio.expect("the fake helper's target has sound");
    let asked = 1000;
    let audio = client.audio(&project, TARGET, 0, asked, info.sample_rate).unwrap();
    assert_eq!(audio.frames, asked);
    assert_eq!(audio.sample_rate, info.sample_rate);
    assert_eq!(audio.channels, info.channels);
    assert_eq!(audio.samples.len(), audio.frames as usize * usize::from(audio.channels));
}

#[test]
fn a_saved_project_changes_the_stamp_of_the_next_frame() {
    let Some(helper) = fake_helper() else { return };
    let scratch = Scratch::new("stamp");
    let project = scratch.project("first save");
    let client = client_for(&helper);
    open_target(&client, &project);
    let before = client.frame(&project, TARGET, 0, 0, false).unwrap();
    assert_eq!(Some(before.stamp), stamp_of(&project));
    // Another size, so the stamp differs even where the file system's clock is coarse.
    std::fs::write(&project, "second save, with more in it").unwrap();
    // No `open` in between: the frame reply alone tells the client that the project was saved.
    let after = client.frame(&project, TARGET, 0, 0, false).unwrap();
    assert_ne!(after.stamp, before.stamp, "the frame after a save carries the old stamp");
    assert_eq!(Some(after.stamp), stamp_of(&project));
}

#[test]
fn the_helper_is_started_again_after_shutdown() {
    let Some(helper) = fake_helper() else { return };
    let scratch = Scratch::new("shutdown");
    let project = scratch.project("a project");
    let client = client_for(&helper);
    client.hello().unwrap();
    client.shutdown();
    // The helper is gone; the next request starts a new one.
    let (protocol, _version) = client.hello().unwrap();
    assert_eq!(protocol, PROTOCOL);
    open_target(&client, &project);
    client.frame(&project, TARGET, 0, 0, false).unwrap();
}

/// Tests that look at the helper process itself, through `ps`. Each test runs its own copy of the
/// helper under a path no other process has, so the process list shows whether that one helper
/// is alive. (Other systems: the client does not give out the helper's process id, so there is
/// nothing to look at.)
#[cfg(unix)]
mod on_unix {
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::Once;
    use std::time::{Duration, Instant};

    use craft_link::App;
    use craft_link::client::{shared, shutdown_all};
    use craft_link::locate::{env_var, set_override};

    use super::{Scratch, TARGET, client_for, fake_helper, note_once, open_target};

    static NO_PS: Once = Once::new();

    /// Set only in the child run of [`shutting_all_down_ends_a_busy_helper_and_starts_no_other`]:
    /// the helper copy that run was started with.
    const CHILD_HELPER: &str = "CRAFT_LINK_TEST_CHILD_HELPER";

    /// The helper under a path of this test's own.
    fn own_copy(helper: &Path, scratch: &Scratch) -> PathBuf {
        let own = scratch.dir.join("fake_helper_of_this_test");
        // A copy, not a hard link: linking the helper while other tests start it has macOS kill
        // some of those starts (SIGKILL before the helper answers).
        std::fs::copy(helper, &own).unwrap();
        own
    }

    /// Ids of the live processes started from `program` (one that ended and was not waited for
    /// yet is not live). None, with a note, when `ps` cannot be run.
    fn running(program: &Path) -> Option<Vec<u32>> {
        let out = Command::new("ps").args(["-A", "-ww", "-o", "pid=", "-o", "stat=", "-o", "command="]).output().ok().filter(|o| o.status.success());
        let Some(out) = out else {
            note_once(&NO_PS, "craft-link: the tests of the helper's process are SKIPPED: `ps` did not run");
            return None;
        };
        let text = String::from_utf8_lossy(&out.stdout);
        let program = program.to_string_lossy().into_owned();
        Some(text.lines().filter(|line| line.contains(program.as_str())).filter_map(live_pid).collect())
    }

    /// The process id of one line of `ps` (id, state, command), unless the process has ended.
    fn live_pid(line: &str) -> Option<u32> {
        let mut fields = line.split_whitespace();
        let pid = fields.next()?.parse::<u32>().ok()?;
        let state = fields.next()?;
        if state.starts_with('Z') { None } else { Some(pid) }
    }

    /// Waits (at most a while) until no live process runs `program`.
    fn ended(program: &Path) -> bool {
        let give_up = Instant::now() + Duration::from_secs(20);
        loop {
            if running(program).is_some_and(|pids| pids.is_empty()) {
                return true;
            }
            if Instant::now() > give_up {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn a_killed_helper_is_started_again() {
        let Some(helper) = fake_helper() else { return };
        let scratch = Scratch::new("killed");
        let project = scratch.project("a project");
        let own = own_copy(&helper, &scratch);
        let client = client_for(&own);
        open_target(&client, &project);
        let Some(first) = running(&own) else { return };
        assert_eq!(first.len(), 1, "one client runs one helper: {first:?}");
        let killed = Command::new("kill").arg("-9").arg(first[0].to_string()).status().unwrap();
        assert!(killed.success(), "could not kill the helper");
        assert!(ended(&own), "the helper survived kill -9");
        // The client finds its helper dead and starts another for this request.
        open_target(&client, &project);
        client.frame(&project, TARGET, 0, 0, false).unwrap();
        let second = running(&own).unwrap();
        assert_eq!(second.len(), 1, "one client runs one helper: {second:?}");
        assert_ne!(second, first, "a new process answers");
    }

    /// What the application does when it quits, with a helper that hangs on a request. (The only
    /// test here that uses the shared clients: `shutdown_all` retires them for the whole process.)
    #[test]
    fn shutting_all_down_ends_a_busy_helper_and_starts_no_other() {
        let Some(helper) = fake_helper() else { return };
        // The environment variable wins over the override: never start what it names. Where it
        // names anything but this test's helper, this test runs again in a process of its own
        // where it does.
        let variable = env_var(App::Effectcraft);
        let named = std::env::var_os(variable);
        let of_parent = std::env::var_os(CHILD_HELPER);
        if named.is_some() && named != of_parent {
            let scratch = Scratch::new("exit-named");
            run_again_with(variable, &own_copy(&helper, &scratch));
            return;
        }
        let scratch = Scratch::new("exit");
        let project = scratch.project("a project");
        let own = match named {
            Some(own) => PathBuf::from(own),
            None => own_copy(&helper, &scratch),
        };
        // Held to the end: a client looks for its helper again at every start, and without the
        // override it would start an application installed on this computer.
        set_override(App::Effectcraft, Some(own.clone()));
        let client = shared(App::Effectcraft).unwrap();
        open_target(&client, &project);
        let Some(live) = running(&own) else { return };
        assert_eq!(live.len(), 1, "one client runs one helper: {live:?}");
        // Stopped, the helper takes the request and never answers it.
        let stopped = Command::new("kill").arg("-STOP").arg(live[0].to_string()).status().unwrap();
        assert!(stopped.success(), "could not stop the helper");
        let asking = {
            let (client, project) = (client.clone(), project.clone());
            std::thread::spawn(move || client.frame(&project, TARGET, 0, 0, false))
        };
        std::thread::sleep(Duration::from_millis(200));
        let quitting = Instant::now();
        shutdown_all();
        // Far below the time a request may take.
        assert!(quitting.elapsed() < Duration::from_secs(20), "quitting waited for the request");
        assert!(asking.join().unwrap().is_err(), "the request cannot have been answered");
        assert!(ended(&own), "the busy helper outlived the shutdown");
        assert!(client.hello().is_err(), "a request after the shutdown started a helper again");
        assert!(running(&own).is_none_or(|pids| pids.is_empty()), "a helper is running after the shutdown");
        set_override(App::Effectcraft, None);
    }

    /// Runs the shutdown test in a child of this test binary, with `variable` naming `own`.
    fn run_again_with(variable: &str, own: &Path) {
        // The test's name as the harness knows it: the module path without the crate.
        let module = module_path!().split_once("::").map_or("", |(_, rest)| rest);
        let test = format!("{module}::shutting_all_down_ends_a_busy_helper_and_starts_no_other");
        let out = Command::new(std::env::current_exe().unwrap())
            .args([test.as_str(), "--exact", "--nocapture"])
            .env(variable, own)
            .env(CHILD_HELPER, own)
            .output()
            .unwrap();
        // What the child said on standard error (a skip note) is not to be lost.
        let _ = std::io::stderr().write_all(&out.stderr);
        let report = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && report.contains("1 passed"), "{test} in a process of its own: {report}");
    }

    #[test]
    fn dropping_the_client_ends_the_helper() {
        let Some(helper) = fake_helper() else { return };
        let scratch = Scratch::new("dropped");
        let own = own_copy(&helper, &scratch);
        let client = client_for(&own);
        client.hello().unwrap();
        let Some(live) = running(&own) else { return };
        assert_eq!(live.len(), 1, "one client runs one helper: {live:?}");
        drop(client);
        assert!(ended(&own), "the helper outlived its client");
    }
}
