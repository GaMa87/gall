//! Lists and extracts arbitrary bytes as each archive format. Nothing may panic, and
//! nothing may be written outside the destination folder.
#![no_main]

use gall_core::fs::archive::{self, ExtractMode};
use gall_core::fs::archive_view;
use libfuzzer_sys::fuzz_target;
use std::sync::atomic::AtomicBool;

const NAMES: &[&str] = &[
    "a.tar",
    "a.zip",
    "a.7z",
    "a.rar",
    "a.iso",
    "a.tar.gz",
    "a.tar.xz",
    "a.tar.bz2",
    "a.tar.zst",
    "a.gz",
    "a.xz",
    "a.bz2",
    "a.zst",
];

fuzz_target!(|data: &[u8]| {
    let Some((&pick, bytes)) = data.split_first() else {
        return;
    };
    let t = tempfile::tempdir().unwrap();
    let file = t.path().join(NAMES[pick as usize % NAMES.len()]);
    std::fs::write(&file, bytes).unwrap();
    let dest = t.path().join("dest");
    std::fs::create_dir(&dest).unwrap();

    let _ = archive_view::list(&file, "");
    let _ = archive::extract(
        &file,
        &dest,
        ExtractMode::Smart,
        &AtomicBool::new(false),
        &mut |_| {},
    );

    let mut beside: Vec<_> = std::fs::read_dir(t.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    beside.sort();
    assert_eq!(beside.len(), 2, "wrote beside the destination: {beside:?}");
});
