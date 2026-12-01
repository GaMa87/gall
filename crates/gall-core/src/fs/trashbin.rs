//! The trash as Gall shows it (sidebar › Trash): what is in it, where it came from,
//! and Restore / Delete permanently / Empty. The Windows Recycle Bin is not a folder
//! Gall can list, so this goes through the `trash` crate on every platform.

use crate::error::{CoreError, Result};
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashEntry {
    /// Opaque id for restore / delete (the item's path in the trash).
    pub id: String,
    pub name: String,
    /// Where it was deleted from (the folder it goes back to).
    pub original_parent: String,
    /// Unix seconds.
    pub deleted: i64,
    pub is_dir: bool,
    /// Bytes; for a folder everything inside it.
    pub size: u64,
}

#[cfg(any(
    target_os = "windows",
    all(
        unix,
        not(target_os = "macos"),
        not(target_os = "ios"),
        not(target_os = "android")
    )
))]
mod imp {
    use super::*;
    use crate::fs::ops::{list_trash, list_trash_items, restore_trash_items, with_trash};
    use std::path::{Path, PathBuf};
    use trash::os_limited;

    /// Where the item's content lies: Windows `C:\$Recycle.Bin\<SID>\$R…` is the id
    /// itself; freedesktop ids are `Trash/info/<x>.trashinfo`, content `Trash/files/<x>`.
    fn stored_path(item: &trash::TrashItem) -> PathBuf {
        let id = PathBuf::from(&item.id);
        if cfg!(windows) {
            return id;
        }
        match (id.parent().and_then(Path::parent), id.file_stem()) {
            (Some(trash_dir), Some(stem)) => trash_dir.join("files").join(stem),
            _ => id,
        }
    }

    /// The item's id for the UI, one per item: its path in the trash, or, on Unix when
    /// that is not valid UTF-8, `bytes:` and the path's bytes in hex (a lossy string
    /// would give two such items the same id). Trash paths are absolute, so the prefix
    /// never clashes with a real path.
    fn item_id(item: &trash::TrashItem) -> String {
        #[cfg(unix)]
        if item.id.to_str().is_none() {
            use std::os::unix::ffi::OsStrExt;
            let hex: String = item
                .id
                .as_bytes()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            return format!("bytes:{hex}");
        }
        item.id.to_string_lossy().into_owned()
    }

    fn entry(item: &trash::TrashItem) -> TrashEntry {
        let stored = stored_path(item);
        let meta = std::fs::symlink_metadata(&stored).ok();
        let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
        let size = if is_dir {
            walkdir::WalkDir::new(&stored)
                .follow_links(false)
                .into_iter()
                .flatten()
                .filter_map(|e| e.metadata().ok())
                .filter(|m| m.is_file())
                .map(|m| m.len())
                .sum()
        } else {
            meta.map(|m| m.len()).unwrap_or(0)
        };
        TrashEntry {
            id: item_id(item),
            name: item.name.to_string_lossy().into_owned(),
            original_parent: item.original_parent.to_string_lossy().into_owned(),
            deleted: item.time_deleted,
            is_dir,
            size,
        }
    }

    fn entries(items: &[trash::TrashItem]) -> Vec<TrashEntry> {
        let mut out: Vec<TrashEntry> = items.iter().map(entry).collect();
        out.sort_by(|a, b| b.deleted.cmp(&a.deleted).then_with(|| a.name.cmp(&b.name)));
        out
    }

    pub fn list() -> Result<Vec<TrashEntry>> {
        Ok(entries(&list_trash()?))
    }

    /// The items on local drives, when other mounts could delay the full listing.
    pub fn list_local() -> Option<Vec<TrashEntry>> {
        #[cfg(not(windows))]
        {
            let (items, left_out) = crate::fs::trashnear::local_items();
            left_out.then(|| entries(&items))
        }
        #[cfg(windows)]
        None
    }

    /// The trash items with these ids (still in the trash).
    fn pick(ids: &[String]) -> Result<Vec<trash::TrashItem>> {
        let among = |items: Vec<trash::TrashItem>| -> Vec<trash::TrashItem> {
            items
                .into_iter()
                .filter(|i| ids.contains(&item_id(i)))
                .collect()
        };
        // Items on local drives do not wait for the other mounts.
        #[cfg(not(windows))]
        {
            let local = among(crate::fs::trashnear::local_items().0);
            if local.len() == ids.len() {
                return Ok(local);
            }
        }
        let picked = among(list_trash()?);
        if picked.is_empty() && !ids.is_empty() {
            return Err(CoreError::Trash(
                "the items are no longer in the trash".into(),
            ));
        }
        Ok(picked)
    }

    pub fn restore(ids: &[String]) -> Result<()> {
        let items = pick(ids)?;
        // Say which item could not go back, not the crate's debug text.
        let r = std::thread::Builder::new()
            .name("trash".into())
            .spawn(move || restore_trash_items(items))
            .map_err(|e| CoreError::Trash(e.to_string()))?
            .join()
            .map_err(|_| CoreError::Trash("restoring failed".into()))?;
        match r {
            Ok(()) => Ok(()),
            Err(trash::Error::RestoreCollision { path, .. }) => Err(CoreError::Trash(format!(
                "“{}” already exists in {}; rename or move it first",
                path.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                path.parent()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default()
            ))),
            Err(trash::Error::RestoreTwins { path, .. }) => Err(CoreError::Trash(format!(
                "several selected items would go back to {}; restore them one at a time",
                path.display()
            ))),
            Err(e) => Err(CoreError::Trash(e.to_string())),
        }
    }

    pub fn purge(ids: &[String]) -> Result<()> {
        let items = pick(ids)?;
        with_trash(move || os_limited::purge_all(items))
    }

    pub fn empty() -> Result<()> {
        let items = list_trash_items()?;
        with_trash(move || os_limited::purge_all(items))
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use crate::fs::mactrash::{items, purge as purge_items, restore as restore_items, Item};

    fn id(i: &Item) -> String {
        i.trashed.to_string_lossy().into_owned()
    }

    fn entry(i: &Item) -> TrashEntry {
        let meta = std::fs::symlink_metadata(&i.trashed).ok();
        let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
        let size = if is_dir {
            walkdir::WalkDir::new(&i.trashed)
                .follow_links(false)
                .into_iter()
                .flatten()
                .filter_map(|e| e.metadata().ok())
                .filter(|m| m.is_file())
                .map(|m| m.len())
                .sum()
        } else {
            meta.map(|m| m.len()).unwrap_or(0)
        };
        TrashEntry {
            id: id(i),
            name: i
                .original
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            original_parent: i
                .original
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
            deleted: i.time_ms.div_euclid(1000),
            is_dir,
            size,
        }
    }

    fn pick(ids: &[String]) -> Result<Vec<Item>> {
        let picked: Vec<Item> = items()
            .into_iter()
            .filter(|i| ids.contains(&id(i)))
            .collect();
        if picked.is_empty() && !ids.is_empty() {
            return Err(CoreError::Trash(
                "the items are no longer in the trash".into(),
            ));
        }
        Ok(picked)
    }

    pub fn list_local() -> Option<Vec<TrashEntry>> {
        None
    }

    pub fn list() -> Result<Vec<TrashEntry>> {
        let mut out: Vec<TrashEntry> = items().iter().map(entry).collect();
        out.sort_by(|a, b| b.deleted.cmp(&a.deleted).then_with(|| a.name.cmp(&b.name)));
        Ok(out)
    }
    pub fn restore(ids: &[String]) -> Result<()> {
        restore_items(pick(ids)?)
    }
    pub fn purge(ids: &[String]) -> Result<()> {
        purge_items(&pick(ids)?)
    }
    /// Empties what Gall put in the Trash; items other apps put there are left alone.
    pub fn empty() -> Result<()> {
        purge_items(&items())
    }
}

#[cfg(not(any(
    target_os = "windows",
    target_os = "macos",
    all(unix, not(target_os = "ios"), not(target_os = "android"))
)))]
mod imp {
    use super::*;
    fn unsupported<T>() -> Result<T> {
        Err(CoreError::Trash(
            "the trash can't be listed on this system".into(),
        ))
    }
    pub fn list() -> Result<Vec<TrashEntry>> {
        unsupported()
    }
    pub fn list_local() -> Option<Vec<TrashEntry>> {
        None
    }
    pub fn restore(_ids: &[String]) -> Result<()> {
        unsupported()
    }
    pub fn purge(_ids: &[String]) -> Result<()> {
        unsupported()
    }
    pub fn empty() -> Result<()> {
        unsupported()
    }
}

/// Everything in the trash, most recently deleted first.
pub fn list() -> Result<Vec<TrashEntry>> {
    imp::list()
}

/// A first answer without waiting for network or FUSE mounts: the items on local drives. None
/// when there is nothing to leave out (or the system lists its trash another way); then
/// [`list`] is the answer.
pub fn list_local() -> Option<Vec<TrashEntry>> {
    imp::list_local()
}

/// Puts the items back where they were deleted from.
pub fn restore(ids: &[String]) -> Result<()> {
    imp::restore(ids)
}

/// Deletes the items for good.
pub fn purge(ids: &[String]) -> Result<()> {
    imp::purge(ids)
}

/// Deletes everything in the trash for good.
pub fn empty() -> Result<()> {
    imp::empty()
}

#[cfg(test)]
mod tests {
    /// Trash a file, find it, restore it, trash it again and delete it for good.
    /// Uses the real trash, so it is ignored by default:
    /// `cargo test -p gall-core trash_round_trip -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn trash_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir
            .path()
            .join(format!("gall-trash-test-{}.txt", std::process::id()));
        std::fs::write(&f, "hello").unwrap();
        trash::delete(&f).unwrap();
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        let find = || super::list().unwrap().into_iter().find(|e| e.name == name);
        let e = find().expect("in the trash");
        println!("{e:?}");
        assert_eq!(e.size, 5);
        assert!(!e.is_dir);
        super::restore(std::slice::from_ref(&e.id)).unwrap();
        assert!(f.is_file(), "restored");
        trash::delete(&f).unwrap();
        let e = find().expect("in the trash again");
        super::purge(&[e.id]).unwrap();
        assert!(find().is_none(), "deleted for good");
    }

    /// Two trashed items whose names are not valid UTF-8 (old archives, other systems)
    /// had the same id ("�.txt"): deleting one for good deleted both.
    #[cfg(target_os = "linux")]
    #[test]
    fn items_with_non_utf8_names_are_told_apart() {
        use std::os::unix::ffi::OsStrExt;
        let dir = crate::fs::ops::test_support::test_dir();
        let a = dir.path().join(std::ffi::OsStr::from_bytes(b"\xff.txt"));
        let b = dir.path().join(std::ffi::OsStr::from_bytes(b"\xfe.txt"));
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "b").unwrap();
        crate::fs::ops::trash_items(&[a, b], &crate::fs::ops::UndoJournal::default()).unwrap();
        // The trash records the folder with its links resolved.
        let parent = dir.path().canonicalize().unwrap();
        let parent = parent.to_string_lossy().into_owned();
        let mine = || -> Vec<_> {
            super::list()
                .unwrap()
                .into_iter()
                .filter(|e| e.original_parent == parent)
                .collect()
        };
        let items = mine();
        assert_eq!(items.len(), 2);
        let purged = super::purge(std::slice::from_ref(&items[0].id));
        let left = mine();
        // Clean up whatever is left of this test in the trash.
        let ids: Vec<_> = left.iter().map(|e| e.id.clone()).collect();
        if !ids.is_empty() {
            let _ = super::purge(&ids);
        }
        purged.unwrap();
        assert_eq!(left.len(), 1, "only the chosen item is deleted for good");
        assert_ne!(left[0].id, items[0].id);
    }
}
