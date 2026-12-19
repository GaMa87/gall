//! Keeps the rule of `gall_core::util::sync`: shared state is locked with `.locked()`,
//! `.read_locked()` or `.write_locked()`. `.lock().unwrap()` turns one panic into a failure of
//! every later command; `if let Ok(..) = x.lock()`, `.lock().ok()` and the like quietly stop
//! doing their work instead. Integration tests (`tests/`) may still unwrap.

use std::path::{Path, PathBuf};

/// `FileSource::read()` in the favourites import reads a file; it is not a lock.
const NOT_LOCKS: &[&str] = &["source.read()"];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Finds `.lock()`, `.read()` or `.write()` whose poisoned case is unwrapped or dropped: followed
/// by `.unwrap()`, `.expect(`, `.ok()`, `.map(`, `.map_err(`, `.is_ok_and(` or `?`, or matched
/// with `let Ok(..) =`. Also when rustfmt puts them on separate lines. `.lock().await` (an async
/// lock) and `unwrap_or_else(PoisonError::into_inner)` are fine.
fn unwrapped_locks(source: &str) -> Vec<usize> {
    let mut found = Vec::new();
    for call in [".lock()", ".read()", ".write()"] {
        for (at, _) in source.match_indices(call) {
            let rest = source[at + call.len()..].trim_start();
            let line_start = source[..at].rfind('\n').map_or(0, |i| i + 1);
            let line = &source[line_start..at + call.len()];
            const DROPPED: &[&str] = &[
                ".unwrap()",
                ".expect(",
                ".ok()",
                ".map(",
                ".map_err(",
                ".is_ok_and(",
                "?",
            ];
            let let_ok = line.trim_start().starts_with("if let Ok(")
                || line.trim_start().starts_with("let Ok(");
            if !(DROPPED.iter().any(|d| rest.starts_with(d)) || let_ok) {
                continue;
            }
            if NOT_LOCKS.iter().any(|n| line.ends_with(n)) {
                continue;
            }
            found.push(source[..at].matches('\n').count() + 1);
        }
    }
    found.sort_unstable();
    found
}

#[test]
fn shared_state_is_never_locked_with_unwrap() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for dir in [
        "crates/gall-core/src",
        "crates/gall-compare/src",
        "crates/gall-portal/src",
        "src-tauri/src",
    ] {
        rust_files(&root.join(dir), &mut files);
    }
    assert!(files.len() > 100, "found only {} source files", files.len());
    let offenders: Vec<String> = files
        .iter()
        .flat_map(|f| {
            let source = std::fs::read_to_string(f).unwrap();
            unwrapped_locks(&source)
                .into_iter()
                .map(move |line| format!("{}:{line}", f.display()))
        })
        .collect();
    assert!(
        offenders.is_empty(),
        "use `.locked()`, `.read_locked()` or `.write_locked()` from `gall_core::util::sync`:\n{}",
        offenders.join("\n")
    );
}

#[test]
fn the_check_sees_locks_split_over_lines() {
    let source = "let a = m.lock().unwrap();\nlet b = r\n    .read()\n    .unwrap();\nlet c = w.write().expect(\"x\");\nlet d = m.locked();\nlet e = source.read().unwrap();\nif let Ok(g) = m.lock() {}\nlet f = m.lock().ok()?;\nlet g = m.lock().map_err(e)?;\nlet h = m.lock().await;\nlet i = m.lock().unwrap_or_else(PoisonError::into_inner);\n";
    assert_eq!(unwrapped_locks(source), [1, 3, 5, 8, 9, 10]);
}
