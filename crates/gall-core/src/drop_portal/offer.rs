//! Sender-side scoping of a local file selection.

use std::{
    collections::HashMap,
    fs::{File, Metadata, OpenOptions},
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::SystemTime,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{thumbnail, ReadRequest};

/// An upper bound on the number of open source handles per offer.
pub const MAX_OFFER_FILES: usize = 256;
pub(super) const MAX_OFFER_DEPTH: usize = 32;
pub(super) const MAX_OFFER_PATH_BYTES: usize = 1024;
const MAX_SCANNED_ENTRIES: usize = 4096;
const MAX_OFFER_ENTRIES: usize = 512;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfferedEntry {
    pub entry_id: u64,
    pub revision: u64,
    pub name: String,
    pub folders: Vec<String>,
    pub is_directory: bool,
    pub size: u64,
}

struct Source {
    file: File,
    modified: SystemTime,
    hasher: Sha256,
    hashed: u64,
}

/// A selection scoped to one offer ID. The session that owns this value must
/// check peer identity and expiration before serving any request.
pub struct Offer {
    id: u64,
    manifest: Vec<OfferedEntry>,
    sources: HashMap<u64, Mutex<Source>>,
    thumbnail_slot: Mutex<()>,
}

impl Offer {
    pub fn from_selection(selection: &[PathBuf]) -> io::Result<Self> {
        let random = ring::rand::generate::<[u8; 8]>(&ring::rand::SystemRandom::new())
            .map_err(|_| io::Error::other("Could not generate Drop Portal offer ID"))?;
        Self::new(u64::from_be_bytes(random.expose()), selection)
    }

    /// Captures the selected regular files and their relative folder names.
    pub fn new(id: u64, selection: &[PathBuf]) -> io::Result<Self> {
        if selection.is_empty() || selection.len() > MAX_OFFER_FILES {
            return Err(invalid_offer_size());
        }

        let mut offer = Self {
            id,
            manifest: Vec::new(),
            sources: HashMap::new(),
            thumbnail_slot: Mutex::new(()),
        };
        let mut remaining = MAX_SCANNED_ENTRIES;
        for path in selection {
            let metadata = path.symlink_metadata()?;
            if !is_plain_entry(&metadata) {
                return Err(invalid_source());
            }
            if metadata.is_dir() {
                let name = source_name(path)?.to_owned();
                let root = path.canonicalize()?;
                let parent = path
                    .parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
                    .unwrap_or_else(|| Path::new("."))
                    .canonicalize()?;
                if root != parent.join(&name) {
                    return Err(invalid_source());
                }
                offer.add_folder(&root, &mut vec![name], &mut remaining)?;
            } else {
                offer.add_file(path, &[])?;
            }
        }
        if offer.manifest.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "No files or folders to offer",
            ));
        }
        Ok(offer)
    }

    fn add_folder(
        &mut self,
        path: &Path,
        folders: &mut Vec<String>,
        remaining: &mut usize,
    ) -> io::Result<()> {
        if folders.len() > MAX_OFFER_DEPTH || path.canonicalize()? != path {
            return Err(invalid_source());
        }
        let previous_count = self.manifest.len();
        for entry in path.read_dir()? {
            *remaining = remaining.checked_sub(1).ok_or_else(invalid_offer_size)?;
            let child = entry?.path();
            let metadata = child.symlink_metadata()?;
            if !is_plain_entry(&metadata) {
                continue;
            }
            if metadata.is_dir() {
                folders.push(source_name(&child)?.to_owned());
                self.add_folder(&child, folders, remaining)?;
                folders.pop();
            } else {
                if child.canonicalize()? != child {
                    return Err(invalid_source());
                }
                self.add_file(&child, folders)?;
            }
        }
        if self.manifest.len() == previous_count {
            let (name, parents) = folders.split_last().expect("offered folder has a name");
            self.add_entry(name, parents, true, 0)?;
        }
        Ok(())
    }

    fn add_file(&mut self, path: &Path, folders: &[String]) -> io::Result<()> {
        if self.sources.len() >= MAX_OFFER_FILES {
            return Err(invalid_offer_size());
        }
        let name = source_name(path)?;
        let file = open_source(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || !is_plain_entry(&metadata) {
            return Err(invalid_source());
        }
        let modified = metadata.modified()?;
        let id = self.add_entry(name, folders, false, metadata.len())?;
        self.sources.insert(
            id,
            Mutex::new(Source {
                file,
                modified,
                hasher: Sha256::new(),
                hashed: 0,
            }),
        );
        Ok(())
    }

    fn add_entry(
        &mut self,
        name: &str,
        folders: &[String],
        is_directory: bool,
        size: u64,
    ) -> io::Result<u64> {
        if self.manifest.len() >= MAX_OFFER_ENTRIES {
            return Err(invalid_offer_size());
        }
        if folders.iter().map(|folder| folder.len() + 1).sum::<usize>() + name.len()
            > MAX_OFFER_PATH_BYTES
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Offered path is too long",
            ));
        }
        let entry_id = self.manifest.len() as u64;
        self.manifest.push(OfferedEntry {
            entry_id,
            revision: 1,
            name: name.to_owned(),
            folders: folders.to_vec(),
            is_directory,
            size,
        });
        Ok(entry_id)
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn manifest(&self) -> &[OfferedEntry] {
        &self.manifest
    }

    /// Returns the digest once reads have covered the complete entry.
    pub fn digest(&self, offer_id: u64, entry_id: u64, revision: u64) -> io::Result<[u8; 32]> {
        let (entry, source) = self.resolve(offer_id, entry_id)?;
        if entry.revision != revision {
            return Err(source_changed());
        }
        source.check(entry.size)?;
        if source.hashed != entry.size {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Offered file has unread ranges",
            ));
        }
        Ok(source.hasher.clone().finalize().into())
    }

    pub(super) fn image_preview(
        &self,
        offer_id: u64,
        entry_id: u64,
        revision: u64,
    ) -> io::Result<Vec<u8>> {
        // Keep decoder memory bounded independently of byte-range traffic.
        let _thumbnail = self.thumbnail_slot.try_lock().map_err(|_| {
            io::Error::new(
                io::ErrorKind::WouldBlock,
                "Drop Portal thumbnail worker is busy",
            )
        })?;
        let (entry, mut source) = self.resolve(offer_id, entry_id)?;
        if entry.revision != revision {
            return Err(source_changed());
        }
        if !thumbnail::supports_name(&entry.name) || entry.size > thumbnail::MAX_SOURCE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Offered image cannot be previewed",
            ));
        }
        source.check(entry.size)?;
        source.file.seek(SeekFrom::Start(0))?;
        let mut bytes = vec![0; entry.size as usize];
        source.file.read_exact(&mut bytes)?;
        source.check(entry.size)?;
        drop(source);
        thumbnail::make_png(&bytes)
    }

    /// Fills a caller-owned buffer, which can be reused across requests.
    pub fn read(&self, request: ReadRequest, buffer: &mut Vec<u8>) -> io::Result<()> {
        buffer.clear();
        let (entry, mut source) = self.resolve(request.offer_id, request.entry_id)?;
        let range = request
            .checked_range(entry.revision, entry.size)
            .map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("Invalid offer read: {error:?}"),
                )
            })?;
        source.check(entry.size)?;
        source.file.seek(SeekFrom::Start(range.start))?;
        buffer.resize(request.length as usize, 0);
        let result = source
            .file
            .read_exact(buffer)
            .and_then(|()| source.check(entry.size));
        if result.is_err() {
            buffer.clear();
        } else if range.start <= source.hashed && source.hashed < range.end {
            // A reconnect may ask for bytes that were sent but never staged.
            // Hash only the suffix beyond the current contiguous prefix.
            let hashed_prefix = (source.hashed - range.start) as usize;
            source.hasher.update(&buffer[hashed_prefix..]);
            source.hashed = range.end;
        }
        result
    }

    fn resolve(
        &self,
        offer_id: u64,
        entry_id: u64,
    ) -> io::Result<(&OfferedEntry, MutexGuard<'_, Source>)> {
        let unknown = || io::Error::new(io::ErrorKind::NotFound, "Unknown offered file");
        if offer_id != self.id {
            return Err(unknown());
        }
        let index = usize::try_from(entry_id).map_err(|_| unknown())?;
        let entry = self.manifest.get(index).ok_or_else(unknown)?;
        let source = self.sources.get(&entry_id).ok_or_else(unknown)?;
        let source = source
            .lock()
            .map_err(|_| io::Error::other("Offered file is unavailable"))?;
        Ok((entry, source))
    }
}

impl Source {
    fn check(&self, size: u64) -> io::Result<()> {
        let metadata = self.file.metadata()?;
        if metadata.len() != size || metadata.modified()? != self.modified {
            return Err(source_changed());
        }
        Ok(())
    }
}

pub(super) fn is_plain_entry(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return false;
        }
    }
    metadata.is_file() || metadata.is_dir()
}

fn source_name(path: &Path) -> io::Result<&str> {
    path.file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Unsupported file name"))
}

pub(super) fn open_source(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0);
    }
    options.open(path)
}

fn invalid_offer_size() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "Drop Portal offer contains too many items",
    )
}

fn invalid_source() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "Offer requires regular files or folders",
    )
}

fn source_changed() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Offered file changed")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drop_portal::receive::IncomingFile;
    use std::fs;

    #[test]
    fn copies_selected_file_in_ranges_after_interruption() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let selected = directory.path().join("selected.txt");
        let other = directory.path().join("other.txt");
        let target = directory.path().join("target.txt");
        fs::write(&selected, b"hello")?;
        fs::write(&other, b"other")?;
        let offer = Offer::new(7, &[other, selected])?;
        let entry = offer.manifest()[1].clone();
        assert_eq!(entry.name, "selected.txt");
        assert!(offer.digest(7, entry.entry_id, entry.revision).is_err());
        let mut incoming = IncomingFile::new(target.clone(), entry.size)?;
        let mut buffer = Vec::new();
        let mut request = ReadRequest {
            offer_id: 7,
            entry_id: entry.entry_id,
            revision: entry.revision,
            offset: 0,
            length: 3,
        };
        offer.read(request, &mut buffer)?;
        incoming.append(0, &buffer[..2])?;

        request.offset = incoming.received();
        request.length = 3;
        offer.read(request, &mut buffer)?;
        incoming.append(request.offset, &buffer)?;
        assert_eq!(offer.sources[&0].lock().unwrap().hashed, 0);
        incoming.finish(offer.digest(7, entry.entry_id, entry.revision)?)?;
        assert_eq!(fs::read(target)?, b"hello");
        Ok(())
    }

    #[test]
    fn rejects_other_offers_unknown_entries_and_modified_files() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let file = directory.path().join("file");
        fs::write(&file, b"hello")?;
        let offer = Offer::new(7, std::slice::from_ref(&file))?;
        assert_eq!(
            offer.digest(8, 0, 1).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        assert_eq!(
            offer.digest(7, 1, 1).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        fs::write(file, b"longer")?;
        assert_eq!(
            offer.digest(7, 0, 1).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn replacing_source_path_does_not_redirect_reads() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let file = directory.path().join("file");
        fs::write(&file, b"hello")?;
        let offer = Offer::new(7, std::slice::from_ref(&file))?;
        fs::rename(&file, directory.path().join("old"))?;
        fs::write(file, b"other")?;
        offer.read(
            ReadRequest {
                offer_id: 7,
                entry_id: 0,
                revision: 1,
                offset: 0,
                length: 5,
            },
            &mut Vec::new(),
        )?;
        assert_eq!(
            offer.digest(7, 0, 1)?,
            <[u8; 32]>::from(Sha256::digest(b"hello"))
        );
        Ok(())
    }
}
