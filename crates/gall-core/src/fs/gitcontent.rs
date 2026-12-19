//! Content hashes of changed files, kept between the tokens of the Git views.
//!
//! Every view and every action reads a token, and the tokens hash the content of the changed
//! files (`gitrepository::token_finish`, `gitworktree::token_of`). With thousands of changed
//! files each token opened and read all of them again: 2 000 small files took about 19 ms of
//! a 130 ms repository snapshot on macOS, where opening a file is slow, and the reads compete
//! with the Git processes started next to them.
//!
//! A hash is reused while the file keeps its device, inode, size, modification time and change
//! time. Unix only: any write to a file gives it a new change time, which (unlike the
//! modification time) cannot be set back. Windows has no change time in `Metadata`, so there
//! the content is read every time, as before.
//!
//! Times have a tick, so a write right after a read could keep both times. A hash is therefore
//! kept only when the file's newer time was at least [`SETTLE`] old before it was read (as
//! `gitfacts::loose_ref` does for reference files): any later write has a later change time.
//! A file whose times lie in the future is never kept. The hash is the one a read returns, so
//! a token is the same whether or not it was kept.

use std::path::Path;
use std::time::SystemTime;

/// The hash `read` returns for the regular file `file` (`meta` is its metadata, taken before
/// the read), or the one it returned before for the same `kind` of hash while the file is
/// unchanged. An error is returned as it is and never kept.
pub(super) fn digest<E>(
    file: &Path,
    meta: &std::fs::Metadata,
    kind: u8,
    now: SystemTime,
    read: impl FnOnce() -> Result<u64, E>,
) -> Result<u64, E> {
    #[cfg(unix)]
    {
        kept::digest(file, meta, kind, now, read)
    }
    #[cfg(not(unix))]
    {
        let _ = (file, meta, kind, now);
        read()
    }
}

#[cfg(unix)]
pub(super) const SETTLE: std::time::Duration = std::time::Duration::from_secs(2);

#[cfg(unix)]
mod kept {
    use crate::util::sync::LockExt;
    use std::collections::HashMap;
    use std::os::unix::fs::MetadataExt;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::time::{Duration, SystemTime};

    /// `(kind of hash, device, inode, size, mode, mtime, ctime)`.
    type Key = (u8, u64, u64, u64, u32, (i64, i64), (i64, i64));

    type Slot = (PathBuf, u8);
    type Known = Mutex<Option<HashMap<Slot, (Key, u64)>>>;

    /// The map is split by path, since up to eight threads look up hashes at once (one lock
    /// was most of the time they spent once the hashes were kept).
    const SHARDS: usize = 16;
    static KNOWN: [Known; SHARDS] = [const { Mutex::new(None) }; SHARDS];

    /// Most hashes kept per part of the map; the part starts over when it is full.
    const CAPACITY: usize = 2 * 1024;

    fn shard(slot: &Slot) -> &'static Known {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        slot.hash(&mut h);
        &KNOWN[(h.finish() % SHARDS as u64) as usize]
    }

    fn key(meta: &std::fs::Metadata, kind: u8) -> Key {
        (
            kind,
            meta.dev(),
            meta.ino(),
            meta.len(),
            meta.mode(),
            (meta.mtime(), meta.mtime_nsec()),
            (meta.ctime(), meta.ctime_nsec()),
        )
    }

    fn settled(meta: &std::fs::Metadata, now: SystemTime) -> bool {
        let time = |secs: i64, nanos: i64| {
            let secs = u64::try_from(secs).ok()?;
            let nanos = u32::try_from(nanos).ok()?;
            SystemTime::UNIX_EPOCH.checked_add(Duration::new(secs, nanos))
        };
        let (Some(modified), Some(changed)) = (
            time(meta.mtime(), meta.mtime_nsec()),
            time(meta.ctime(), meta.ctime_nsec()),
        ) else {
            return false;
        };
        meta.is_file()
            && now
                .duration_since(modified.max(changed))
                .is_ok_and(|age| age >= super::SETTLE)
    }

    pub(super) fn digest<E>(
        file: &Path,
        meta: &std::fs::Metadata,
        kind: u8,
        now: SystemTime,
        read: impl FnOnce() -> Result<u64, E>,
    ) -> Result<u64, E> {
        let key = key(meta, kind);
        let keep = settled(meta, now);
        let slot = (file.to_path_buf(), kind);
        let known = shard(&slot);
        if keep {
            {
                let known = known.locked();
                if let Some((k, digest)) = known.as_ref().and_then(|known| known.get(&slot)) {
                    if *k == key {
                        return Ok(*digest);
                    }
                }
            }
        }
        let digest = read();
        // A hash that is not kept leaves the old entry, whose key no longer matches the file.
        if let (true, Ok(digest)) = (keep, &digest) {
            {
                let mut known = known.locked();
                let known = known.get_or_insert_with(HashMap::new);
                if known.len() >= CAPACITY {
                    known.clear();
                }
                known.insert(slot, (key, *digest));
            }
        }
        digest
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::Duration;

    fn hash_of(file: &Path) -> std::io::Result<u64> {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        std::fs::read(file)?.hash(&mut h);
        Ok(h.finish())
    }

    /// A kept hash is used only while the file is unchanged: a same-size edit with its
    /// modification time restored after the hash was kept still gives a new hash, because
    /// the write gives the file a new change time.
    #[test]
    fn kept_hash_follows_a_same_size_edit() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("file.txt");
        std::fs::write(&file, "first content\n").unwrap();
        let modified = std::fs::metadata(&file).unwrap().modified().unwrap();
        // As if the file had been written long ago, so its hash is kept.
        let later = SystemTime::now() + Duration::from_secs(60);
        let reads = std::cell::Cell::new(0);
        let digest = || {
            let meta = file.symlink_metadata().unwrap();
            digest(&file, &meta, 1, later, || {
                reads.set(reads.get() + 1);
                hash_of(&file)
            })
            .unwrap()
        };
        let first = digest();
        assert_eq!(digest(), first, "an unchanged file keeps its hash");
        assert_eq!(reads.get(), 1, "the kept hash is used");

        std::fs::write(&file, "FIRST CONTENT\n").unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        assert_ne!(digest(), first, "same-size edit with a restored mtime");
        assert_eq!(reads.get(), 2);
    }

    /// A file written moments ago is read again every time: a second write within the same
    /// timestamp tick would keep its times.
    #[test]
    fn fresh_file_is_read_every_time() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("file.txt");
        std::fs::write(&file, "one\n").unwrap();
        let meta = file.symlink_metadata().unwrap();
        let now = SystemTime::now();
        let first = digest(&file, &meta, 1, now, || hash_of(&file)).unwrap();
        // Rewritten while the stale `meta` still describes the first content.
        std::fs::write(&file, "two\n").unwrap();
        assert_ne!(
            digest(&file, &meta, 1, now, || hash_of(&file)).unwrap(),
            first,
            "a file younger than the settle time is read again"
        );
    }

    /// Hashes of different kinds of the same file do not stand in for each other, and an
    /// error is reported every time instead of being kept.
    #[test]
    fn kinds_and_errors_are_kept_apart() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("file.txt");
        std::fs::write(&file, "content\n").unwrap();
        let meta = file.symlink_metadata().unwrap();
        let later = SystemTime::now() + Duration::from_secs(60);
        assert_eq!(digest(&file, &meta, 1, later, || Ok::<_, ()>(1)), Ok(1));
        assert_eq!(digest(&file, &meta, 2, later, || Ok::<_, ()>(2)), Ok(2));
        assert_eq!(digest(&file, &meta, 1, later, || Ok::<_, ()>(9)), Ok(1));
        let other = d.path().join("other.txt");
        std::fs::write(&other, "content\n").unwrap();
        let meta = other.symlink_metadata().unwrap();
        assert_eq!(
            digest(&other, &meta, 1, later, || Err::<u64, _>("x")),
            Err("x")
        );
        assert_eq!(
            digest(&other, &meta, 1, later, || Err::<u64, _>("y")),
            Err("y")
        );
    }
}
