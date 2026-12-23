use std::collections::BTreeMap;
use std::sync::Arc;

use super::ItemId;

/// Which version of its file a footage item's values come from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRead {
    /// The file that was read: the entry counts only while this is the item's path.
    pub path: String,
    /// The file's size and modification time when the values were read from it.
    pub stamp: Option<(u64, u128)>,
    /// A later version the item could not take (unreadable, blocked, another picture clock): it
    /// is not tried again until the file changes.
    pub refused: Option<(u64, u128)>,
}

/// The file versions the footage items of one project state were read from.
///
/// As with [`super::CompIds`], the table lives in the project value, so every state of the history
/// has the stamps its values came with. It is not saved, it is no part of the content (equality
/// ignores it) and it prints the same whatever it holds.
#[derive(Clone, Default)]
pub struct FileReads(Arc<BTreeMap<ItemId, FileRead>>);

impl PartialEq for FileReads {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for FileReads {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FileReads")
    }
}

impl FileReads {
    /// The entry of `item`, when it was read from `path`.
    pub fn get(&self, item: ItemId, path: &str) -> Option<&FileRead> {
        self.0.get(&item).filter(|read| read.path == path)
    }

    pub fn set(&mut self, item: ItemId, read: FileRead) {
        Arc::make_mut(&mut self.0).insert(item, read);
    }

    /// Give `item` what `from` has of it.
    pub fn take_from(&mut self, item: ItemId, from: &Self) {
        match from.0.get(&item) {
            Some(read) => self.set(item, read.clone()),
            None => {
                Arc::make_mut(&mut self.0).remove(&item);
            }
        }
    }
}
