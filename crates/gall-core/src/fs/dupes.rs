//! Files with identical content among a given list of paths (a result set spans many
//! folders). Cheap checks first: size, then a hash of the first block, and only files
//! that still agree are read in full.

use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

static CANCEL: AtomicBool = AtomicBool::new(false);

/// Stops a running [`identical_groups`]; it then returns what it has, which is nothing.
pub fn cancel() {
    CANCEL.store(true, Ordering::Relaxed);
}

const HEAD_BYTES: usize = 64 * 1024;

fn hash_file(path: &Path, limit: Option<usize>) -> Option<[u8; 32]> {
    let mut f = File::open(super::wsl::io_path(path)).ok()?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; HEAD_BYTES];
    let mut left = limit.unwrap_or(usize::MAX);
    while left > 0 {
        if CANCEL.load(Ordering::Relaxed) {
            return None;
        }
        let want = buf.len().min(left);
        let n = f.read(&mut buf[..want]).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        left -= n;
    }
    Some(hasher.finalize().into())
}

/// Groups of two or more paths with the same bytes, biggest files first. Folders, links,
/// empty and unreadable files are left out.
pub fn identical_groups(paths: &[PathBuf]) -> Vec<Vec<PathBuf>> {
    CANCEL.store(false, Ordering::Relaxed);
    let mut by_size: HashMap<u64, Vec<&PathBuf>> = HashMap::new();
    for p in paths {
        if let Ok(m) = std::fs::symlink_metadata(super::wsl::io_path(p)) {
            if m.is_file() && m.len() > 0 {
                by_size.entry(m.len()).or_default().push(p);
            }
        }
    }
    let mut out: Vec<(u64, Vec<PathBuf>)> = Vec::new();
    for (size, same_size) in by_size {
        if same_size.len() < 2 {
            continue;
        }
        let mut by_head: HashMap<[u8; 32], Vec<&PathBuf>> = HashMap::new();
        for p in same_size {
            if let Some(h) = hash_file(p, Some(HEAD_BYTES)) {
                by_head.entry(h).or_default().push(p);
            }
        }
        for same_head in by_head.into_values().filter(|v| v.len() > 1) {
            // A file that fits in the head block is already fully compared.
            let mut by_full: HashMap<[u8; 32], Vec<PathBuf>> = HashMap::new();
            for p in same_head {
                let h = if size as usize <= HEAD_BYTES {
                    hash_file(p, Some(HEAD_BYTES))
                } else {
                    hash_file(p, None)
                };
                if let Some(h) = h {
                    by_full.entry(h).or_default().push(p.clone());
                }
            }
            for mut g in by_full.into_values().filter(|v| v.len() > 1) {
                g.sort();
                out.push((size, g));
            }
        }
    }
    if CANCEL.load(Ordering::Relaxed) {
        return Vec::new();
    }
    out.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    out.into_iter().map(|(_, g)| g).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn groups_equal_content_across_folders() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a");
        let b = d.path().join("b");
        fs::create_dir(&a).unwrap();
        fs::create_dir(&b).unwrap();
        // Same name, different content; different names, same content.
        fs::write(a.join("n.txt"), "one").unwrap();
        fs::write(b.join("n.txt"), "two").unwrap();
        fs::write(a.join("x.bin"), "same!").unwrap();
        fs::write(b.join("y.bin"), "same!").unwrap();
        fs::write(a.join("empty1"), "").unwrap();
        fs::write(b.join("empty2"), "").unwrap();
        // Same size and same head, different tail.
        let mut big1 = vec![7u8; HEAD_BYTES + 10];
        let mut big2 = big1.clone();
        big1[HEAD_BYTES + 5] = 1;
        big2[HEAD_BYTES + 5] = 2;
        fs::write(a.join("big1"), &big1).unwrap();
        fs::write(b.join("big2"), &big2).unwrap();
        fs::write(b.join("big3"), &big1).unwrap();
        let all: Vec<PathBuf> = [
            a.join("n.txt"),
            b.join("n.txt"),
            a.join("x.bin"),
            b.join("y.bin"),
            a.join("empty1"),
            b.join("empty2"),
            a.join("big1"),
            b.join("big2"),
            b.join("big3"),
            a.clone(),
            a.join("missing"),
        ]
        .into();
        let groups = identical_groups(&all);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0], vec![a.join("big1"), b.join("big3")]);
        assert_eq!(groups[1], vec![a.join("x.bin"), b.join("y.bin")]);
    }
}
