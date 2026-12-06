//! Receiving into the download folder on Windows.
//!
//! The Unix implementation is relative to open directory descriptors. Windows has no
//! `openat`, so this one works on paths and keeps the same guarantees where Windows can give
//! them: a session receives into a hidden folder inside the download folder, every file is
//! created exclusively (`CREATE_NEW`, which never follows or replaces an existing entry), a
//! finished file gets its final name through `MoveFileExW` without `MOVEFILE_REPLACE_EXISTING`,
//! and a [`Partial`] that is not finished removes its staged file when dropped. Names are
//! made valid for Windows first (see [`file_system_name`]); the same function feeds the
//! consent preview, the staging name and the final name, so they always agree.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_HIDDEN, GetDiskFreeSpaceExW, MoveFileExW, SetFileAttributesW,
};

use super::{
    ChunkError, MAX_SUFFIX, STAGING_ATTEMPTS, STAGING_PREFIX, STALE_AFTER, candidate,
    is_staging_name, unsafe_file_name,
};

/// Do not follow a reparse point (symlink or junction) when opening.
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
/// Other processes may read the file but not write or delete it while it is open.
const FILE_SHARE_READ: u32 = 1;

/// Device names Windows reserves in every folder, with or without an extension.
const RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// `name` as a file name Windows accepts: characters it forbids become `_`, a trailing dot or
/// space (silently dropped by Win32) is removed, and a reserved device name gets a `_` prefix.
/// Idempotent, and the identity for an ordinary name.
pub(super) fn file_system_name(name: &str) -> String {
    let mut clean: String = name
        .chars()
        .map(|c| {
            if c < ' ' || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = clean.trim_end_matches([' ', '.']).len();
    clean.truncate(trimmed);
    if clean.is_empty() {
        return "_".into();
    }
    let stem = clean.split('.').next().unwrap_or_default().trim_end();
    if RESERVED.iter().any(|r| stem.eq_ignore_ascii_case(r)) {
        clean.insert(0, '_');
    }
    clean
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn older_than_stale(meta: &fs::Metadata) -> bool {
    meta.modified()
        .ok()
        .and_then(|time| SystemTime::now().duration_since(time).ok())
        .is_some_and(|age| age >= STALE_AFTER)
}

/// Moves `from` to `to` unless `to` exists (a dangling symlink included).
fn move_unless_taken(from: &Path, to: &Path) -> io::Result<()> {
    let (from, to) = (wide(from), wide(to));
    // SAFETY: both buffers are NUL-terminated and outlive the call.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } != 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error().map(|code| code as u32) {
        Some(ERROR_ALREADY_EXISTS | ERROR_FILE_EXISTS) => {
            Err(io::Error::from(io::ErrorKind::AlreadyExists))
        }
        _ => Err(error),
    }
}

/// The folder files are saved in. Compared by its resolved path, so a folder that was
/// renamed, removed or replaced by a link since the offer is noticed.
#[derive(Debug)]
pub struct DestDir {
    path: PathBuf,
    real: PathBuf,
    /// Files of this folder currently open for writing.
    open_files: AtomicUsize,
}

impl DestDir {
    /// Opens `path`, which must exist (the offer only looks, it creates nothing).
    pub fn open_existing(path: &Path) -> io::Result<Arc<Self>> {
        let real = fs::canonicalize(path)?;
        if !fs::metadata(&real)?.is_dir() {
            return Err(io::Error::other("not a folder"));
        }
        Ok(Arc::new(Self {
            path: path.to_owned(),
            real,
            open_files: AtomicUsize::new(0),
        }))
    }

    /// Opens `path`, creating it first if it does not exist yet (the user accepted).
    pub fn open(path: &Path) -> io::Result<Arc<Self>> {
        match Self::open_existing(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                fs::create_dir_all(path)?;
                Self::open_existing(path)
            }
            other => other,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether `path` still leads to the folder this holds.
    pub fn is_still_at_path(&self) -> bool {
        fs::canonicalize(&self.path).is_ok_and(|now| now == self.real)
    }

    /// Files of this folder open for writing right now.
    pub fn open_files(&self) -> usize {
        self.open_files.load(Ordering::Relaxed)
    }

    /// Bytes the current user can still store here.
    pub fn free_bytes(&self) -> io::Result<u64> {
        let path = wide(&self.real);
        let mut available = 0_u64;
        // SAFETY: `path` is NUL-terminated; the out pointer is valid, the others may be null.
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                path.as_ptr(),
                &raw mut available,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(available)
    }

    /// Free bytes at the nearest existing folder of `path` (the folder itself may not exist yet).
    pub fn free_bytes_near(path: &Path) -> io::Result<u64> {
        for dir in path.ancestors() {
            if let Ok(d) = Self::open_existing(dir) {
                return d.free_bytes();
            }
        }
        Err(io::ErrorKind::NotFound.into())
    }

    /// Whether `name` is taken. An unreadable entry counts as taken.
    fn exists(&self, name: &str) -> bool {
        match fs::symlink_metadata(self.real.join(name)) {
            Ok(_) => true,
            Err(e) => e.kind() != io::ErrorKind::NotFound,
        }
    }

    /// The names `create` would pick for `names` (in order) right now; only for the consent
    /// preview, the names that count are the ones `create` returns.
    pub fn predict(&self, names: &[String]) -> Vec<String> {
        let mut taken: HashSet<String> = HashSet::with_capacity(names.len());
        let mut resume: HashMap<&str, u32> = HashMap::new();
        names
            .iter()
            .map(|name| {
                let start = resume.get(name.as_str()).copied().unwrap_or(0);
                for n in start..=MAX_SUFFIX {
                    let cand = candidate(name, n);
                    // Windows names compare case-insensitively.
                    let key = cand.to_lowercase();
                    if !taken.contains(&key) && !self.exists(&cand) {
                        taken.insert(key);
                        resume.insert(name.as_str(), n + 1);
                        return cand;
                    }
                }
                name.clone()
            })
            .collect()
    }

    /// Opens this session's hidden folder, where the files stay until they are complete, after
    /// removing the ones dead sessions left behind. Created at the accept, never at the offer.
    /// Blocking.
    pub fn staging(self: &Arc<Self>) -> io::Result<Arc<Staging>> {
        self.sweep_stale();
        for _ in 0..STAGING_ATTEMPTS {
            let mut random = [0u8; 8];
            rand::Rng::fill_bytes(&mut rand::rng(), &mut random);
            let name = format!("{STAGING_PREFIX}{}", hex::encode(random));
            let dir = self.real.join(&name);
            match fs::create_dir(&dir) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
            let hide = wide(&dir);
            // SAFETY: NUL-terminated buffer; a failure only leaves the folder visible.
            unsafe { SetFileAttributesW(hide.as_ptr(), FILE_ATTRIBUTE_HIDDEN) };
            // Held open without sharing while the session lives, so a sweep never takes it.
            let lock = match OpenOptions::new()
                .write(true)
                .create_new(true)
                .share_mode(0)
                .open(dir.join("lock"))
            {
                Ok(lock) => lock,
                Err(e) => {
                    let _ = fs::remove_dir(&dir);
                    return Err(e);
                }
            };
            return Ok(Arc::new(Staging {
                dest: Arc::clone(self),
                dir,
                lock: Mutex::new(Some(lock)),
                next: Mutex::new(HashMap::new()),
                staged_next: Mutex::new(HashMap::new()),
            }));
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "no free staging folder",
        ))
    }

    /// Removes what dead sessions left in staging folders nothing touched for `STALE_AFTER`
    /// and that no live session holds open.
    pub(crate) fn sweep_stale(&self) {
        let Ok(entries) = fs::read_dir(&self.real) else {
            return;
        };
        for entry in entries.filter_map(Result::ok) {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !is_staging_name(name.as_bytes()) {
                continue;
            }
            let dir = entry.path();
            match fs::symlink_metadata(&dir) {
                Ok(meta) if meta.is_dir() && older_than_stale(&meta) => {}
                _ => continue,
            }
            let Ok(inside) = fs::read_dir(&dir) else {
                continue;
            };
            let files: Vec<PathBuf> = inside.filter_map(Result::ok).map(|e| e.path()).collect();
            if !files.iter().all(|file| {
                fs::symlink_metadata(file).is_ok_and(|meta| older_than_stale(&meta))
            }) {
                continue;
            }
            // A live session holds `lock` open without sharing, so this fails for it.
            let lock = dir.join("lock");
            if lock.exists() && fs::remove_file(&lock).is_err() {
                continue;
            }
            for file in files.iter().filter(|file| **file != lock) {
                // A folder inside is left; removing the staging folder then fails.
                let _ = fs::remove_file(file);
            }
            let _ = fs::remove_dir(&dir);
        }
    }
}

/// The hidden folder (`.kuickshare-incoming-<random>`) of one receiving session, inside the
/// download folder so a move out of it never crosses a volume. Removed with the last
/// [`Partial`] that holds it.
#[derive(Debug)]
pub struct Staging {
    dest: Arc<DestDir>,
    dir: PathBuf,
    lock: Mutex<Option<File>>,
    /// Per wanted name, the number the next publish starts from.
    next: Mutex<HashMap<String, u32>>,
    /// The same for the names in the staging folder.
    staged_next: Mutex<HashMap<String, u32>>,
}

impl Staging {
    /// Reserves a new, empty file for `declared` bytes, staged as `name` or the first free
    /// `stem (N).ext`. Never opens an existing entry, never follows a link. The file is not
    /// kept open; it is opened while data is written.
    pub fn create(self: &Arc<Self>, name: &str, declared: u64) -> io::Result<Partial> {
        if unsafe_file_name(name) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a plain file name",
            ));
        }
        let mut staged_next = self
            .staged_next
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let start = staged_next.get(name).copied().unwrap_or(0);
        for n in start..=MAX_SUFFIX {
            let cand = candidate(name, n);
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(self.dir.join(&cand))
            {
                Ok(file) => {
                    drop(file);
                    staged_next.insert(name.to_owned(), n + 1);
                    return Ok(Partial {
                        staging: Arc::clone(self),
                        wanted: name.to_owned(),
                        planned: None,
                        name: cand,
                        file: None,
                        declared,
                        written: 0,
                        done: false,
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "no free file name",
        ))
    }

    /// Moves the staged file `staged` into the download folder as `planned`, else as `wanted`
    /// or the first free `stem (N).ext`, never replacing a file, and returns the name it got.
    /// Blocking.
    fn publish(&self, staged: &str, wanted: &str, planned: Option<&str>) -> io::Result<String> {
        let from = self.dir.join(staged);
        if let Some(planned) = planned {
            match move_unless_taken(&from, &self.dest.real.join(planned)) {
                Ok(()) => return Ok(planned.to_owned()),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
        let start = next.get(wanted).copied().unwrap_or(0);
        for n in start..=MAX_SUFFIX {
            let cand = candidate(wanted, n);
            match move_unless_taken(&from, &self.dest.real.join(&cand)) {
                Ok(()) => {
                    next.insert(wanted.to_owned(), n + 1);
                    return Ok(cand);
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "no free file name",
        ))
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        drop(
            self.lock
                .get_mut()
                .unwrap_or_else(PoisonError::into_inner)
                .take(),
        );
        let _ = fs::remove_file(self.dir.join("lock"));
        // Not empty if a file was left behind: the next sweep takes it.
        let _ = fs::remove_dir(&self.dir);
    }
}

/// A file being received. Its staged name is reserved from the start (an empty file in the
/// hidden folder); the data is written through a handle opened on the first chunk, and
/// `finish` publishes the file under its final name. Dropped before `finish`, it removes its
/// staged file.
#[derive(Debug)]
pub struct Partial {
    staging: Arc<Staging>,
    /// The name the peer offered, which the file is published as (or numbered from).
    wanted: String,
    /// The final name announced at the accept, tried first when the file is published.
    planned: Option<String>,
    /// The name in the staging folder.
    name: String,
    file: Option<File>,
    declared: u64,
    written: u64,
    done: bool,
}

impl Partial {
    pub fn written(&self) -> u64 {
        self.written
    }

    /// Sets the final name announced to the app at the accept.
    pub fn plan(&mut self, name: String) {
        self.planned = Some(name);
    }

    /// Files of the download folder open for writing right now.
    pub fn open_files(&self) -> usize {
        self.staging.dest.open_files()
    }

    fn staged_path(&self) -> PathBuf {
        self.staging.dir.join(&self.name)
    }

    /// Whether the staged entry is still the regular file this reserved: not a link, and
    /// holding exactly `size` bytes.
    fn is_reserved(meta: &fs::Metadata, size: u64) -> bool {
        meta.is_file() && meta.len() == size
    }

    /// Opens the reserved file for writing, if it is not open; fails if the entry is no
    /// longer the file this reserved.
    fn handle(&mut self) -> io::Result<&File> {
        if self.file.is_none() {
            let file = OpenOptions::new()
                .write(true)
                .share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(self.staged_path())?;
            if !Self::is_reserved(&file.metadata()?, self.written) {
                return Err(io::Error::other(
                    "the file was replaced while it was received",
                ));
            }
            self.staging.dest.open_files.fetch_add(1, Ordering::Relaxed);
            self.file = Some(file);
        }
        self.file
            .as_ref()
            .ok_or_else(|| io::Error::other("file not open"))
    }

    /// Closes the handle; the data written so far stays. Reopened by the next write.
    pub fn release(&mut self) {
        if self.file.take().is_some() {
            self.staging.dest.open_files.fetch_sub(1, Ordering::Relaxed);
        }
    }

    /// Writes `data` at `offset`, which must be where the previous chunk ended, without going
    /// past the declared size. `total` is the size in the chunk's header: a chunk that carries
    /// data must declare the offer's size.
    pub fn write_at(&mut self, total: i64, offset: i64, data: &[u8]) -> Result<(), ChunkError> {
        if !data.is_empty() && u64::try_from(total) != Ok(self.declared) {
            return Err(ChunkError::SizeChanged {
                got: total,
                declared: self.declared,
            });
        }
        if u64::try_from(offset) != Ok(self.written) {
            return Err(ChunkError::Offset {
                got: offset,
                expected: self.written,
            });
        }
        let len = data.len() as u64;
        if self
            .written
            .checked_add(len)
            .is_none_or(|end| end > self.declared)
        {
            return Err(ChunkError::TooBig {
                declared: self.declared,
            });
        }
        if !data.is_empty() {
            let mut at = self.written;
            let mut rest = data;
            let file = self.handle()?;
            while !rest.is_empty() {
                let n = file.seek_write(rest, at)?;
                if n == 0 {
                    return Err(io::Error::from(io::ErrorKind::WriteZero).into());
                }
                at += n as u64;
                rest = &rest[n..];
            }
            self.written += len;
        }
        Ok(())
    }

    /// Completes the file: all declared bytes are there and on disk, and it is published
    /// under its final name. Returns the path it got (the name may carry a ` (N)` suffix).
    /// Blocking.
    pub fn finish(mut self) -> io::Result<PathBuf> {
        if self.written != self.declared {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!(
                    "the peer sent {} of the declared {} bytes",
                    self.written, self.declared
                ),
            ));
        }
        if self.written > 0 {
            self.handle()?.sync_all()?;
        }
        // The handle must be closed before Windows allows the move.
        self.release();
        let entry = fs::symlink_metadata(self.staged_path())?;
        if !Self::is_reserved(&entry, self.declared) {
            return Err(io::Error::other(
                "the file was replaced before it was completed",
            ));
        }
        let published = self
            .staging
            .publish(&self.name, &self.wanted, self.planned.as_deref())?;
        self.done = true;
        Ok(self.staging.dest.path.join(published))
    }
}

impl Drop for Partial {
    fn drop(&mut self) {
        self.release();
        if self.done {
            return;
        }
        let path = self.staged_path();
        if fs::symlink_metadata(&path).is_ok_and(|meta| Self::is_reserved(&meta, self.written)) {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_become_valid_on_windows_and_stay_stable() {
        assert_eq!(file_system_name("photo.jpg"), "photo.jpg");
        assert_eq!(file_system_name("a:b?.txt"), "a_b_.txt");
        assert_eq!(file_system_name("nul.txt"), "_nul.txt");
        assert_eq!(file_system_name("COM1"), "_COM1");
        assert_eq!(file_system_name("report. "), "report");
        assert_eq!(file_system_name("..."), "_");
        let once = file_system_name("a|b.");
        assert_eq!(file_system_name(&once), once);
    }

    #[test]
    fn a_session_stages_publishes_and_never_replaces() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("x.txt"), "old").unwrap();
        let dest = DestDir::open(temp.path()).unwrap();
        let staging = dest.staging().unwrap();
        let mut partial = staging.create("x.txt", 4).unwrap();
        partial.write_at(4, 0, b"new!").unwrap();
        let path = partial.finish().unwrap();
        assert!(path.ends_with("x (1).txt"));
        assert_eq!(std::fs::read(temp.path().join("x.txt")).unwrap(), b"old");
        assert_eq!(std::fs::read(path).unwrap(), b"new!");
        drop(staging);
        let leftovers = std::fs::read_dir(temp.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().starts_with(STAGING_PREFIX))
            .count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn an_unfinished_partial_removes_its_file() {
        let temp = tempfile::tempdir().unwrap();
        let dest = DestDir::open(temp.path()).unwrap();
        let staging = dest.staging().unwrap();
        let mut partial = staging.create("a.bin", 8).unwrap();
        partial.write_at(8, 0, b"1234").unwrap();
        let staged = partial.staged_path();
        drop(partial);
        assert!(!staged.exists());
    }
}
