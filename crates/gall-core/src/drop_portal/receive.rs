//! Staging and verification for an incoming file.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Seek, Write},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::{Duration, SystemTime},
};

use sha2::{Digest, Sha256};
use tempfile::{Builder, NamedTempFile};

use super::MAX_READ_BYTES;

/// A sequential incoming file. The caller supplies the locally chosen target
/// and supplies the authenticated digest when finishing. Temporary staging is
/// discarded on drop. Checkpoint staging can be reopened by a later process.
pub struct IncomingFile {
    // Declared before `staging` so the worker stops before the file is dropped.
    writer: Option<BackgroundWriter>,
    staging: Staging,
    target: PathBuf,
    size: u64,
    hasher: Sha256,
    received: u64,
    write_failed: bool,
}

enum Staging {
    Temporary(NamedTempFile),
    Checkpoint {
        file: File,
        path: PathBuf,
        // A separate lock survives publication of the checkpoint.
        _lock: File,
    },
}

impl Staging {
    fn file(&mut self) -> &mut File {
        match self {
            Self::Temporary(temp) => temp.as_file_mut(),
            Self::Checkpoint { file, .. } => file,
        }
    }

    fn publish(self, target: PathBuf) -> io::Result<()> {
        match self {
            Self::Temporary(temp) => persist(temp, target),
            Self::Checkpoint {
                mut file,
                path,
                _lock,
            } => match rename_checkpoint(&path, &target) {
                Ok(()) => Ok(()),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::CrossesDevices | io::ErrorKind::Unsupported
                    ) =>
                {
                    let mut temp = temporary(&target)?;
                    file.rewind()?;
                    io::copy(&mut file, &mut temp)?;
                    sync_staged(temp.as_file())?;
                    persist(temp, target)?;
                    drop(file);
                    let _ = fs::remove_file(path);
                    Ok(())
                }
                Err(error) => Err(error),
            },
        }
    }

    fn discard(self) -> io::Result<()> {
        if let Self::Checkpoint { file, path, _lock } = self {
            drop(file);
            fs::remove_file(path)?;
        }
        Ok(())
    }
}

#[cfg(not(windows))]
fn rename_checkpoint(from: &Path, to: &Path) -> io::Result<()> {
    crate::fs::ops::rename_noreplace(from, to)
}

#[cfg(windows)]
fn rename_checkpoint(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "Kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    }

    let from: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
    let to: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: both paths are NUL-terminated and remain live for the call.
    // Flags zero disallows both replacement and copying across volumes.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn persist(temporary: NamedTempFile, target: PathBuf) -> io::Result<()> {
    temporary
        .persist_noclobber(target)
        .map_err(|error| error.error)?;
    Ok(())
}

/// Writes a staged file's data to the disk before it is renamed into place.
///
/// On macOS `File::sync_all` and `sync_data` issue `F_FULLFSYNC`, which also
/// empties the drive's cache and costs several milliseconds per file. The
/// rename only needs the data written before it, which `F_BARRIERFSYNC`
/// guarantees at a fraction of the cost. Volumes without barrier support
/// fall back to a full sync.
fn sync_staged(file: &File) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: the descriptor belongs to `file`, which outlives the call.
        if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_BARRIERFSYNC) } != -1 {
            return Ok(());
        }
    }
    file.sync_all()
}

fn temporary(target: &Path) -> io::Result<NamedTempFile> {
    let directory = target
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    Builder::new()
        .prefix(".gall-receive-")
        .tempfile_in(directory)
}

const CHECKPOINT_RETENTION: Duration = Duration::from_secs(60 * 60);

fn open_private(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || !super::offer::is_plain_entry(&metadata) {
        return Err(io::Error::other("Invalid Drop Portal checkpoint file"));
    }
    Ok(file)
}

#[cfg(unix)]
fn checkpoint_space(file: &File, _directory: &Path) -> Option<u64> {
    use std::{mem::MaybeUninit, os::fd::AsRawFd};

    let mut information = MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: the live file descriptor is borrowed and the output is valid for this call.
    if unsafe { libc::fstatvfs(file.as_raw_fd(), information.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: a successful fstatvfs call initialized the output.
    let information = unsafe { information.assume_init() };
    let available = u128::from(information.f_bavail) * u128::from(information.f_frsize);
    Some(u64::try_from(available).unwrap_or(u64::MAX))
}

#[cfg(windows)]
fn checkpoint_space(_file: &File, directory: &Path) -> Option<u64> {
    use std::{os::windows::ffi::OsStrExt, ptr};
    #[link(name = "Kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(
            directory: *const u16,
            available: *mut u64,
            total: *mut u64,
            free: *mut u64,
        ) -> i32;
    }

    let directory: Vec<_> = directory.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut available = 0;
    // SAFETY: the path is terminated and the output pointer stays live during the call.
    let success = unsafe {
        GetDiskFreeSpaceExW(
            directory.as_ptr(),
            &mut available,
            ptr::null_mut(),
            ptr::null_mut(),
        )
    };
    (success != 0).then_some(available)
}

#[cfg(not(any(unix, windows)))]
fn checkpoint_space(_file: &File, _directory: &Path) -> Option<u64> {
    None
}

fn lock_checkpoint(directory: &Path, key: &str) -> io::Result<File> {
    let lock = open_private(&directory.join(format!("{}.lock", &key[..2])))?;
    lock.try_lock().map_err(io::Error::from)?;
    Ok(lock)
}

pub fn prepare_checkpoints(directory: &Path) -> io::Result<()> {
    let builder = fs::DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = builder;
        builder.mode(0o700);
        builder
    };
    match builder.create(directory) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let metadata = directory.symlink_metadata()?;
    if !metadata.is_dir() || !super::offer::is_plain_entry(&metadata) {
        return Err(io::Error::other("Invalid Drop Portal checkpoint directory"));
    }
    let now = SystemTime::now();
    for entry in fs::read_dir(directory)?.flatten() {
        let path = entry.path();
        let Some(key) = path.file_stem().and_then(|name| name.to_str()) else {
            continue;
        };
        if path.extension().and_then(|ext| ext.to_str()) != Some("part")
            || key.len() != 64
            || !key.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            continue;
        }
        let Ok(_lock) = lock_checkpoint(directory, key) else {
            continue;
        };
        if let Ok(metadata) = path.symlink_metadata() {
            if metadata.is_file()
                && super::offer::is_plain_entry(&metadata)
                && metadata
                    .modified()
                    .ok()
                    .and_then(|modified| now.duration_since(modified).ok())
                    .is_some_and(|age| age >= CHECKPOINT_RETENTION)
            {
                let _ = fs::remove_file(&path);
            }
        }
    }
    Ok(())
}

pub(super) fn hash_file(file: impl Read) -> io::Result<(Sha256, u64)> {
    let mut hasher = Sha256::new();
    let mut reader = BufReader::with_capacity(128 * 1024, file);
    let mut received = 0;
    loop {
        let bytes = reader.fill_buf()?;
        if bytes.is_empty() {
            break;
        }
        let length = bytes.len();
        hasher.update(bytes);
        received += length as u64;
        reader.consume(length);
    }
    Ok((hasher, received))
}

impl IncomingFile {
    pub fn new(target: PathBuf, size: u64) -> io::Result<Self> {
        let staging = Staging::Temporary(temporary(&target)?);
        Ok(Self {
            writer: None,
            staging,
            target,
            size,
            hasher: Sha256::new(),
            received: 0,
            write_failed: false,
        })
    }

    pub(super) fn reopen(
        target: PathBuf,
        size: u64,
        directory: &Path,
        key: [u8; 32],
    ) -> io::Result<Self> {
        let key: String = key.iter().map(|byte| format!("{byte:02x}")).collect();
        let lock = lock_checkpoint(directory, &key)?;
        match target.symlink_metadata() {
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "Drop Portal destination exists",
                ))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let path = directory.join(format!("{key}.part"));
        let mut file = open_private(&path)?;
        let mut length = file.metadata()?.len();
        if length > size {
            file.set_len(0)?;
            length = 0;
        }
        if checkpoint_space(&file, directory).is_some_and(|available| available < size - length) {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "Drop Portal checkpoint volume is full",
            ));
        }
        let (hasher, received) = hash_file(&mut file)?;
        if received > size {
            return Err(io::Error::other(
                "Drop Portal checkpoint grew during recovery",
            ));
        }
        Ok(Self {
            writer: None,
            staging: Staging::Checkpoint {
                file,
                path,
                _lock: lock,
            },
            target,
            size,
            hasher,
            received,
            write_failed: false,
        })
    }

    pub fn received(&self) -> u64 {
        self.received
    }

    /// Writes the next contiguous chunk. The caller can resume at
    /// `received()` after a network interruption.
    pub fn append(&mut self, offset: u64, bytes: &[u8]) -> io::Result<()> {
        self.check_writable()?;
        if offset != self.received
            || bytes.is_empty()
            || bytes.len() > MAX_READ_BYTES as usize
            || bytes.len() as u64 > self.size - self.received
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid incoming file range",
            ));
        }

        if self.writer.is_none() && self.size - self.received >= BACKGROUND_MIN_BYTES {
            let file = self.staging.file().try_clone()?;
            let hasher = std::mem::take(&mut self.hasher);
            self.writer = Some(BackgroundWriter::start(file, hasher)?);
        }
        let result = match &mut self.writer {
            Some(writer) => writer.append(bytes),
            None => self.staging.file().write_all(bytes).map(|()| {
                self.hasher.update(bytes);
            }),
        };
        if let Err(error) = result {
            self.write_failed = true;
            return Err(error);
        }
        self.received += bytes.len() as u64;
        Ok(())
    }

    /// Publishes the complete verified file without clobbering a destination
    /// created while the transfer was running.
    pub fn finish(mut self, digest: [u8; 32]) -> io::Result<()> {
        self.check_writable()?;
        if self.received != self.size {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Incomplete incoming file",
            ));
        }
        if let Some(writer) = self.writer.take() {
            self.hasher = writer.finish()?;
        }
        let actual: [u8; 32] = std::mem::take(&mut self.hasher).finalize().into();
        if actual != digest {
            self.staging.discard()?;
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Incoming file checksum mismatch",
            ));
        }
        sync_staged(self.staging.file())?;
        self.staging.publish(self.target)
    }

    fn check_writable(&self) -> io::Result<()> {
        if self.write_failed {
            return Err(io::Error::other("Incoming file staging failed"));
        }
        Ok(())
    }
}

/// Files of at least this size are written and hashed on a worker thread.
const BACKGROUND_MIN_BYTES: u64 = 2 * MAX_READ_BYTES as u64;
/// Chunks waiting for the worker. Bounds memory to a few read buffers.
const QUEUED_CHUNKS: usize = 2;
/// Flushes written data in steps, so the sync before publishing stays short.
const SYNC_STEP: u64 = 64 * 1024 * 1024;

/// Writes and hashes a large incoming file on a worker, so network reads and
/// TLS decryption overlap with hashing and disk writes. Received bytes count
/// as staged once queued; a failed write fails the whole file.
struct BackgroundWriter {
    chunks: Option<mpsc::SyncSender<Vec<u8>>>,
    spare: mpsc::Receiver<Vec<u8>>,
    worker: Option<thread::JoinHandle<io::Result<Sha256>>>,
}

impl BackgroundWriter {
    fn start(mut file: File, mut hasher: Sha256) -> io::Result<Self> {
        let (chunks, queue) = mpsc::sync_channel::<Vec<u8>>(QUEUED_CHUNKS);
        let (recycle, spare) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("gall-drop-receive".into())
            .spawn(move || {
                let mut unsynced = 0;
                for chunk in queue {
                    file.write_all(&chunk)?;
                    hasher.update(&chunk);
                    unsynced += chunk.len() as u64;
                    if unsynced >= SYNC_STEP {
                        sync_staged(&file)?;
                        unsynced = 0;
                    }
                    let _ = recycle.send(chunk);
                }
                Ok(hasher)
            })?;
        Ok(Self {
            chunks: Some(chunks),
            spare,
            worker: Some(worker),
        })
    }

    fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        let mut chunk = self.spare.try_recv().unwrap_or_default();
        chunk.clear();
        chunk.extend_from_slice(bytes);
        let sent = self
            .chunks
            .as_ref()
            .is_some_and(|chunks| chunks.send(chunk).is_ok());
        if sent {
            return Ok(());
        }
        // The worker stopped after an error. Report that error.
        match self.join() {
            Err(error) => Err(error),
            Ok(_) => Err(io::Error::other("Incoming file staging failed")),
        }
    }

    /// Waits until every queued chunk is written and returns the hash.
    fn finish(mut self) -> io::Result<Sha256> {
        self.join()
    }

    fn join(&mut self) -> io::Result<Sha256> {
        self.chunks = None;
        self.worker
            .take()
            .ok_or_else(|| io::Error::other("Incoming file staging failed"))?
            .join()
            .map_err(|_| io::Error::other("Incoming file writer panicked"))?
    }
}

impl Drop for BackgroundWriter {
    fn drop(&mut self) {
        let _ = self.join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn only_publishes_after_verified_completion() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let target = directory.path().join("clip");
        let mut incoming = IncomingFile::new(target.clone(), 5)?;
        incoming.append(0, b"he")?;
        assert!(!target.exists());
        assert_eq!(
            incoming.append(1, b"llo").unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        incoming.append(incoming.received(), b"llo")?;
        incoming.finish(Sha256::digest(b"hello").into())?;
        assert_eq!(fs::read(target)?, b"hello");
        Ok(())
    }

    #[test]
    fn large_files_are_written_and_verified_in_the_background() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let chunk = vec![7; MAX_READ_BYTES as usize];
        let size = BACKGROUND_MIN_BYTES + 5;
        let mut expected = Vec::new();
        while (expected.len() as u64) < size {
            let length = (size - expected.len() as u64).min(chunk.len() as u64) as usize;
            expected.extend_from_slice(&chunk[..length]);
        }
        let digest: [u8; 32] = Sha256::digest(&expected).into();

        let target = directory.path().join("large");
        let mut incoming = IncomingFile::new(target.clone(), size)?;
        for part in expected.chunks(chunk.len()) {
            incoming.append(incoming.received(), part)?;
        }
        assert!(incoming.writer.is_some());
        assert!(!target.exists());
        incoming.finish(digest)?;
        assert_eq!(fs::read(&target)?, expected);

        // A mismatch and an abandoned transfer both leave nothing behind.
        let other = directory.path().join("other");
        let mut incoming = IncomingFile::new(other.clone(), size)?;
        for part in expected.chunks(chunk.len()) {
            incoming.append(incoming.received(), part)?;
        }
        let error = incoming.finish([0; 32]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        let mut incoming = IncomingFile::new(other.clone(), size)?;
        incoming.append(0, &chunk)?;
        drop(incoming);
        assert_eq!(fs::read_dir(directory.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn corrupt_or_incomplete_content_leaves_no_file() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let target = directory.path().join("clip");
        for (contents, expected) in [
            (b"y".as_slice(), io::ErrorKind::InvalidData),
            (b"".as_slice(), io::ErrorKind::UnexpectedEof),
        ] {
            let mut incoming = IncomingFile::new(target.clone(), 1)?;
            if !contents.is_empty() {
                incoming.append(0, contents)?;
            }
            assert_eq!(
                incoming
                    .finish(Sha256::digest(b"x").into())
                    .unwrap_err()
                    .kind(),
                expected
            );
            assert_eq!(fs::read_dir(directory.path())?.count(), 0);
        }
        Ok(())
    }

    #[test]
    fn drops_corrupt_recovered_checkpoints() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let target = directory.path().join("target");
        let key = [1; 32];
        let mut partial = IncomingFile::reopen(target.clone(), 5, directory.path(), key)?;
        partial.append(0, b"x")?;
        drop(partial);
        let mut partial = IncomingFile::reopen(target.clone(), 5, directory.path(), key)?;
        partial.append(1, b"ello")?;
        assert_eq!(
            partial
                .finish(Sha256::digest(b"hello").into())
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData,
        );
        assert!(!target.exists());
        let partial = IncomingFile::reopen(target, 5, directory.path(), key)?;
        assert_eq!(partial.received(), 0);
        Ok(())
    }

    #[test]
    fn checkpoint_publish_preserves_a_new_destination_and_the_partial() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let target = directory.path().join("target");
        let key = [2; 32];
        let mut partial = IncomingFile::reopen(target.clone(), 5, directory.path(), key)?;
        partial.append(0, b"hello")?;
        fs::write(&target, b"existing")?;
        let expected = Sha256::digest(b"hello").into();
        assert_eq!(
            partial.finish(expected).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(&target)?, b"existing");
        fs::remove_file(&target)?;
        let partial = IncomingFile::reopen(target.clone(), 5, directory.path(), key)?;
        assert_eq!(partial.received(), 5);
        partial.finish(expected)?;
        assert_eq!(fs::read(target)?, b"hello");
        Ok(())
    }

    #[test]
    fn destination_created_during_transfer_is_preserved() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let target = directory.path().join("clip");
        let incoming = IncomingFile::new(target.clone(), 0)?;
        fs::write(&target, b"existing")?;
        assert_eq!(
            incoming
                .finish(Sha256::digest(b"").into())
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(&target)?, b"existing");
        assert_eq!(fs::read_dir(directory.path())?.count(), 1);
        Ok(())
    }
}
