# Craft Link

**Status: in progress, protocol version 1.** The messages on this page are the ones in
`crates/craft-link/src/proto.rs`. [What is in the tree](#what-is-in-the-tree) says which parts are
written and which are only planned. A line marked **planned** describes something the app does not
do yet.

Craft Link puts an EffectCraft composition in a FilmCraft timeline, and a FilmCraft sequence in an
EffectCraft composition, with no render in between. The linked item plays like footage, and its
frames come live from the other app's renderer. Save in the other app and the picture here is the
new one: nothing is exported and nothing is imported again.

It is a live link between the two apps' project files. Neither project format changes: the link
is a small file of its own, imported like any media file.

## What the user does

### An EffectCraft composition in FilmCraft

| What | How |
|---|---|
| Link a composition | In FilmCraft: File ▸ Craft Link ▸ Import EffectCraft Composition…, or drop an `.ecproj` on the bin. FilmCraft lists the project's compositions; each one chosen becomes a bin item that plays, scrubs, trims and exports like footage. |
| See a change | Save the project in EffectCraft. FilmCraft shows the new picture. |
| Edit Original | From the clip or the bin item in FilmCraft: opens that composition's project in EffectCraft. |
| Replace With EffectCraft Composition | In FilmCraft: the selected timeline clips become a new `.ecproj` holding one composition with that footage at the same times, and the clips are replaced by the linked composition. EffectCraft writes the new project ([`create`](#create)). |

These commands live in FilmCraft; its own `docs/craft-link.md` describes them and says which of
them are switched on. EffectCraft's part here is the [helper](#the-helper): it lists compositions,
renders frames and audio, and writes the new project.

### A FilmCraft sequence in EffectCraft

**Not proven yet.** The `link.*` commands, the menu, the dialog and the reload on save were wired
into the app's source at 01:37 to 01:38 on 2026-12-16 and had not been built or run when this page
was last checked (see [What is in the tree](#what-is-in-the-tree)).

| What | How | Command |
|---|---|---|
| Link a sequence | File ▸ Craft Link ▸ Import FilmCraft Sequence…, then pick the `.fcproj`. EffectCraft lists the project's sequences; each one chosen gets a `.craftlink` file in a folder `Craft Link` beside this project's file (beside the FilmCraft project when this project is not saved yet) and comes in as a footage item. Use it in a composition like any footage. In the window, a `.fcproj` picked in File ▸ Import, the Media Browser or Import Recent, dropped or pasted opens the same list. | `link.importSequence {project, targets?}` |
| Import a link file | A `.craftlink` file imports through File ▸ Import like a media file. | `file.import {paths}` |
| See a change | Save the project in FilmCraft. The desktop app looks at the link file and at the project it points to about once a second (every 3 s while another app is in front) and reads the saved link's items again when either changed, on a worker, with no undo step; other footage is not reloaded, and Reload Footage Changed on Disk does not govern this. A project that has just been opened reads its link items once, so a save made while EffectCraft was closed shows too. A link that could not be read (also one whose link file was away when the project opened) is tried again, after 6 s at first and then less often, up to once a minute. | |
| Edit Original in FilmCraft | With a linked footage item or layer selected: opens the sequence's project in FilmCraft. | `link.editOriginal {item?}` |
| Hand a composition to FilmCraft | File ▸ Craft Link ▸ Export Composition Link… writes a `.craftlink` file for the composition (by default into the folder `Craft Link` beside the project file), which FilmCraft imports as footage. The project must be saved first. | `link.exportLinkFile {comp?, path?}` |

Here EffectCraft is the client: it starts a FilmCraft helper and asks it for frames. Two more
commands have no menu entry: `link.listTargets {project}` lists a FilmCraft
project's sequences, and `link.status {}` says whether a FilmCraft helper was found and whether it
answers `hello` (`app`, `found`, `ready`, `program`, `args`, `protocol`, `version`,
`expectedProtocol`, `error`). Both start the helper. `link.importSequence` and `link.listTargets`
take the project file as `project` (`path` means the same), and `link.importSequence` also takes
one sequence as `target`. Like every engine command they run from the CLI, the control channel and
MCP ([agents.md](agents.md)).

## How it works

The app that shows the picture (the **client**) starts the other app's binary as a **helper**: a
child process with no window (the **server**). Requests go to the helper's standard input, answers
come from its standard output. Pixels and samples travel through the same pipe, right after the
answer line.

```
FilmCraft (client)  ── stdin: one JSON line per request ──▶  EffectCraft --link-serve (helper)
                    ◀── stdout: one JSON line + payload ──   reads intro.ecproj, renders
```

Every answer that comes from a project carries the **stamp** of the project file it was made from:
the file's size and modification time. Two different stamps mean the file was saved in between.
The client throws away the frames it cached under the old stamp and draws again.

## The helper

```sh
EffectCraft --link-serve         # the desktop binary, no window
effectcraft-cli link-serve       # the command line tool
```

Both call `effectcraft_link_host::host::run`, which runs the shared loop
(`craft_link::server::serve_stdio`) until a `quit` request or the end of input.

- `--link-serve` is looked for before anything else in the desktop binary: before the launch
  profile, the session log file, the crash reporter, the settings, the update check and the control
  port. It counts wherever it stands among the options, but not after `--` (there it is a file
  name).
- `link-serve` takes no arguments and no options (`--json`, `--project` and the rest are a usage
  error, status 2): the client names the project in each request.
- The process ends with status 0 after `quit`, when its input closes, or when the client has gone
  away (a broken pipe), and with status 1 and one line on standard error when its input or output
  failed in any other way.

In this mode the helper:

- prints **nothing but answers** on standard output; logs go to standard error;
- opens projects **read only** (see [What is read only](#what-is-read-only));
- opens no window, runs no update check and writes no settings;
- answers one request at a time, in the order they arrive;
- renders with the GPU compositor where the machine has a usable GPU, else on the CPU. The GPU is
  looked for when the first project is opened, so `hello` is answered at once. Set `CRAFT_LINK_CPU`
  (to anything but an empty value) in the helper's environment to stay on the CPU;
- keeps at most 4 projects loaded. A fifth drops the one used longest ago; it is read again when
  it is next asked for.

The same flags exist on the other side: `FilmCraft --link-serve` and `filmcraft-cli link-serve`.

### Where the client looks for the helper

For an EffectCraft helper, in this order (`craft_link::locate`); FilmCraft is found by the same
pattern with its own names:

1. The environment variable `CRAFT_LINK_EFFECTCRAFT` (`CRAFT_LINK_FILMCRAFT`): the path of a
   binary. A file name that starts with `effectcraft-cli` (`filmcraft-cli`) is started with
   `link-serve`, anything else with `--link-serve`.
2. A path the app set itself (`locate::set_override`), meant for a setting.
3. macOS app bundles: `~/Applications/EffectCraft Patched.app/Contents/MacOS/EffectCraft`,
   `/Applications/EffectCraft Patched.app/…`, `~/Applications/EffectCraft.app/…`,
   `/Applications/EffectCraft.app/…`.
4. Next to the running executable: `EffectCraft`, `effectcraft`, `effectcraft-cli`.
5. `effectcraft-cli` on `PATH`.

Only files that exist count. When nothing is found the user gets a sentence that says what to
install or set. An app build without Craft Link does not answer `hello`; the client reports that as
"this EffectCraft has no Craft Link (needs EffectCraft Patched)".

Two development builds are not next to each other (each repository has its own `target/`), so set
the environment variable when you run from source.

### One helper, started when needed

A client keeps **one helper process per app** for the whole session (`craft_link::client::shared`).
It starts at the first request, is started again once if it has died, and is stopped when the app
exits. Requests wait their turn behind a lock, so two frames are never rendered at the same time.

| Request | The client waits |
|---|---|
| `hello` | 20 s |
| `open`, `create` | 120 s |
| `frame` | 120 s |
| `audio` | 60 s |
| `close` | 20 s |

After a timeout the helper is killed; the next request starts a new one. After 3 starts in a row
that failed, no start is tried for 5 s and requests fail with the last error, so playback does not
start a broken helper for every frame. EffectCraft also leaves a project alone for 5 s after the
helper did not answer about it (or could not be started), then asks again.

A helper can be a client too: a composition may hold a FilmCraft sequence that holds an EffectCraft
composition. Each helper is started with `CRAFT_LINK_DEPTH` one higher than its parent's, and past
depth 4 no helper is started, so a link that contains itself ends in an error and not in an endless
chain of processes.

## Protocol (version 1)

- **Request:** one line of JSON with no raw line break inside, then `\n`. `id` is chosen by the
  client; `op` says what is asked.
- **Response:** one line of JSON, then `\n`, then exactly `bytes` bytes of payload (pixels or
  samples). `id` is the request's id, `kind` says what the answer is. `bytes` is 0 when there is no
  payload.
- A response line is at most 1 MiB and a payload at most 2 GiB (`framing::MAX_HEADER`,
  `framing::MAX_PAYLOAD`); a client refuses more.
- Field names are camelCase. `project` is always an absolute path; a relative one is answered
  with an `error`.
- `hello` is not required by the server: any request can be the first.
- A **target** is a composition (EffectCraft) or a sequence (FilmCraft). It is named by its id in
  the project file, as text; a server also accepts its name when no id matches. The id stays the
  same across saves and renames.
- **Frames** are counted from 0 at the target's own frame rate.
- A **stamp** is `{"size": <bytes>, "mtimeNs": <nanoseconds since the Unix epoch>}`.
- A **frame rate** is a fraction: `{"num":25,"den":1}` is 25, `{"num":30000,"den":1001}` is 29.97.

| `op` | Answer `kind` | Payload |
|---|---|---|
| [`hello`](#hello) | `hello` | none |
| [`open`](#open) | `opened` | none |
| [`frame`](#frame) | `frame` | `width × height × 4` bytes |
| [`audio`](#audio) | `audio` | `frames × channels × 4` bytes |
| [`create`](#create) | `opened` | none |
| [`close`](#close) | `closed` | none |
| [`quit`](#quit) | `bye` | none |
| any of them, when it fails | [`error`](#error) | none |

### `hello`

Who are you? A client sends it first and refuses a server whose `protocol` is not its own.

```json
{"id":1,"op":"hello"}
```
```json
{"id":1,"bytes":0,"kind":"hello","protocol":1,"app":"effectcraft","version":"0.26.0"}
```

`app` is `effectcraft` or `filmcraft`; `version` is the app's version.

### `open`

Read the project (again, if its file changed) and list its targets.

```json
{"id":2,"op":"open","project":"/Users/me/Graphics/intro.ecproj"}
```
```json
{"id":2,"bytes":0,"kind":"opened","stamp":{"size":48213,"mtimeNs":1797379200000000000},"targets":[{"id":"12","name":"Intro","width":1920,"height":1080,"frameRate":{"num":30000,"den":1001},"frames":300,"hasAlpha":true,"audio":{"sampleRate":48000,"channels":2}}]}
```

`frames` is the target's length in frames at `frameRate`. `hasAlpha` says whether frames can carry
transparency. `audio` is left out when the target has no sound.

### `frame`

One frame of a target as RGBA, 8 bits a channel, rows from the top.

```json
{"id":3,"op":"frame","project":"/Users/me/Graphics/intro.ecproj","target":"12","frame":40,"maxSide":0,"transparent":false}
```
```json
{"id":3,"bytes":8294400,"kind":"frame","stamp":{"size":48213,"mtimeNs":1797379200000000000},"width":1920,"height":1080,"alpha":"opaque"}
```

then 8 294 400 bytes of pixels (1920 × 1080 × 4).

- `maxSide` 0 (or left out) is full size; any other number caps the longest side at that many
  pixels. Use the `width` and `height` of the answer, not your own arithmetic.
- `transparent` false (or left out): the frame is drawn over the target's background and every
  pixel is opaque. `transparent` true: the frame keeps its transparency.
- `alpha` is `opaque`, `straight` (colour not multiplied by alpha) or `premultiplied`. EffectCraft
  answers `straight` for a transparent frame and `opaque` otherwise.
- A frame before 0 or past the end gives the first or the last frame.
- EffectCraft renders at final quality, at the smaller size when `maxSide` is set (it does not
  render full size and shrink). Pixel aspect ratio is not applied: the frame is the composition's
  own pixels.
- A frame too large for one answer (a side over 16 384 pixels, or over 2 GiB of pixels) is refused
  before it is rendered.
- The project does not have to be opened first: the server reads it when needed, and reads it again
  when its stamp changed.

### `audio`

`frames` audio frames of a target, starting at sample index `start`, counted at `sampleRate`.

```json
{"id":4,"op":"audio","project":"/Users/me/Graphics/intro.ecproj","target":"12","start":0,"frames":1024,"sampleRate":48000}
```
```json
{"id":4,"bytes":8192,"kind":"audio","stamp":{"size":48213,"mtimeNs":1797379200000000000},"sampleRate":48000,"channels":2,"frames":1024}
```

then 8192 bytes of samples (1024 × 2 × 4): 32-bit float, little endian, channels interleaved.
Outside the target it is silence.

What EffectCraft answers:

- Always 2 channels (stereo): the same mix the preview and the exporter play.
- `sampleRate` from 8000 to 384000 Hz; anything else is an `error`.
- At most 10 seconds in one answer. A longer request gets its first 10 seconds, and `frames` in the
  answer says how many came back.
- A composition with nothing audible gives silence, not an error.

### `create`

Write a **new** project file at `project`, holding one composition made from `spec`, then answer as
`open` does. Only EffectCraft serves this; FilmCraft answers `error`. EffectCraft refuses a path
that is not absolute, is not named `*.ecproj`, or already exists, and checks that every layer's
media file is there before it makes anything. It also refuses a `spec` outside its limits: more
than 10 000 layers, a side outside 1 to 16 384 pixels, a length outside 1 frame to 24 hours, a
layer whose `path` is not absolute or names a project file. When something fails, no project file
is left.

```json
{"id":5,"op":"create","project":"/Users/me/Graphics/Shot 4.ecproj","spec":{"name":"Shot 4","width":1920,"height":1080,"frameRate":{"num":25,"den":1},"frames":100,"layers":[{"path":"/Users/me/Footage/a.mov","name":"a.mov","startFrame":0,"sourceInSeconds":12.5,"durationFrames":100,"track":1,"hasVideo":true,"hasAudio":true}]}}
```
```json
{"id":5,"bytes":0,"kind":"opened","stamp":{"size":3120,"mtimeNs":1797379260000000000},"targets":[{"id":"1","name":"Shot 4","width":1920,"height":1080,"frameRate":{"num":25,"den":1},"frames":100,"hasAlpha":true,"audio":{"sampleRate":48000,"channels":2}}]}
```

Each layer is one piece of footage:

| Field | Meaning |
|---|---|
| `path` | Absolute path of the media file. |
| `name` | The layer's name. |
| `startFrame` | Where the layer starts in the new composition, in the composition's frames. |
| `sourceInSeconds` | Where in the media the layer starts, in seconds of the media. |
| `durationFrames` | Length of the layer, in the composition's frames. |
| `track` | Stacking order: a higher track is in front. |
| `hasVideo`, `hasAudio` | Which parts of the media the layer uses. |

### `close`

Forget the project and free what was loaded for it.

```json
{"id":6,"op":"close","project":"/Users/me/Graphics/intro.ecproj"}
```
```json
{"id":6,"bytes":0,"kind":"closed"}
```

### `quit`

End the helper. It also ends when its input closes.

```json
{"id":7,"op":"quit"}
```
```json
{"id":7,"bytes":0,"kind":"bye"}
```

### `error`

The request failed; the helper goes on with the next one. No payload. The client shows `message`
to the user as it is.

```json
{"id":2,"op":"open","project":"intro.ecproj"}
```
```json
{"id":2,"bytes":0,"kind":"error","message":"Craft Link needs the full path of the project, not \"intro.ecproj\""}
```

A line that is not a request is answered with `id` 0, `kind` `error` and a message that starts
with `not a Craft Link request:`, and the loop goes on.

## The link file

A linked item is a small JSON file, `<name>.craftlink`:

```json
{"craftLink":1,"app":"effectcraft","project":"../Graphics/intro.ecproj","target":"12","name":"Intro"}
```

| Field | Meaning |
|---|---|
| `craftLink` | Version of the file, 1. Another number is refused. |
| `app` | The app that owns the project and serves it: `effectcraft` or `filmcraft`. |
| `project` | The project file. Relative to the link file's folder when it can be, else absolute. |
| `target` | The composition's or sequence's id in that project, as text. |
| `name` | The target's name when the link was made, for display. |

- The apps name a new link file `<project stem> - <target name>.craftlink`, with characters a file
  name cannot hold replaced by `_`.
- It is written whole (a temporary file, then a rename), as pretty-printed JSON.
- A file over 64 KiB is refused.
- A link file is recognised by its extension, in any letter case.
- Because `project` is relative, a project and its link files can move together to another folder
  or disk.
- An app build that does not know link files shows one as missing media. Nothing else in the
  project is affected.

## What is read only

The helper never changes a project it serves. For every project named in `open`, `frame`, `audio`
and `close` it writes:

- no project file and no backup of one;
- no project lock file;
- no autosave and no recovery journal;
- no settings and no recent-files entry.

So the same project can be open in the real app at the same time: the app saves, the helper reads.

`create` is the one request that writes, and it writes one **new** file. It refuses a path that
already exists.

On the client side, a linked item is read only too: the showing app cannot change the other app's
composition or sequence. To change it, open it in its own app (Edit Original) and save.

## Limits

- **A change shows at a save, not before.** The helper reads the project file. What is edited but
  not saved in the other app is not in the file, so it is not in the picture.
- **Footage replaced on disk shows without a save.** For a frame or audio answer the EffectCraft
  helper looks at the project's footage, at most once a second: a replaced file, or a saved linked
  FilmCraft project, shows within about a second, without saving the `.ecproj`. The frame's stamp
  is still the `.ecproj`'s, so frames the other app already keeps are not asked for again.
- **Nothing is pushed.** The helper only answers. The client learns about a save from the stamp of
  the next answer (or by looking at the file itself), then drops its old frames.
- **A file caught in the middle of a save.** A project that cannot be read at that moment is tried
  again for up to 2 s. After that the last good project is used and its old stamp is returned, so
  the next request tries again. EffectCraft stores neither a picture nor conformed sound of such an
  answer on disk.
- **A project file over 1 GiB is not read** by the EffectCraft helper.
- **One helper, one frame at a time.** Requests to one app are answered in order by one process.
  A slow composition makes every linked item of that app wait, and playback of a heavy composition
  is not real time.
- **8 bits a channel.** Frames cross the link as 8-bit RGBA. Float and HDR pictures are not carried,
  and the protocol has no field for a colour space.
- **Audio comes in pieces.** EffectCraft answers at most 10 seconds of stereo sound per request
  (see [`audio`](#audio)), so a client asks block by block. The answer says how many channels and
  frames it holds; a client must read `channels` and `frames` and not assume them.
- **Unsaved changes are never shown.** A helper cannot ask the running app for a frame of the
  project in memory: `crates/link-host/src/live.rs` always answers "none", and the helper renders
  from the saved file. Showing unsaved work is not built and not promised; there is only a design
  note.
- **Timeouts.** A frame that takes longer than 120 s ends the helper (see the table above). A
  timeout or a helper failure is not a lasting problem of the footage: it is asked again, and what
  was made without the picture meanwhile is not kept in the layer or disk cache. The preview does
  not wait. An export waits out the pause and asks once more, for picture and for sound; if that
  fails too, the item ends as Failed with the helper's reason, also when missing files are allowed
  (a stopped render stops waiting at once, and the item ends as stopped). This holds for what an
  expression's `sampleImage` reads too. The EffectCraft helper reads a linked sequence inside a
  composition the same way: a frame or sound that would lack it is answered with `error` and the
  reason, after the same short pause and second try, never sent as the composition's picture or as
  silence. A link nested too deep (a link that contains itself) is not waited for or refused: the
  innermost copy is left out. While a link does not open, the footage says why (FilmCraft was not found, has no
  Craft Link or refused the project) until an open succeeds. A damaged link file, a missing
  sequence or project, and two applications with different Craft Link versions are shown as the
  footage's problem; a linked project that is missing follows the missing-footage rule.
- **A linked sequence keeps the size, frame rate and length it had when the link was opened** in
  EffectCraft. The item asks for frames under the project file's newest stamp, so its own frames
  follow a save; a new length or size arrives when the item is read again (on a save: see "See a
  change" above, not proven with the real applications yet).
  The EffectCraft helper reads the linked sequences of a project once after loading it (at the
  first frame or sound asked for), so the size and length saved in the `.ecproj` may be older.
  EffectCraft keeps at most 256 MiB of frames per linked sequence.
- **Both apps must have Craft Link.** A build without it does not answer `hello`.
- **Paths are local.** The helper opens the path it is given, on the same machine.

## Testing by hand

No second app is needed: type the requests yourself. Replies without a payload are plain lines.

```sh
P=/abs/path/to/intro.ecproj
printf '%s\n' \
  '{"id":1,"op":"hello"}' \
  "{\"id\":2,\"op\":\"open\",\"project\":\"$P\"}" \
  '{"id":3,"op":"quit"}' | effectcraft-cli link-serve
```

Three lines come back: `hello`, `opened` (with the composition ids and names) and `bye`.

A frame's answer is a line and then raw pixels, so send it alone and write the output to a file:

```sh
printf '%s\n' "{\"id\":1,\"op\":\"frame\",\"project\":\"$P\",\"target\":\"Intro\",\"frame\":0,\"maxSide\":320}" \
  | effectcraft-cli link-serve > frame.out
head -n 1 frame.out                      # the answer: width, height, bytes
tail -c 230400 frame.out > frame.rgba    # use the answer's `bytes`; 230400 = 320 × 180 × 4
```

`frame.rgba` is raw RGBA, rows from the top, `width × height` as the answer says. Any tool that
reads raw RGBA can turn it into a picture.

To check that a save shows: ask for `open`, save the project in EffectCraft, ask for `open` again
in the same helper run. The second `stamp` differs from the first.

To check that the helper survives a bad request: send a line that is not JSON, then `hello`. The
first answer is an `error` with `id` 0, the second is `hello`.

To try the link from FilmCraft against a build from source, point FilmCraft at the binary:

```sh
CRAFT_LINK_EFFECTCRAFT=/path/to/effectcraft/target/release/effectcraft-cli FilmCraft
```

and the other way round with `CRAFT_LINK_FILMCRAFT`. In a build that has the `link.*` commands
(see the table below), `effectcraft-cli exec link.status --empty --json` says whether EffectCraft
finds a FilmCraft helper and what it answered.

## What is in the tree

State of the source on 2026-12-16, 01:39 JST, read in the files. This page was written before the
first build of most of these parts, so **written** means "the source is in the tree", not
"tested", and **wired** means "called from the app's source". Where a row says **run**, the
integrator's report (`CraftLink/INTEGRATION-E.md`) names the run. Whoever builds and runs a part
corrects its row.

| Part | Where | State |
|---|---|---|
| Messages | `crates/craft-link/src/proto.rs` | written |
| Lines and payloads, link file, finding the other app, client, server loop | `crates/craft-link/src/{framing,linkfile,locate,client,server}.rs` | written |
| The helper: `open`, `frame`, `audio`, `create`, `close` | `crates/link-host` | written |
| `EffectCraft --link-serve` | `apps/effectcraft/src/link_serve.rs`, first lines of `main` | written, wired; not built or run yet |
| `effectcraft-cli link-serve` | `apps/effectcraft-cli/src/link_serve.rs`, subcommand table | written, wired, **run** by the integrator at 01:34 on a debug build: `hello`, `open`, `frame` (by id and by name, full size and `maxSide`), a save seen without `open`, `audio`, a bad line, `close`, `quit`. `create` was not in that run |
| A `.craftlink` file read as footage | `crates/link/src/footage.rs`, opened from `crates/media/src/stream.rs` | written, wired |
| `.craftlink` in the File ▸ Import dialog's file filter | `crates/ui-egui/src/menus/frontend.rs` | written, wired |
| `link.listTargets`, `link.importSequence`, `link.editOriginal`, `link.exportLinkFile`, `link.status` | `crates/engine/src/cmd/craft_link.rs` | written, wired at 01:37 (`craft_link::specs()` in `crates/engine/src/cmd.rs`); not built or run yet |
| File ▸ Craft Link menu | `crates/engine/src/menus.rs` | written, wired at 01:37 (three entries: Import FilmCraft Sequence…, Edit Original in FilmCraft, Export Composition Link…); not built or run yet |
| The Import FilmCraft Sequence dialog (the list of sequences) | `crates/ui-egui/src/panels/craft_link.rs` | written, wired at 01:37 (`panels.rs`, `panels/dialogs.rs`, `menus/invoke.rs`, `menus/frontend.rs`); not built or run yet |
| A FilmCraft project given to File ▸ Import goes to `link.importSequence` | `crates/engine/src/cmd/file.rs` | written, wired; not built or run yet. In a build without the command the import answers "a FilmCraft project imports through Craft Link, which this build lacks" |
| Reload of a linked item when the FilmCraft project is saved | `crates/link/src/watch.rs` (`LinkWatch`) | written, wired at 01:38 (`tick_craft_links` in `crates/ui-egui/src/app/frame.rs`, desktop only); not built or run yet |
| The `link.*` commands in the path table that confines agents | `crates/automation/src/confine.rs` | written at 01:37 for the commands that take a path (`link.listTargets`, `link.importSequence`, `link.exportLinkFile`); not built or run yet |
| A preference for the path of the FilmCraft binary | `locate::set_override` exists; nothing in EffectCraft calls it | **planned**: use `CRAFT_LINK_FILMCRAFT` |
| Unsaved changes over the link | `crates/link-host/src/live.rs` | not built; always "none" |
| FilmCraft's side (its helper, its menu commands, Replace With EffectCraft Composition) | the FilmCraft repository | see its `docs/craft-link.md` |

## Code map

| Where | What |
|---|---|
| `crates/craft-link` | The shared crate; the same source is kept in both apps. `proto` (messages), `framing` (lines and payloads), `linkfile` (`.craftlink`), `locate` (finding the other app), `client` (the helper process), `server` (the loop and the `LinkHost` trait each app implements). It depends only on `serde`, `serde_json` and `std`. |
| `crates/link-host` (`effectcraft-link-host`) | The serving side: EffectCraft as a helper. `host` (the `LinkHost` and the entry point `host::run`), `project_cache` (open projects, read again when the file changed), `targets` (the composition list), `frame`, `audio`, `create`, `live` (unsaved changes: not available). |
| `crates/link` (`effectcraft-link`) | The showing side: a FilmCraft sequence as footage in a composition. |
| `apps/effectcraft` | `--link-serve`. |
| `apps/effectcraft-cli` | `link-serve`. |
