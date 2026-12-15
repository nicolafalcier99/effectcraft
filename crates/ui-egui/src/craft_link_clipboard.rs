//! Craft Link on the system clipboard: compositions copied as `.craftlink` FILES (Finder and
//! FilmCraft paste them), and the files another application copied, read back for a paste.
//!
//! The clipboard sits behind [`FileClipboard`] so tests never touch the real one:
//! [`SystemClipboard`] is the system's (desktop only), [`FakeClipboard`] keeps the list in memory.
//! The engine writes the link files (`link.copyComposition`); this module only moves their paths.

use std::path::PathBuf;

use serde_json::Value;

/// A clipboard that holds a list of files.
pub trait FileClipboard {
    /// Put `paths` on the clipboard as files (what Finder's Copy does), replacing what was there.
    fn put_files(&mut self, paths: &[PathBuf]) -> Result<(), String>;
    /// The files on the clipboard; an empty list when it holds none (or holds something else).
    fn files(&mut self) -> Result<Vec<PathBuf>, String>;
}

/// The system clipboard, through `arboard`. Opened on each use: nothing is held between copies.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClipboard;

#[cfg(not(target_arch = "wasm32"))]
impl SystemClipboard {
    fn open() -> Result<arboard::Clipboard, String> {
        arboard::Clipboard::new().map_err(|e| format!("cannot open the clipboard: {e}"))
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl FileClipboard for SystemClipboard {
    fn put_files(&mut self, paths: &[PathBuf]) -> Result<(), String> {
        if paths.is_empty() {
            return Err("there are no files to copy".to_string());
        }
        Self::open()?.set().file_list(paths).map_err(|e| format!("cannot copy the files to the clipboard: {e}"))
    }

    fn files(&mut self) -> Result<Vec<PathBuf>, String> {
        match Self::open()?.get().file_list() {
            Ok(paths) => Ok(paths),
            // Text, a picture or nothing at all: no files, not an error.
            Err(arboard::Error::ContentNotAvailable) => Ok(Vec::new()),
            Err(e) => Err(format!("cannot read the clipboard: {e}")),
        }
    }
}

/// The engine command that writes the link files of compositions to copy (its answer's `files`).
pub const COPY_COMMAND: &str = "link.copyComposition";

/// No file clipboard: the web app cannot put files on the system clipboard, and says so.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoFileClipboard;

impl FileClipboard for NoFileClipboard {
    fn put_files(&mut self, _: &[PathBuf]) -> Result<(), String> {
        Err("Copy as Craft Link needs the desktop app: the web app cannot copy files".to_string())
    }

    fn files(&mut self) -> Result<Vec<PathBuf>, String> {
        Ok(Vec::new())
    }
}

/// The clipboard the app copies Craft Link files to: the system's on desktop, none on the web.
/// Test builds get one in memory, so no test touches the real clipboard.
pub fn app_clipboard() -> Box<dyn FileClipboard> {
    #[cfg(any(test, feature = "test-support"))]
    {
        Box::new(FakeClipboard::default())
    }
    #[cfg(all(not(any(test, feature = "test-support")), not(target_arch = "wasm32")))]
    {
        Box::new(SystemClipboard)
    }
    #[cfg(all(not(any(test, feature = "test-support")), target_arch = "wasm32"))]
    {
        Box::new(NoFileClipboard)
    }
}

/// A clipboard in memory, for tests. `fail` makes every call answer that error.
#[derive(Debug, Default, Clone)]
pub struct FakeClipboard {
    pub paths: Vec<PathBuf>,
    pub fail: Option<String>,
    /// How many times `put_files` succeeded.
    pub puts: usize,
}

impl FileClipboard for FakeClipboard {
    fn put_files(&mut self, paths: &[PathBuf]) -> Result<(), String> {
        if let Some(e) = &self.fail {
            return Err(e.clone());
        }
        if paths.is_empty() {
            return Err("there are no files to copy".to_string());
        }
        self.paths = paths.to_vec();
        self.puts += 1;
        Ok(())
    }

    fn files(&mut self) -> Result<Vec<PathBuf>, String> {
        match &self.fail {
            Some(e) => Err(e.clone()),
            None => Ok(self.paths.clone()),
        }
    }
}

/// Whether `path` names a Craft Link file (`.craftlink`, any case).
pub fn is_link_file(path: &std::path::Path) -> bool {
    path.extension().and_then(std::ffi::OsStr::to_str).is_some_and(|e| e.eq_ignore_ascii_case("craftlink"))
}

/// The paths of a `link.copyComposition` answer (`{"files": [..]}`).
pub fn paths_of(answer: &Value) -> Vec<PathBuf> {
    answer.get("files").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(PathBuf::from).collect()
}

/// Put the files of a `link.copyComposition` answer on `clipboard`; the toast line to show.
pub fn put_answer(clipboard: &mut dyn FileClipboard, answer: &Value) -> Result<String, String> {
    let paths = paths_of(answer);
    if paths.is_empty() {
        return Err("there are no files to copy".to_string());
    }
    clipboard.put_files(&paths)?;
    let n = paths.len();
    let line = match paths.first().filter(|_| n == 1) {
        Some(one) => {
            let name = one.file_stem().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
            format!("Copied “{name}” as Craft Link: paste it in FilmCraft")
        }
        None => format!("Copied {n} compositions as Craft Link: paste them in FilmCraft"),
    };
    // FilmCraft reads the saved project: say so when this one has changes it will not see yet.
    let unsaved = answer.get("unsavedChanges").and_then(Value::as_bool).unwrap_or(false);
    Ok(if unsaved { format!("{line}. Save the project: FilmCraft shows the saved version") } else { line })
}

/// The files on `clipboard` split for a paste: the Craft Link files, then every other file.
pub fn clipboard_files(clipboard: &mut dyn FileClipboard) -> Result<(Vec<PathBuf>, Vec<PathBuf>), String> {
    Ok(clipboard.files()?.into_iter().partition(|p| is_link_file(p)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_answer_puts_its_files_on_the_clipboard() {
        let mut c = FakeClipboard::default();
        let toast = put_answer(&mut c, &json!({"files": ["/p/Craft Link/A - Main.craftlink", "/p/Craft Link/A - Intro.craftlink"]})).unwrap();
        assert_eq!(c.paths, [PathBuf::from("/p/Craft Link/A - Main.craftlink"), PathBuf::from("/p/Craft Link/A - Intro.craftlink")]);
        assert_eq!(c.puts, 1);
        assert!(toast.contains("2 compositions"));
        let one = put_answer(&mut c, &json!({"files": ["/p/Craft Link/A - Main.craftlink"]})).unwrap();
        assert!(one.contains("A - Main"));
        let unsaved = put_answer(&mut c, &json!({"files": ["/p/Craft Link/A - Main.craftlink"], "unsavedChanges": true})).unwrap();
        assert!(unsaved.contains("Save the project") && !one.contains("Save the project"), "{unsaved}");
        assert_eq!(c.paths.len(), 1);
    }

    #[test]
    fn nothing_to_copy_or_a_failing_clipboard_is_an_error_and_keeps_the_clipboard() {
        let mut c = FakeClipboard { paths: vec![PathBuf::from("/old.txt")], ..FakeClipboard::default() };
        assert!(put_answer(&mut c, &json!({"files": []})).is_err());
        assert!(put_answer(&mut c, &json!({})).is_err());
        assert_eq!(c.paths, [PathBuf::from("/old.txt")]);
        c.fail = Some("busy".into());
        assert_eq!(put_answer(&mut c, &json!({"files": ["/a.craftlink"]})), Err("busy".to_string()));
        assert!(clipboard_files(&mut c).is_err());
        assert_eq!(c.puts, 0);
    }

    #[test]
    fn the_web_clipboard_refuses_to_copy_instead_of_pretending() {
        assert!(put_answer(&mut NoFileClipboard, &json!({"files": ["/a.craftlink"]})).is_err());
    }

    #[test]
    fn a_paste_splits_link_files_from_other_files() {
        let mut c = FakeClipboard {
            paths: vec![PathBuf::from("/a/X.CraftLink"), PathBuf::from("/a/clip.mov"), PathBuf::from("/a/Y.craftlink")],
            ..FakeClipboard::default()
        };
        let (links, other) = clipboard_files(&mut c).unwrap();
        assert_eq!(links, [PathBuf::from("/a/X.CraftLink"), PathBuf::from("/a/Y.craftlink")]);
        assert_eq!(other, [PathBuf::from("/a/clip.mov")]);
        assert_eq!(clipboard_files(&mut FakeClipboard::default()).unwrap(), (vec![], vec![]));
    }
}
