//! Times copy tasks the way the app runs them (measure, progress, undo journal):
//! `cargo run --release -p gall-core --example copy_bench -- <fixture-dir> <dest-dir> [rounds]`
//!
//! The fixture (made once, kept for later runs) holds three sets: many small files in
//! nested folders, medium files, and a few large ones. Put `<dest-dir>` on another drive
//! to time a copy that moves the bytes; on the same APFS, Btrfs or XFS volume the copy
//! shares blocks instead. Each copy is removed again after it is timed.
use gall_core::fs::ops::{
    ConflictPolicy, TaskEvent, TaskKind, TaskManager, TaskRequest, UndoJournal,
};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Instant;

const SETS: [(&str, usize, usize); 3] = [
    // name, files, bytes per file
    ("small", 20_000, 4 << 10),
    ("medium", 400, 1 << 20),
    ("large", 4, 256 << 20),
];

fn make_fixture(root: &Path) {
    for (name, files, size) in SETS {
        let dir = root.join(name);
        if dir.join(".complete").is_file() {
            continue;
        }
        let _ = std::fs::remove_dir_all(&dir);
        let mut data = vec![0u8; size];
        for (i, b) in data.iter_mut().enumerate() {
            *b = (i.wrapping_mul(2_654_435_761) >> 13) as u8;
        }
        for i in 0..files {
            // 100 files per folder, like a source tree or a photo library.
            let sub = dir.join(format!("d{:03}", i / 100));
            std::fs::create_dir_all(&sub).unwrap();
            data[0] = i as u8;
            std::fs::write(sub.join(format!("f{i:05}.bin")), &data).unwrap();
        }
        std::fs::write(dir.join(".complete"), "").unwrap();
        eprintln!("fixture {name}: {files} x {size} bytes");
    }
}

fn copy_once(sources: Vec<PathBuf>, dest: &Path) -> f64 {
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    let m = Arc::new(TaskManager::new(
        Arc::new(UndoJournal::default()),
        Arc::new(move |e| {
            if !matches!(e, TaskEvent::Progress(_)) {
                let _ = tx.lock().unwrap().send(e);
            }
        }),
    ));
    let t = Instant::now();
    m.start(TaskRequest {
        kind: TaskKind::Copy,
        sources,
        dest: Some(dest.to_path_buf()),
        conflict: ConflictPolicy::KeepBoth,
        archive_name: None,
        format: None,
        extract_mode: Default::default(),
        trash_archive: false,
        merge: false,
    })
    .unwrap();
    let e = rx.recv().unwrap();
    let secs = t.elapsed().as_secs_f64();
    assert!(matches!(e, TaskEvent::Done { .. }), "{e:?}");
    secs
}

fn main() {
    let mut args = std::env::args().skip(1);
    let fixture = PathBuf::from(args.next().expect("fixture dir"));
    let dest = PathBuf::from(args.next().expect("dest dir"));
    let rounds: usize = args.next().map_or(3, |r| r.parse().unwrap());
    std::fs::create_dir_all(&fixture).unwrap();
    std::fs::create_dir_all(&dest).unwrap();
    make_fixture(&fixture);
    let only = std::env::var("COPY_BENCH_ONLY").ok();
    for (name, files, size) in SETS {
        if only.as_deref().is_some_and(|o| o != name) {
            continue;
        }
        let mut times = Vec::new();
        for _ in 0..rounds {
            let target = dest.join(name);
            let _ = std::fs::remove_dir_all(&target);
            times.push(copy_once(vec![fixture.join(name)], &dest));
            std::fs::remove_dir_all(&target).unwrap();
        }
        times.sort_by(f64::total_cmp);
        let median = times[times.len() / 2];
        let mb = (files * size) as f64 / (1 << 20) as f64;
        println!(
            "{name:>6}: {files:>6} files, {mb:>6.0} MB  median {:>8.1} ms  {:>7.0} MB/s  {:>7.0} files/s",
            median * 1000.0,
            mb / median,
            files as f64 / median
        );
    }
    // Selected files (Ctrl+A in a folder, then copy): every file is its own item.
    if only.as_deref().is_none_or(|o| o == "selection") {
        let mut sources = Vec::new();
        for d in 0..50 {
            let dir = fixture.join(format!("small/d{d:03}"));
            let mut names: Vec<PathBuf> = std::fs::read_dir(dir)
                .unwrap()
                .map(|e| e.unwrap().path())
                .collect();
            names.sort();
            sources.extend(names);
        }
        let mut times = Vec::new();
        let target = dest.join("selection");
        for _ in 0..rounds {
            let _ = std::fs::remove_dir_all(&target);
            std::fs::create_dir(&target).unwrap();
            times.push(copy_once(sources.clone(), &target));
        }
        std::fs::remove_dir_all(&target).unwrap();
        times.sort_by(f64::total_cmp);
        let median = times[times.len() / 2];
        println!(
            "selection: {:>4} files selected        median {:>8.1} ms  {:>7.0} files/s",
            sources.len(),
            median * 1000.0,
            sources.len() as f64 / median
        );
    }
}
