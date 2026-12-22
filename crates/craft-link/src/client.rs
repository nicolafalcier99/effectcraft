//! The helper process of the other application, and the requests to it.
//!
//! A [`LinkClient`] starts the helper at the first request and talks to it one request at a time.
//! Nothing the helper does can stall or take down the application: a helper that exits is started
//! again (once per request), one that does not answer in time or answers nonsense is killed, and
//! the request that hit it fails with a [`LinkError`]. Every answer is checked against what was
//! asked before it is handed on: the helper's output is input like any other.
//!
//! Two threads serve a running helper. One owns its standard input, so a helper that stops
//! reading blocks that thread and never the caller; one owns its standard output and reads one
//! answer for each request sent, so a helper cannot fill memory with answers nobody asked for.

use std::collections::HashMap;
use std::io::{self, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, TryLockError};
use std::time::{Duration, Instant};

use crate::error::LinkError;
use crate::framing;
use crate::locate::{self, Helper};
use crate::proto::{Alpha, App, AudioData, CreateSpec, FrameData, Op, PROTOCOL, Reply, Request, Response, Stamp, TargetInfo};

const HELLO_TIMEOUT: Duration = Duration::from_secs(20);
const OPEN_TIMEOUT: Duration = Duration::from_secs(120);
const FRAME_TIMEOUT: Duration = Duration::from_secs(120);
const AUDIO_TIMEOUT: Duration = Duration::from_secs(60);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a helper that was asked to quit may take to end before it is killed.
const EXIT_WAIT: Duration = Duration::from_millis(500);

/// How many helpers deep a link has been followed; each helper is started with one more.
const DEPTH_ENV: &str = "CRAFT_LINK_DEPTH";
/// A composition that holds a sequence that holds that composition would start helpers without
/// end: past this depth no helper is started.
const MAX_DEPTH: u32 = 4;
/// After this many starts in a row that failed (the helper did not start, did not say hello, or
/// died before it answered a request), no start is tried for [`STORM_PAUSE`]: playback
/// asking 25 frames a second must not start a broken helper 25 times a second.
const STORM_STARTS: u32 = 3;
const STORM_PAUSE: Duration = Duration::from_secs(5);

/// What the reader thread passes on: one answer and its payload, or why reading ended.
type Answer = io::Result<(Response, Vec<u8>)>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The pipes of a running helper, through the two threads that own them.
struct Conn {
    /// Request bytes for the writer thread.
    input: Sender<Vec<u8>>,
    /// The writer thread's result for each request, in order.
    written: Receiver<io::Result<()>>,
    /// Tells the reader thread to read one answer.
    go: Sender<()>,
    answers: Receiver<Answer>,
}

/// Whose turn it is: everything a request needs, behind one mutex.
#[derive(Default)]
struct Turn {
    conn: Option<Conn>,
    last_id: u64,
    /// Starts in a row that failed, and the last of those failures.
    failed_starts: u32,
    last_failure: Option<(Instant, LinkError)>,
}

/// Why an exchange with the helper failed.
enum Failure {
    /// The helper is gone (it exited or its pipes broke): starting it again may help.
    Died(LinkError),
    /// The helper hung or answered nonsense: it is killed, the request is not tried again.
    Broken(LinkError),
}

/// One helper process of the other application: started at the first request, started again
/// after it dies, killed on drop. Requests go one at a time, from any thread.
pub struct LinkClient {
    app: App,
    /// None: the helper is looked for ([`locate::find`]) at every start, so a changed setting or a
    /// newly installed application is picked up.
    helper: Option<Helper>,
    turn: Mutex<Turn>,
    /// The helper's process, apart from the turn so [`LinkClient::shutdown`] can end it while a
    /// request waits for an answer.
    child: Mutex<Option<Child>>,
    /// Counts shutdowns: a request that sees it change does not start the helper again.
    stops: AtomicU64,
    /// Set by [`shutdown_all`]: the process is ending, no helper is started again.
    retired: AtomicBool,
}

impl LinkClient {
    /// A client for `app` that runs exactly `helper`.
    pub fn new(app: App, helper: Helper) -> Self {
        Self::build(app, Some(helper))
    }

    /// A client for `app` wherever it is installed. Fails when it is not found.
    pub fn for_app(app: App) -> Result<Self, LinkError> {
        locate::find(app)?;
        Ok(Self::build(app, None))
    }

    fn build(app: App, helper: Option<Helper>) -> Self {
        Self { app, helper, turn: Mutex::new(Turn::default()), child: Mutex::new(None), stops: AtomicU64::new(0), retired: AtomicBool::new(false) }
    }

    /// The application this client asks (the one that serves the projects).
    pub fn app(&self) -> App {
        self.app
    }

    /// The helper's protocol and version. Starts the helper when it is not running.
    pub fn hello(&self) -> Result<(u32, String), LinkError> {
        let (reply, _) = self.request(Op::Hello, HELLO_TIMEOUT)?;
        self.check_hello(reply)
    }

    /// Read the project (again, if its file changed) and list its targets.
    pub fn open(&self, project: &Path) -> Result<(Stamp, Vec<TargetInfo>), LinkError> {
        match self.request(Op::Open { project: path_text(project)? }, OPEN_TIMEOUT)? {
            (Reply::Opened { stamp, targets }, _) => Ok((stamp, targets)),
            (other, _) => Err(unexpected("open", &other)),
        }
    }

    /// One frame of a target as RGBA. `max_side` 0 is full size.
    pub fn frame(&self, project: &Path, target: &str, frame: i64, max_side: u32, transparent: bool) -> Result<FrameData, LinkError> {
        let op = Op::Frame { project: path_text(project)?, target: target.to_owned(), frame, max_side, transparent };
        match self.request(op, FRAME_TIMEOUT)? {
            // A helper gone wrong must not answer a thumbnail with a picture of 2 GiB.
            (Reply::Frame { width, height, .. }, _) if max_side != 0 && width.max(height) > max_side => {
                Err(LinkError::Protocol(format!("a frame of {width} x {height} pixels came where at most {max_side} a side were asked for")))
            }
            (Reply::Frame { stamp, width, height, alpha }, rgba) => frame_data(stamp, width, height, alpha, rgba),
            (other, _) => Err(unexpected("frame", &other)),
        }
    }

    /// `frames` audio frames of a target from sample index `start` at `sample_rate`, interleaved.
    /// The answer may hold fewer frames than asked, never more, and never another sample rate.
    pub fn audio(&self, project: &Path, target: &str, start: i64, frames: u32, sample_rate: u32) -> Result<AudioData, LinkError> {
        let op = Op::Audio { project: path_text(project)?, target: target.to_owned(), start, frames, sample_rate };
        match self.request(op, AUDIO_TIMEOUT)? {
            (Reply::Audio { stamp, sample_rate: rate, channels, frames: got }, payload) => {
                if rate != sample_rate {
                    return Err(LinkError::Protocol(format!("audio at {rate} Hz was sent where {sample_rate} Hz was asked for")));
                }
                if got > frames {
                    return Err(LinkError::Protocol(format!("{got} audio frames were sent where {frames} were asked for")));
                }
                audio_data(stamp, rate, channels, got, &payload)
            }
            (other, _) => Err(unexpected("audio", &other)),
        }
    }

    /// Write a new project at `project` holding one composition made from `spec`, and list its
    /// targets. Sent once: when the helper dies on it, it is not tried again (the file may exist).
    pub fn create(&self, project: &Path, spec: &CreateSpec) -> Result<(Stamp, Vec<TargetInfo>), LinkError> {
        // JSON has no number for these: they would arrive as `null` and be refused there, unnamed.
        if let Some(layer) = spec.layers.iter().find(|l| !l.source_in_seconds.is_finite()) {
            return Err(LinkError::Io(format!("the start of '{}' in its media is not a number", layer.name)));
        }
        match self.request(Op::Create { project: path_text(project)?, spec: spec.clone() }, OPEN_TIMEOUT)? {
            (Reply::Opened { stamp, targets }, _) => Ok((stamp, targets)),
            (other, _) => Err(unexpected("create", &other)),
        }
    }

    /// Have the helper forget the project. A helper that is not running holds nothing: it is not
    /// started for this.
    pub fn close(&self, project: &Path) -> Result<(), LinkError> {
        if lock(&self.turn).conn.is_none() {
            return Ok(());
        }
        match self.request(Op::Close { project: path_text(project)? }, CLOSE_TIMEOUT)? {
            (Reply::Closed, _) => Ok(()),
            (other, _) => Err(unexpected("close", &other)),
        }
    }

    /// End the helper: ask it to quit, wait briefly, kill it. A request another thread has
    /// waiting fails at once (the helper is killed under it). The next request starts a helper
    /// again.
    pub fn shutdown(&self) {
        self.stops.fetch_add(1, Ordering::SeqCst);
        let mut turn = match self.turn.try_lock() {
            Ok(turn) => turn,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => {
                // A request is waiting for its answer: the kill ends it.
                self.end_child(Duration::ZERO);
                return;
            }
        };
        let mut patience = Duration::ZERO;
        if let Some(conn) = turn.conn.take() {
            let mut bytes = Vec::new();
            let quit = Request { id: next_id(&mut turn), op: Op::Quit };
            if framing::write_request(&mut bytes, &quit).is_ok() && conn.input.send(bytes).is_ok() {
                patience = EXIT_WAIT;
            }
            // Dropping the connection closes the helper's input once the writer thread has
            // written the request: either ends a helper that is well.
        }
        self.end_child(patience);
    }

    /// Send `op` and wait for its answer: starts the helper when it is not running, and starts
    /// it again once when it died. `Reply::Error` comes back as `LinkError::Remote`.
    fn request(&self, op: Op, timeout: Duration) -> Result<(Reply, Vec<u8>), LinkError> {
        let mut guard = lock(&self.turn);
        let turn = &mut *guard;
        let stops = self.stops.load(Ordering::SeqCst);
        // A create may have written its file before the helper died: it is never sent twice.
        let mut may_retry = !matches!(op, Op::Create { .. });
        let mut request = Request { id: 0, op };
        loop {
            if turn.conn.is_none() {
                self.start_counted(turn, stops)?;
            }
            request.id = next_id(turn);
            let mut bytes = Vec::new();
            framing::write_request(&mut bytes, &request)?;
            let Some(conn) = turn.conn.as_ref() else {
                return Err(LinkError::Io(format!("{} is not running", self.app.display_name())));
            };
            let outcome = exchange(conn, self.app, bytes, request.id, timeout);
            if outcome.is_ok() {
                // An answer came: this helper works, whatever failed before it.
                turn.failed_starts = 0;
                turn.last_failure = None;
            }
            match outcome {
                Ok((Reply::Error { message }, _)) => return Err(LinkError::Remote(message)),
                Ok((reply, payload)) if !payload.is_empty() && !matches!(reply, Reply::Frame { .. } | Reply::Audio { .. }) => {
                    return Err(LinkError::Protocol(format!("{} bytes came with an answer that carries none", payload.len())));
                }
                Ok(answer) => return Ok(answer),
                Err(Failure::Broken(e)) => {
                    self.forget(turn);
                    return Err(e);
                }
                Err(Failure::Died(e)) => {
                    self.forget(turn);
                    if self.stops.load(Ordering::SeqCst) != stops {
                        return Err(e);
                    }
                    // A helper that says hello and then dies at every request counts as a start
                    // that failed: playback must not start it twice for every frame.
                    turn.failed_starts = turn.failed_starts.saturating_add(1);
                    turn.last_failure = Some((Instant::now(), e.clone()));
                    if !may_retry {
                        return Err(e);
                    }
                    may_retry = false;
                }
            }
        }
    }

    /// Kill the helper and forget its pipes; the next request starts it again.
    fn forget(&self, turn: &mut Turn) {
        turn.conn = None;
        self.end_child(Duration::ZERO);
    }

    /// Start the helper, unless starts keep failing: then the last failure is answered for a
    /// while without another start.
    fn start_counted(&self, turn: &mut Turn, stops: u64) -> Result<(), LinkError> {
        if cfg!(target_arch = "wasm32") {
            // No process can be started there (and there is no clock to time one with).
            return Err(LinkError::NotFound(format!("{} cannot be started from a web browser", self.app.display_name())));
        }
        let storm = turn.failed_starts >= STORM_STARTS;
        if let Some((_, error)) = turn.last_failure.as_ref().filter(|(when, _)| storm && when.elapsed() < STORM_PAUSE) {
            return Err(error.clone());
        }
        let hello_id = next_id(turn);
        match self.start(hello_id, stops) {
            Ok(conn) => {
                // The count of failures goes back to 0 only when this helper answers a request.
                turn.conn = Some(conn);
                Ok(())
            }
            Err(e) => {
                turn.failed_starts = turn.failed_starts.saturating_add(1);
                turn.last_failure = Some((Instant::now(), e.clone()));
                Err(e)
            }
        }
    }

    /// Start the helper process and its two threads, and check its `hello`.
    fn start(&self, hello_id: u64, stops: u64) -> Result<Conn, LinkError> {
        let name = self.app.display_name();
        if self.retired.load(Ordering::SeqCst) {
            return Err(shut_down());
        }
        let depth = link_depth();
        if depth >= MAX_DEPTH {
            return Err(LinkError::Remote("Craft Link: links are nested too deep (does a link contain itself?)".into()));
        }
        let helper = match &self.helper {
            Some(helper) => helper.clone(),
            None => locate::find(self.app)?,
        };
        // A helper left from before (killed by a shutdown while its request ran) is ended first.
        self.end_child(Duration::ZERO);
        let mut command = Command::new(&helper.program);
        // Standard error is not piped: nobody would read it, and a full pipe stalls the helper.
        command.args(&helper.args).env(DEPTH_ENV, depth.saturating_add(1).to_string());
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        no_window(&mut command);
        let mut child = command.spawn().map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => LinkError::NotFound(format!("{name} was not found at {}", helper.program.display())),
            _ => LinkError::Io(format!("can't start {name} ({}): {e}", helper.program.display())),
        })?;
        let pipes = (child.stdin.take(), child.stdout.take());
        // Kept before anything waits on the helper, so a shutdown can end it at any moment.
        *lock(&self.child) = Some(child);
        if self.stops.load(Ordering::SeqCst) != stops {
            self.end_child(Duration::ZERO);
            return Err(shut_down());
        }
        let (Some(stdin), Some(stdout)) = pipes else {
            self.end_child(Duration::ZERO);
            return Err(LinkError::Io(format!("can't reach {name}: it was started without pipes")));
        };
        let greeted = connect(stdin, stdout).and_then(|conn| self.greet(&conn, hello_id, stops).map(|()| conn));
        if greeted.is_err() {
            self.end_child(Duration::ZERO);
        }
        greeted
    }

    /// The `hello` every helper is asked right after its start. One that does not answer it is
    /// the official application, which has no link.
    fn greet(&self, conn: &Conn, id: u64, stops: u64) -> Result<(), LinkError> {
        let name = self.app.display_name();
        let mut bytes = Vec::new();
        framing::write_request(&mut bytes, &Request { id, op: Op::Hello })?;
        match exchange(conn, self.app, bytes, id, HELLO_TIMEOUT) {
            Ok((reply, _)) => self.check_hello(reply).map(|_| ()),
            Err(_) if self.stops.load(Ordering::SeqCst) != stops => Err(shut_down()),
            Err(_) => Err(LinkError::NotFound(format!("this {name} has no Craft Link (needs {name} Patched)"))),
        }
    }

    fn check_hello(&self, reply: Reply) -> Result<(u32, String), LinkError> {
        let name = self.app.display_name();
        match reply {
            Reply::Hello { protocol, .. } if protocol != PROTOCOL => Err(LinkError::Protocol(format!(
                "{name} speaks version {protocol} of Craft Link and this application version {PROTOCOL}: update both applications together"
            ))),
            Reply::Hello { app, .. } if app != self.app => Err(LinkError::Protocol(format!("{} answered where {name} was expected", app.display_name()))),
            Reply::Hello { protocol, version, .. } => Ok((protocol, version)),
            Reply::Error { message } => Err(LinkError::Remote(message)),
            other => Err(unexpected("hello", &other)),
        }
    }

    /// Wait up to `patience` for the helper to end by itself, then kill it. Always reaped.
    fn end_child(&self, patience: Duration) {
        let Some(mut child) = lock(&self.child).take() else { return };
        let deadline = Instant::now() + patience;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
                _ => break,
            }
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

impl Drop for LinkClient {
    fn drop(&mut self) {
        self.shutdown();
    }
}

static SHARED: OnceLock<Mutex<HashMap<App, Arc<LinkClient>>>> = OnceLock::new();

/// The one client for `app` of the whole process, made at the first call that finds the
/// application. Its helper is looked for again at every start.
pub fn shared(app: App) -> Result<Arc<LinkClient>, LinkError> {
    let mut map = lock(SHARED.get_or_init(|| Mutex::new(HashMap::new())));
    if let Some(client) = map.get(&app) {
        return Ok(Arc::clone(client));
    }
    let client = Arc::new(LinkClient::for_app(app)?);
    map.insert(app, Arc::clone(&client));
    Ok(client)
}

/// End every shared client's helper, and let none of those clients start one again. Call at
/// application exit, and in a helper after its serve loop ends (it may have started a helper of
/// its own). Does not wait for a request in progress: the helper is killed under it. An idle one
/// is asked to quit and killed when it has not ended within a moment.
pub fn shutdown_all() {
    let Some(map) = SHARED.get() else { return };
    let clients: Vec<Arc<LinkClient>> = lock(map).values().cloned().collect();
    for client in clients {
        // First: a request waiting for its turn must not start the helper that is ended here.
        client.retired.store(true, Ordering::SeqCst);
        client.shutdown();
    }
}

fn next_id(turn: &mut Turn) -> u64 {
    // Never 0: a server answers a line it cannot read with id 0.
    turn.last_id = turn.last_id.wrapping_add(1).max(1);
    turn.last_id
}

fn shut_down() -> LinkError {
    LinkError::Io("the link was shut down".into())
}

fn link_depth() -> u32 {
    std::env::var(DEPTH_ENV).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(0)
}

/// A console helper must not flash a console window (CREATE_NO_WINDOW).
#[cfg(windows)]
fn no_window(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    command.creation_flags(0x0800_0000);
}

#[cfg(not(windows))]
fn no_window(_command: &mut Command) {}

/// The project path as the protocol carries it: absolute, and exactly this file (a path that is
/// not Unicode is refused, never approximated).
fn path_text(project: &Path) -> Result<String, LinkError> {
    let absolute = if project.is_absolute() { project.to_path_buf() } else { std::path::absolute(project)? };
    absolute.to_str().map(str::to_owned).ok_or_else(|| LinkError::Io("the project path is not valid text".into()))
}

fn unexpected(asked: &str, reply: &Reply) -> LinkError {
    let kind = match reply {
        Reply::Hello { .. } => "hello",
        Reply::Opened { .. } => "opened",
        Reply::Frame { .. } => "frame",
        Reply::Audio { .. } => "audio",
        Reply::Closed => "closed",
        Reply::Bye => "bye",
        Reply::Error { .. } => "error",
    };
    LinkError::Protocol(format!("'{asked}' was answered with '{kind}'"))
}

/// Start the two threads that own the helper's pipes.
fn connect(stdin: ChildStdin, stdout: ChildStdout) -> Result<Conn, LinkError> {
    let (input, requests) = channel::<Vec<u8>>();
    let (written_tx, written) = channel::<io::Result<()>>();
    let (go, go_rx) = channel::<()>();
    let (answers_tx, answers) = channel::<Answer>();
    spawn_thread("craft-link-write", move || write_loop(stdin, &requests, &written_tx))?;
    spawn_thread("craft-link-read", move || read_loop(stdout, &go_rx, &answers_tx))?;
    Ok(Conn { input, written, go, answers })
}

fn spawn_thread(name: &str, body: impl FnOnce() + Send + 'static) -> Result<(), LinkError> {
    let spawned = std::thread::Builder::new().name(name.to_owned()).spawn(body);
    spawned.map(|_handle| ()).map_err(|e| LinkError::Io(format!("can't start a thread for the link: {e}")))
}

/// Owns the helper's input. Ends, closing that input, when the connection is dropped or a write
/// fails.
fn write_loop(mut stdin: ChildStdin, requests: &Receiver<Vec<u8>>, written: &Sender<io::Result<()>>) {
    while let Ok(bytes) = requests.recv() {
        let result = stdin.write_all(&bytes).and_then(|()| stdin.flush());
        let failed = result.is_err();
        if written.send(result).is_err() || failed {
            break;
        }
    }
}

/// Owns the helper's output. Reads one answer per `go`; ends when the connection is dropped or
/// reading fails.
fn read_loop(stdout: ChildStdout, go: &Receiver<()>, answers: &Sender<Answer>) {
    let mut reader = BufReader::new(stdout);
    while go.recv().is_ok() {
        let answer = framing::read_response(&mut reader);
        let ended = answer.is_err();
        if answers.send(answer).is_err() || ended {
            break;
        }
    }
}

/// Write one request and wait for its answer, `timeout` for both together.
fn exchange(conn: &Conn, app: App, bytes: Vec<u8>, id: u64, timeout: Duration) -> Result<(Reply, Vec<u8>), Failure> {
    let name = app.display_name();
    let gone = || Failure::Died(LinkError::Io(format!("{name} stopped")));
    let deadline = Instant::now() + timeout;
    conn.input.send(bytes).map_err(|_| gone())?;
    match conn.written.recv_timeout(timeout) {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return Err(Failure::Died(LinkError::Io(format!("can't write to {name}: {e}")))),
        Err(RecvTimeoutError::Timeout) => return Err(Failure::Broken(LinkError::Timeout)),
        Err(RecvTimeoutError::Disconnected) => return Err(gone()),
    }
    conn.go.send(()).map_err(|_| gone())?;
    match conn.answers.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(Ok((response, payload))) if response.id == id => Ok((response.reply, payload)),
        Ok(Ok((response, _))) => Err(Failure::Broken(LinkError::Protocol(match response.reply {
            Reply::Error { message } if response.id == 0 => format!("{name} could not read the request: {message}"),
            _ => format!("the answer to request {} came where the answer to request {id} was expected", response.id),
        }))),
        Ok(Err(e)) if e.kind() == io::ErrorKind::InvalidData => Err(Failure::Broken(LinkError::Protocol(e.to_string()))),
        Ok(Err(e)) => Err(Failure::Died(LinkError::Io(format!("{name} stopped ({e})")))),
        Err(RecvTimeoutError::Timeout) => Err(Failure::Broken(LinkError::Timeout)),
        Err(RecvTimeoutError::Disconnected) => Err(gone()),
    }
}

/// A frame answer and its payload as [`FrameData`], when the payload is exactly the pixels the
/// answer describes.
fn frame_data(stamp: Stamp, width: u32, height: u32, alpha: Alpha, rgba: Vec<u8>) -> Result<FrameData, LinkError> {
    if width == 0 || height == 0 {
        return Err(LinkError::Protocol(format!("a frame of {width} x {height} pixels has no picture")));
    }
    // In u64 and checked: in u32 65536 x 65536 x 4 wraps to 0.
    let want = u64::from(width).checked_mul(u64::from(height)).and_then(|pixels| pixels.checked_mul(4));
    if want.is_none() || u64::try_from(rgba.len()).ok() != want {
        return Err(LinkError::Protocol(format!("a frame of {width} x {height} pixels came with {} bytes", rgba.len())));
    }
    Ok(FrameData { stamp, width, height, alpha, rgba })
}

/// An audio answer and its payload (32-bit float, little endian) as [`AudioData`], when the
/// payload is exactly the samples the answer describes. A sample that is not a finite number
/// becomes silence: it must not reach a mixer.
fn audio_data(stamp: Stamp, sample_rate: u32, channels: u16, frames: u32, payload: &[u8]) -> Result<AudioData, LinkError> {
    if channels == 0 {
        return Err(LinkError::Protocol("audio with no channels".into()));
    }
    let want = u64::from(frames).checked_mul(u64::from(channels)).and_then(|samples| samples.checked_mul(4));
    if want.is_none() || u64::try_from(payload.len()).ok() != want {
        return Err(LinkError::Protocol(format!("{frames} audio frames of {channels} channels came with {} bytes", payload.len())));
    }
    let samples = payload
        .as_chunks::<4>()
        .0
        .iter()
        .map(|four| {
            let sample = f32::from_le_bytes(*four);
            if sample.is_finite() { sample } else { 0.0 }
        })
        .collect();
    Ok(AudioData { stamp, sample_rate, channels, frames, samples })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{LinkClient, audio_data, frame_data};
    use crate::error::LinkError;
    use crate::locate::Helper;
    use crate::proto::{Alpha, App, Stamp};

    fn missing_helper() -> LinkClient {
        LinkClient::new(App::Effectcraft, Helper { program: PathBuf::from("/craft-link-test/no-such-folder/EffectCraft"), args: Vec::new() })
    }

    #[test]
    fn client_is_shared_between_threads() {
        fn send_sync<T: Send + Sync>() {}
        send_sync::<LinkClient>();
    }

    #[test]
    fn frame_payload_must_be_exactly_the_pixels() {
        let stamp = Stamp::default();
        let frame = frame_data(stamp, 3, 2, Alpha::Straight, vec![7; 24]).expect("exact size");
        assert_eq!((frame.width, frame.height, frame.rgba.len()), (3, 2, 24));
        assert!(matches!(frame_data(stamp, 3, 2, Alpha::Straight, vec![0; 23]), Err(LinkError::Protocol(_))));
        assert!(matches!(frame_data(stamp, 3, 2, Alpha::Straight, vec![0; 25]), Err(LinkError::Protocol(_))));
        assert!(matches!(frame_data(stamp, 0, 2, Alpha::Opaque, Vec::new()), Err(LinkError::Protocol(_))));
        // 65536 x 65536 x 4 is 0 in 32-bit arithmetic: an empty payload must not pass for it.
        assert!(matches!(frame_data(stamp, 65536, 65536, Alpha::Opaque, Vec::new()), Err(LinkError::Protocol(_))));
        assert!(matches!(frame_data(stamp, u32::MAX, u32::MAX, Alpha::Opaque, vec![0; 4]), Err(LinkError::Protocol(_))));
    }

    #[test]
    fn audio_payload_is_little_endian_floats_of_the_exact_count() {
        let stamp = Stamp::default();
        let mut payload = Vec::new();
        for sample in [0.5f32, -1.0, f32::NAN, f32::INFINITY] {
            payload.extend_from_slice(&sample.to_le_bytes());
        }
        let audio = audio_data(stamp, 48_000, 2, 2, &payload).expect("exact size");
        assert_eq!(audio.samples, vec![0.5, -1.0, 0.0, 0.0]);
        assert_eq!((audio.frames, audio.channels, audio.sample_rate), (2, 2, 48_000));
        assert!(matches!(audio_data(stamp, 48_000, 2, 3, &payload), Err(LinkError::Protocol(_))));
        assert!(matches!(audio_data(stamp, 48_000, 2, 2, &payload[..15]), Err(LinkError::Protocol(_))));
        assert!(matches!(audio_data(stamp, 48_000, 0, 2, &[]), Err(LinkError::Protocol(_))));
        assert!(audio_data(stamp, 48_000, 2, 0, &[]).expect("no frames asked").samples.is_empty());
    }

    #[test]
    fn missing_program_is_not_found_and_the_client_stays_usable() {
        let client = missing_helper();
        let project = PathBuf::from("/craft-link-test/a.ecproj");
        assert!(matches!(client.open(&project), Err(LinkError::NotFound(_))));
        assert!(matches!(client.hello(), Err(LinkError::NotFound(_))));
        // Nothing runs, so there is nothing to close or to end, and neither may start a helper.
        assert_eq!(client.close(&project), Ok(()));
        client.shutdown();
        assert!(matches!(client.frame(&project, "1", 0, 0, false), Err(LinkError::NotFound(_))));
    }

    #[cfg(unix)]
    #[test]
    fn program_that_does_not_speak_the_protocol_has_no_craft_link() {
        let helper = Helper { program: PathBuf::from("/bin/sh"), args: vec!["-c".to_owned(), "exit 0".to_owned()] };
        let client = LinkClient::new(App::Filmcraft, helper);
        match client.hello() {
            Err(LinkError::NotFound(message)) => assert!(message.contains("FilmCraft"), "{message}"),
            other => panic!("expected NotFound, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn helper_is_started_greeted_and_asked() {
        // A helper of two answers: to the hello after its start (the client's first id) and to
        // the request (the second), then it waits for its input to close.
        let hello = |id: u32| format!(r#"{{"id":{id},"bytes":0,"kind":"hello","protocol":{},"app":"effectcraft","version":"test"}}"#, crate::proto::PROTOCOL);
        let script = format!("read a; echo '{}'; read b; echo '{}'; read c", hello(1), hello(2));
        let client = LinkClient::new(App::Effectcraft, Helper { program: PathBuf::from("/bin/sh"), args: vec!["-c".to_owned(), script] });
        assert_eq!(client.hello(), Ok((crate::proto::PROTOCOL, "test".to_owned())));
        // Quit ends the scripted helper (its third read returns); ending it twice is harmless.
        client.shutdown();
        client.shutdown();
    }
}
