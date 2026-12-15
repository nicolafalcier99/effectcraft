//! The `.craftlink` file a linked item is imported as.
//!
//! A link file is a few lines of JSON next to the user's media:
//!
//! ```json
//! {"craftLink":1,"app":"effectcraft","project":"../Graphics/intro.ecproj","target":"12","name":"Intro"}
//! ```
//!
//! `project` is relative to the link file's folder when both are in one tree, so a folder holding
//! the two can be moved or copied to another machine; else it is absolute. A relative path is
//! written with `/` on every platform and may climb with `..`. Paths are worked out by name alone
//! (no file is looked at): the project may be on a disk that is not connected.

use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::LinkError;
use crate::proto::{App, LINK_EXTENSION, Stamp};

/// The `craftLink` number this code writes and the only one it reads.
pub const LINK_FILE_VERSION: u32 = 1;
/// A link file larger than this many bytes is refused unread: it is something else.
pub const MAX_LINK_FILE: u64 = 64 * 1024;

/// Longest file name [`file_name_for`] gives, in bytes, without the extension.
const MAX_NAME_BYTES: usize = 200;

/// What a `.craftlink` file holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkFile {
    /// Version of the file: [`LINK_FILE_VERSION`].
    pub craft_link: u32,
    /// The application the project belongs to (the one that renders it).
    pub app: App,
    /// The project file: relative to the link file's folder (with `/`), or absolute. Use
    /// [`LinkFile::project_path`] to get the path to open.
    pub project: String,
    /// Id of the composition or sequence in the project, as text.
    pub target: String,
    /// The target's name when the link was made (shown while the project is not read yet).
    pub name: String,
}

impl LinkFile {
    /// Read the link file at `path`. A missing file is [`LinkError::NotFound`]; a file over
    /// [`MAX_LINK_FILE`], one that is not a link file, and one of another version are
    /// [`LinkError::Protocol`]; anything else that fails is [`LinkError::Io`].
    pub fn read(path: &Path) -> Result<Self, LinkError> {
        let meta = std::fs::metadata(path).map_err(|e| read_error(path, &e))?;
        // A pipe or a device named `x.craftlink` could block or never end.
        if !meta.is_file() {
            return Err(LinkError::Io(format!("{} is not a file", path.display())));
        }
        if meta.len() > MAX_LINK_FILE {
            return Err(too_large(path));
        }
        let file = std::fs::File::open(path).map_err(|e| read_error(path, &e))?;
        let mut bytes = Vec::new();
        // One byte more than allowed, so a file that grew since `metadata` is still noticed.
        file.take(MAX_LINK_FILE + 1).read_to_end(&mut bytes).map_err(|e| read_error(path, &e))?;
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_LINK_FILE {
            return Err(too_large(path));
        }
        Self::parse(&bytes).map_err(|e| match e {
            LinkError::Protocol(m) => LinkError::Protocol(format!("{}: {m}", path.display())),
            other => other,
        })
    }

    /// The link file whose content is `bytes` (for a caller that has the bytes, not the path).
    /// Refuses what [`LinkFile::read`] refuses, except the size.
    pub fn parse(bytes: &[u8]) -> Result<Self, LinkError> {
        // A text editor may have put a byte order mark first.
        let bytes = bytes.strip_prefix(&[0xEF_u8, 0xBB, 0xBF][..]).unwrap_or(bytes);
        let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| LinkError::Protocol(format!("not a link file ({e})")))?;
        // The version first: a later version may hold other fields.
        let Some(version) = value.get("craftLink").and_then(serde_json::Value::as_u64) else {
            return Err(LinkError::Protocol("not a link file (it has no \"craftLink\" version)".to_owned()));
        };
        if version != u64::from(LINK_FILE_VERSION) {
            return Err(LinkError::Protocol(format!("link file version {version}, this application reads version {LINK_FILE_VERSION}")));
        }
        let link: Self = serde_json::from_value(value).map_err(|e| LinkError::Protocol(format!("not a link file ({e})")))?;
        if link.project.is_empty() {
            return Err(LinkError::Protocol("the link file names no project".to_owned()));
        }
        if link.target.is_empty() {
            return Err(LinkError::Protocol(format!("the link file names no {}", link.app.target_noun())));
        }
        Ok(link)
    }

    /// Write the link file to `path` as pretty JSON. It is written whole: to a temporary file in
    /// the same folder, which then takes the place of `path`, so a reader never sees half a file.
    pub fn write(&self, path: &Path) -> Result<(), LinkError> {
        let mut text = serde_json::to_vec_pretty(self).map_err(|e| write_error(path, &e))?;
        text.push(b'\n');
        write_whole(path, &text).map_err(|e| write_error(path, &e))
    }

    /// A link to `target` (named `name`) of `project`, for a link file that will be at
    /// `link_file`. The project is stored relative to the link file's folder (with `/`, climbing
    /// with `..` where needed) when the two are in one tree: on the same disk and, on a plain Unix
    /// root, under the same top folder. Else it is stored absolute. No file is looked at.
    pub fn new_for(app: App, project: &Path, link_file: &Path, target: &str, name: &str) -> Self {
        let project = absolute(project);
        let stored = relative_to(&project, &folder_of(link_file)).unwrap_or_else(|| project.to_string_lossy().into_owned());
        Self { craft_link: LINK_FILE_VERSION, app, project: stored, target: target.to_owned(), name: name.to_owned() }
    }

    /// Absolute path of the project, for this link read from `link_file`: `project` joined onto
    /// the link file's folder, with `.` and `..` resolved by name alone (the file may be offline,
    /// so nothing is looked up on disk).
    pub fn project_path(&self, link_file: &Path) -> PathBuf {
        let project = Path::new(&self.project);
        if project.is_absolute() {
            return clean(project);
        }
        clean(&folder_of(link_file).join(project))
    }
}

/// Whether `path` is named as a link file: its extension is `craftlink`, in any case.
pub fn is_link_file(path: &Path) -> bool {
    path.extension().is_some_and(|x| x.eq_ignore_ascii_case(LINK_EXTENSION))
}

/// Size and modification time of the file at `path`, or None when it is missing (or cannot be
/// looked at). A modification time before 1970, or one the platform does not give, counts as 0.
pub fn stamp_of(path: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok()?;
    let since_epoch = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
    let mtime_ns = since_epoch.map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX));
    Some(Stamp { size: meta.len(), mtime_ns })
}

/// The file name of a new link to the target named `target_name` of `project`:
/// `<project stem> - <target name>.craftlink`. Characters a file name cannot hold on some
/// platform (`/ \ : * ? " < > |` and control characters) become `_`.
pub fn file_name_for(project: &Path, target_name: &str) -> String {
    let stem = project.file_stem().map(|s| name_part(&s.to_string_lossy())).unwrap_or_default();
    let target = name_part(target_name);
    let mut name = match (stem.is_empty(), target.is_empty()) {
        (false, false) => format!("{stem} - {target}"),
        (false, true) => stem,
        (true, false) => target,
        (true, true) => "Link".to_owned(),
    };
    // A file name is at most 255 bytes on the usual file systems; `pop` takes whole characters.
    while name.len() > MAX_NAME_BYTES {
        name.pop();
    }
    let name = name.trim_end();
    // A leading dot would hide the file.
    let name = match name.strip_prefix('.') {
        Some(rest) => format!("_{rest}"),
        None => name.to_owned(),
    };
    format!("{name}.{LINK_EXTENSION}")
}

/// `text` as a piece of a file name: forbidden characters replaced by `_`, no space at the ends.
fn name_part(text: &str) -> String {
    let replaced: String = text.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '_' } else { c }).collect();
    replaced.trim().to_owned()
}

fn read_error(path: &Path, e: &std::io::Error) -> LinkError {
    if e.kind() == std::io::ErrorKind::NotFound {
        LinkError::NotFound(format!("the link file {} was not found", path.display()))
    } else {
        LinkError::Io(format!("cannot read {}: {e}", path.display()))
    }
}

fn write_error(path: &Path, e: &dyn std::fmt::Display) -> LinkError {
    LinkError::Io(format!("cannot write {}: {e}", path.display()))
}

fn too_large(path: &Path) -> LinkError {
    LinkError::Protocol(format!("{} is not a link file (it is larger than {} KiB)", path.display(), MAX_LINK_FILE / 1024))
}

/// A new, empty temporary file next to `path`, and its path. The name is unique to this process
/// and this write and the file is created exclusively, so nothing already at that name is opened
/// or followed.
fn create_temp(path: &Path) -> std::io::Result<(std::fs::File, PathBuf)> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    // The web has no process ids (asking for one panics there), and no files to write either.
    let process = if cfg!(target_arch = "wasm32") { 0 } else { std::process::id() };
    let mut last = None;
    for _ in 0..16 {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_file_name(format!(".craftlink-{process}-{n}.tmp"));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(f) => return Ok((f, tmp)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("no free temporary file name")))
}

/// Write `data` to `path` whole: to a temporary file next to it, flushed to disk where the volume
/// can, then renamed over `path`. A failure removes the temporary file and leaves `path` as it was.
fn write_whole(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let (mut file, tmp) = create_temp(path)?;
    let written = file.write_all(data);
    // Asked for, not required: on macOS this is a full flush of the disk, which some volumes (a
    // network share) refuse. The rename is what keeps a reader from seeing half a file.
    let _ = file.sync_all();
    // Closed before the rename (Windows cannot rename an open file).
    drop(file);
    if let Err(e) = written.and_then(|()| std::fs::rename(&tmp, path)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// `path` with `.` and `..` resolved by name alone (no file is looked at). `..` at the root stays
/// at the root; `..` at the start of a relative path is kept.
fn clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                Some(Component::RootDir | Component::Prefix(_)) => {}
                _ => out.push(".."),
            },
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// `path` made absolute (a relative one is taken from the working folder) and cleaned.
fn absolute(path: &Path) -> PathBuf {
    clean(&std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()))
}

/// The folder the link file at `link_file` is in, absolute and cleaned.
fn folder_of(link_file: &Path) -> PathBuf {
    let link_file = absolute(link_file);
    let folder = link_file.parent().map(Path::to_path_buf);
    folder.unwrap_or(link_file)
}

/// How many leading parts of an absolute path name the disk it is on: a Windows drive or share
/// with its root, `/Volumes/<name>` (a disk on macOS), else the root alone.
fn volume_len(parts: &[Component<'_>]) -> usize {
    let mut rest = parts.iter();
    match rest.next() {
        Some(Component::Prefix(_)) => {
            if matches!(rest.next(), Some(Component::RootDir)) {
                2
            } else {
                1
            }
        }
        Some(Component::RootDir) => match (rest.next(), rest.next()) {
            (Some(Component::Normal(first)), Some(Component::Normal(_))) if first.to_str() == Some("Volumes") => 3,
            _ => 1,
        },
        _ => 0,
    }
}

/// `target` as a path relative to the folder `base`, with `/` between its parts, when the two are
/// in one tree: on the same disk and, on a plain Unix root, under the same top folder (from
/// `/Users/a` to `/tmp/b` an absolute path is the sturdier one). None when they are not, so the
/// caller stores the absolute path. Both must be absolute and cleaned.
fn relative_to(target: &Path, base: &Path) -> Option<String> {
    if !target.is_absolute() || !base.is_absolute() {
        return None;
    }
    let target: Vec<Component<'_>> = target.components().collect();
    let base: Vec<Component<'_>> = base.components().collect();
    let volume = volume_len(&target);
    if volume == 0 || volume != volume_len(&base) {
        return None;
    }
    let common = target.iter().zip(base.iter()).take_while(|(a, b)| a == b).count();
    if common < volume {
        return None;
    }
    // Only the bare root `/` in common: not one tree.
    if volume == 1 && common == 1 {
        return None;
    }
    // Up out of what is left of the base, then down what is left of the target.
    let up = base.iter().skip(common).map(|_| "..".to_owned());
    let down = target.iter().skip(common).map(|part| part.as_os_str().to_string_lossy().into_owned());
    let parts: Vec<String> = up.chain(down).collect();
    if parts.is_empty() {
        return Some(".".to_owned());
    }
    Some(parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own under the system's temporary folder, removed when dropped.
    struct TempFolder(PathBuf);

    impl TempFolder {
        fn new(name: &str) -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("craft-link-linkfile-{}-{n}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempFolder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn sample() -> LinkFile {
        LinkFile { craft_link: 1, app: App::Effectcraft, project: "../Graphics/intro.ecproj".to_owned(), target: "12".to_owned(), name: "Intro".to_owned() }
    }

    #[test]
    fn a_written_link_file_reads_back_the_same() {
        let dir = TempFolder::new("round-trip");
        let path = dir.path().join("Intro.craftlink");
        let link = sample();
        link.write(&path).unwrap();
        assert_eq!(LinkFile::read(&path).unwrap(), link);
        // The field names of the contract, as any JSON reader sees them.
        let value: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(value, serde_json::json!({"craftLink": 1, "app": "effectcraft", "project": "../Graphics/intro.ecproj", "target": "12", "name": "Intro"}));
    }

    #[test]
    fn writing_again_replaces_the_file_and_leaves_no_temporary_file() {
        let dir = TempFolder::new("rewrite");
        let path = dir.path().join("Intro.craftlink");
        sample().write(&path).unwrap();
        let second = LinkFile { target: "40".to_owned(), name: "Outro".to_owned(), ..sample() };
        second.write(&path).unwrap();
        assert_eq!(LinkFile::read(&path).unwrap(), second);
        let names: Vec<String> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["Intro.craftlink"]);
    }

    #[test]
    fn writing_into_a_missing_folder_fails_and_says_where() {
        let dir = TempFolder::new("no-folder");
        let path = dir.path().join("missing").join("Intro.craftlink");
        let Err(LinkError::Io(message)) = sample().write(&path) else { panic!("writing into a missing folder must fail") };
        assert!(message.contains("Intro.craftlink"), "{message}");
    }

    #[test]
    fn the_project_is_relative_when_it_is_in_the_same_tree() {
        let dir = TempFolder::new("same-tree");
        let link_path = dir.path().join("Edit").join("Intro.craftlink");
        let project = dir.path().join("Graphics").join("intro.ecproj");
        let link = LinkFile::new_for(App::Effectcraft, &project, &link_path, "12", "Intro");
        assert_eq!(link.project, "../Graphics/intro.ecproj");
        assert_eq!(link.project_path(&link_path), project);
        assert_eq!((link.craft_link, link.app, link.target.as_str(), link.name.as_str()), (1, App::Effectcraft, "12", "Intro"));

        // Next to the link file and below it: no climbing.
        let beside = LinkFile::new_for(App::Filmcraft, &dir.path().join("Edit").join("cut.fcproj"), &link_path, "3", "Cut");
        assert_eq!(beside.project, "cut.fcproj");
        let below = LinkFile::new_for(App::Filmcraft, &dir.path().join("Edit").join("Old").join("cut.fcproj"), &link_path, "3", "Cut");
        assert_eq!(below.project, "Old/cut.fcproj");
        assert_eq!(below.project_path(&link_path), dir.path().join("Edit").join("Old").join("cut.fcproj"));
    }

    #[test]
    fn a_moved_tree_still_finds_its_project() {
        let made = std::env::temp_dir().join("a");
        let link_path = made.join("Edit").join("Intro.craftlink");
        let link = LinkFile::new_for(App::Effectcraft, &made.join("Graphics").join("intro.ecproj"), &link_path, "12", "Intro");
        let moved = std::env::temp_dir().join("elsewhere").join("b");
        assert_eq!(link.project_path(&moved.join("Edit").join("Intro.craftlink")), moved.join("Graphics").join("intro.ecproj"));
    }

    #[cfg(not(windows))]
    #[test]
    fn the_project_is_absolute_when_it_is_on_another_root() {
        // Another disk.
        let project = Path::new("/Volumes/Disk B/Graphics/intro.ecproj");
        let link_path = Path::new("/Volumes/Disk A/Edit/Intro.craftlink");
        let link = LinkFile::new_for(App::Effectcraft, project, link_path, "12", "Intro");
        assert_eq!(link.project, "/Volumes/Disk B/Graphics/intro.ecproj");
        assert_eq!(link.project_path(link_path), project);

        // A disk and the startup disk, both ways.
        let home = Path::new("/Users/someone/Edit/Intro.craftlink");
        assert_eq!(LinkFile::new_for(App::Effectcraft, project, home, "12", "Intro").project, "/Volumes/Disk B/Graphics/intro.ecproj");
        let on_startup_disk = LinkFile::new_for(App::Effectcraft, Path::new("/Users/someone/intro.ecproj"), link_path, "12", "Intro");
        assert_eq!(on_startup_disk.project, "/Users/someone/intro.ecproj");

        // Nothing in common but the root.
        let elsewhere = LinkFile::new_for(App::Effectcraft, Path::new("/opt/shared/intro.ecproj"), home, "12", "Intro");
        assert_eq!(elsewhere.project, "/opt/shared/intro.ecproj");

        // The same disk is one tree, whatever its folders.
        let same_disk = LinkFile::new_for(App::Effectcraft, Path::new("/Volumes/Disk A/Graphics/intro.ecproj"), link_path, "12", "Intro");
        assert_eq!(same_disk.project, "../Graphics/intro.ecproj");
        assert_eq!(same_disk.project_path(link_path), Path::new("/Volumes/Disk A/Graphics/intro.ecproj"));
    }

    #[cfg(windows)]
    #[test]
    fn the_project_is_absolute_when_it_is_on_another_root() {
        let project = Path::new(r"D:\Graphics\intro.ecproj");
        let link_path = Path::new(r"C:\Edit\Intro.craftlink");
        let link = LinkFile::new_for(App::Effectcraft, project, link_path, "12", "Intro");
        assert!(Path::new(&link.project).is_absolute(), "{}", link.project);
        assert_eq!(link.project_path(link_path), project);

        // The same drive is one tree, written with forward slashes.
        let same_drive = LinkFile::new_for(App::Effectcraft, Path::new(r"C:\Graphics\intro.ecproj"), link_path, "12", "Intro");
        assert_eq!(same_drive.project, "../Graphics/intro.ecproj");
        assert_eq!(same_drive.project_path(link_path), Path::new(r"C:\Graphics\intro.ecproj"));
    }

    #[test]
    fn the_project_path_is_cleaned_without_looking_at_the_disk() {
        // Nothing of this exists: the path is worked out by name.
        let root = std::env::temp_dir().join("craft-link-linkfile-nothing-here");
        let link_path = root.join("Edit").join("Intro.craftlink");
        let link = LinkFile { project: "./../Graphics/old/../intro.ecproj".to_owned(), ..sample() };
        assert_eq!(link.project_path(&link_path), root.join("Graphics").join("intro.ecproj"));

        let absolute_project = root.join("Graphics").join("sub").join("..").join("intro.ecproj");
        let link = LinkFile { project: absolute_project.to_string_lossy().into_owned(), ..sample() };
        assert_eq!(link.project_path(&link_path), root.join("Graphics").join("intro.ecproj"));
    }

    #[test]
    fn another_version_is_refused() {
        let dir = TempFolder::new("version");
        let path = dir.path().join("Later.craftlink");
        std::fs::write(&path, r#"{"craftLink":2,"app":"effectcraft","project":"a.ecproj","target":"1","name":"A","more":true}"#).unwrap();
        let Err(LinkError::Protocol(message)) = LinkFile::read(&path) else { panic!("version 2 must be refused") };
        assert!(message.contains("version 2"), "{message}");

        // The same file as version 1 is read: a field this version does not know is no reason to refuse.
        std::fs::write(&path, r#"{"craftLink":1,"app":"effectcraft","project":"a.ecproj","target":"1","name":"A","more":true}"#).unwrap();
        assert_eq!(LinkFile::read(&path).unwrap().project, "a.ecproj");

        std::fs::write(&path, r#"{"craftLink":0,"app":"effectcraft","project":"a.ecproj","target":"1","name":"A"}"#).unwrap();
        assert!(matches!(LinkFile::read(&path), Err(LinkError::Protocol(_))));
    }

    #[test]
    fn what_is_not_a_link_file_is_refused() {
        let dir = TempFolder::new("not-a-link");
        let path = dir.path().join("Broken.craftlink");
        for text in [
            "",
            "not json",
            "[1]",
            r#"{"app":"effectcraft","project":"a.ecproj","target":"1","name":"A"}"#,
            r#"{"craftLink":1,"app":"someoneelse","project":"a.ecproj","target":"1","name":"A"}"#,
            r#"{"craftLink":1,"app":"effectcraft","project":"","target":"1","name":"A"}"#,
            r#"{"craftLink":1,"app":"effectcraft","project":"a.ecproj","target":"","name":"A"}"#,
            r#"{"craftLink":1,"app":"effectcraft","target":"1","name":"A"}"#,
        ] {
            std::fs::write(&path, text).unwrap();
            assert!(matches!(LinkFile::read(&path), Err(LinkError::Protocol(_))), "{text}");
        }
        assert!(matches!(LinkFile::read(&dir.path().join("Missing.craftlink")), Err(LinkError::NotFound(_))));
        // A folder named like a link file.
        let folder = dir.path().join("Folder.craftlink");
        std::fs::create_dir_all(&folder).unwrap();
        assert!(matches!(LinkFile::read(&folder), Err(LinkError::Io(_))));
    }

    #[test]
    fn a_file_over_the_size_limit_is_refused() {
        let dir = TempFolder::new("oversize");
        let path = dir.path().join("Big.craftlink");
        // Good JSON either way (spaces after it), so only the size differs.
        let mut bytes = serde_json::to_vec(&sample()).unwrap();
        bytes.resize(usize::try_from(MAX_LINK_FILE).unwrap(), b' ');
        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(LinkFile::read(&path).unwrap(), sample());
        bytes.push(b' ');
        std::fs::write(&path, &bytes).unwrap();
        assert!(matches!(LinkFile::read(&path), Err(LinkError::Protocol(_))));
    }

    #[test]
    fn odd_characters_in_names_survive() {
        let dir = TempFolder::new("odd names");
        let folder = dir.path().join("Ünïcode & spaces (v2) [final]");
        std::fs::create_dir_all(&folder).unwrap();
        let link_path = folder.join("Intro — 日本語 #2 100%, it's 'done'.craftlink");
        let project = dir.path().join("Grafik é'").join("títol 日本 #1 {a}+b=c;.ecproj");
        let name = "Title \"quoted\" \\ back/slash\nnew line \u{1F3AC}";
        let link = LinkFile::new_for(App::Effectcraft, &project, &link_path, "12", name);
        link.write(&link_path).unwrap();
        let back = LinkFile::read(&link_path).unwrap();
        assert_eq!(back, link);
        assert_eq!(back.name, name);
        assert_eq!(back.project, "../Grafik é'/títol 日本 #1 {a}+b=c;.ecproj");
        assert_eq!(back.project_path(&link_path), project);
    }

    #[test]
    fn a_byte_order_mark_is_read_past() {
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend(serde_json::to_vec(&sample()).unwrap());
        assert_eq!(LinkFile::parse(&bytes).unwrap(), sample());
    }

    #[test]
    fn a_link_file_is_known_by_its_extension_in_any_case() {
        assert!(is_link_file(Path::new("/a/Intro.craftlink")));
        assert!(is_link_file(Path::new("Intro.CraftLink")));
        assert!(is_link_file(Path::new("Intro.v2.CRAFTLINK")));
        assert!(!is_link_file(Path::new("Intro.ecproj")));
        assert!(!is_link_file(Path::new("craftlink")));
        assert!(!is_link_file(Path::new("Intro.craftlink.bak")));
    }

    #[test]
    fn the_stamp_follows_the_file() {
        let dir = TempFolder::new("stamp");
        let path = dir.path().join("intro.ecproj");
        assert_eq!(stamp_of(&path), None);
        std::fs::write(&path, b"one").unwrap();
        let first = stamp_of(&path).unwrap();
        assert_eq!(first.size, 3);
        assert!(first.mtime_ns > 0);
        assert_eq!(stamp_of(&path), Some(first));
        std::fs::write(&path, b"a longer save").unwrap();
        let second = stamp_of(&path).unwrap();
        assert_ne!(second, first);
        assert!(second.mtime_ns >= first.mtime_ns);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(stamp_of(&path), None);
    }

    #[test]
    fn a_file_name_holds_no_character_a_file_name_cannot() {
        assert_eq!(file_name_for(Path::new("/work/Graphics/intro.ecproj"), "Lower Third"), "intro - Lower Third.craftlink");
        let odd = file_name_for(Path::new("intro.v2.ecproj"), " Title: \"A/B\" <1>|2*3? \\ \t\n");
        assert!(odd.starts_with("intro.v2 - Title"), "{odd}");
        assert!(is_link_file(Path::new(&odd)));
        assert!(!odd.contains(|c: char| c.is_control() || "/\\:*?\"<>|".contains(c)), "{odd}");
        assert_eq!(Path::new(&odd).file_name().and_then(|n| n.to_str()), Some(odd.as_str()));
        // Other scripts stay as they are.
        assert_eq!(file_name_for(Path::new("映像.ecproj"), "タイトル é"), "映像 - タイトル é.craftlink");
    }

    #[test]
    fn a_file_name_is_never_empty_hidden_or_too_long() {
        assert_eq!(file_name_for(Path::new("intro.ecproj"), ""), "intro.craftlink");
        assert_eq!(file_name_for(Path::new(""), "Intro"), "Intro.craftlink");
        assert!(!file_name_for(Path::new(""), "  ").starts_with('.'));
        assert!(!file_name_for(Path::new(".hidden.ecproj"), "Intro").starts_with('.'));
        // Cut between characters, never inside one.
        let long = file_name_for(Path::new("intro.ecproj"), &"日本語é".repeat(200));
        assert!(long.len() <= 255, "{}", long.len());
        assert!(long.starts_with("intro - 日本語é"));
        assert!(is_link_file(Path::new(&long)));
    }
}
