//! The macOS trash index on disk, in a process of its own (the index file can be set once
//! per process). Trashing, restoring and deleting many items write the index once for all
//! of them; what is on disk afterwards must be exactly what was done, also when one item
//! fails. Uses the real Trash for files of its own and deletes them again.
#![cfg(target_os = "macos")]

use gall_core::fs::mactrash::{self, Item};
use std::path::{Path, PathBuf};

fn on_disk(index: &Path) -> Vec<Item> {
    serde_json::from_slice(&std::fs::read(index).unwrap()).unwrap()
}

fn mine(items: Vec<Item>, dir: &Path) -> Vec<Item> {
    items
        .into_iter()
        .filter(|i| i.original.starts_with(dir))
        .collect()
}

#[test]
fn the_index_on_disk_follows_trash_restore_and_delete_of_many_items() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().join("files");
    std::fs::create_dir(&dir).unwrap();
    let index = t.path().join("trash-index.json");
    // An item trashed earlier, still in place: it stays in the index throughout.
    let earlier = Item {
        original: PathBuf::from("/earlier/file"),
        trashed: t.path().to_path_buf(),
        time_ms: 1,
    };
    std::fs::write(&index, serde_json::to_vec(&[&earlier]).unwrap()).unwrap();
    mactrash::set_index_file(index.clone());

    let files: Vec<PathBuf> = (0..40)
        .map(|i| {
            let p = dir.join(format!("gall-index-{i:02}.txt"));
            std::fs::write(&p, format!("{i}")).unwrap();
            p
        })
        .collect();
    // The last one cannot be trashed: the ones before it are recorded all the same.
    let mut asked = files.clone();
    asked.push(dir.join("missing.txt"));
    assert!(mactrash::trash(&asked).is_err());
    let saved = on_disk(&index);
    assert!(saved.contains(&earlier));
    let trashed = mine(saved, &dir);
    assert_eq!(trashed.len(), files.len(), "every trashed file is on disk");
    for (item, file) in trashed.iter().zip(&files) {
        assert_eq!(&item.original, file, "in the order they were trashed");
        assert!(item.trashed.exists() && !file.exists());
    }

    // Restore two, one of them onto a taken place: only the other leaves the index.
    std::fs::write(&files[1], "taken").unwrap();
    assert!(mactrash::restore(vec![trashed[0].clone(), trashed[1].clone()]).is_err());
    assert_eq!(std::fs::read_to_string(&files[0]).unwrap(), "0");
    assert_eq!(std::fs::read_to_string(&files[1]).unwrap(), "taken");
    let saved = on_disk(&index);
    assert!(!saved.contains(&trashed[0]));
    assert!(saved.contains(&trashed[1]));

    // Delete the rest for good: the index keeps only the earlier item.
    mactrash::purge(&trashed[1..]).unwrap();
    assert!(trashed[1..].iter().all(|i| !i.trashed.exists()));
    assert_eq!(on_disk(&index), vec![earlier.clone()]);
    assert_eq!(mine(mactrash::items(), &dir), Vec::new());
}
