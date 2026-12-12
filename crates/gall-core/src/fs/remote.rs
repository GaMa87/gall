//! Archives on the web, browsed without downloading them: a zip keeps its directory at
//! the end, so a few HTTP range requests list it, and opening one member fetches just
//! that member's bytes. ISO and 7z work the same way; tar is read from the start.
//!
//! A remote archive appears in the file system as a small *stub* file in the cache,
//! named like the archive (`…/remote-archives/<hash>/photos.zip`). Everything that
//! reads archives opens it through [`url_of`] and [`RangeReader`] instead of reading
//! the stub, so the folder views, previews and copying need no special case.
//!
//! The HTTP client lives in the application (`set_fetcher`): this crate stays free of
//! networking, and tests use a fetcher that serves bytes from memory.

use crate::error::{CoreError, IoContext, Result};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// First line of a stub file.
const MAGIC: &str = "gall-remote-archive 1";
/// Bytes fetched per request; also the unit of the block cache.
const BLOCK: u64 = 256 * 1024;
/// Blocks kept in memory across all remote archives (64 MiB).
const CACHED_BLOCKS: usize = 256;

/// Fetches byte ranges over HTTP(S). Implemented by the application.
pub trait RangeFetcher: Send + Sync {
    /// The total size, and whether the server answers range requests.
    fn probe(&self, url: &str) -> io::Result<(u64, bool)>;
    /// Bytes `start..start + len` (fewer only at the end of the file).
    fn fetch(&self, url: &str, start: u64, len: u64) -> io::Result<Vec<u8>>;
}

static FETCHER: OnceLock<Box<dyn RangeFetcher>> = OnceLock::new();

/// Installs the HTTP client (once, at startup).
pub fn set_fetcher(f: Box<dyn RangeFetcher>) {
    let _ = FETCHER.set(f);
}

fn fetcher() -> io::Result<&'static dyn RangeFetcher> {
    FETCHER
        .get()
        .map(|f| f.as_ref())
        .ok_or_else(|| io::Error::other("remote archives are not available"))
}

/// A remote archive: its address and size.
#[derive(Debug, Clone, PartialEq)]
pub struct Remote {
    pub url: String,
    pub len: u64,
}

fn root_cell() -> &'static Mutex<Option<PathBuf>> {
    static R: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(dirs::cache_dir().map(|c| c.join("gall").join("remote-archives"))))
}

/// The folder that holds stub files.
pub fn stub_root() -> Option<PathBuf> {
    root_cell().lock().unwrap().clone()
}

/// One stub folder for the whole test process (tests run in parallel).
#[cfg(test)]
pub(crate) fn test_stub_root() -> &'static Path {
    static T: OnceLock<PathBuf> = OnceLock::new();
    T.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap().keep();
        *root_cell().lock().unwrap() = Some(dir.clone());
        dir
    })
}

/// The file name a URL's archive gets: its last path segment, query and fragment cut,
/// percent-escapes decoded, and anything unsafe in a file name replaced.
pub fn file_name_of(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let path = rest.split(['?', '#']).next()?;
    let (_, path) = path.split_once('/')?;
    let last = path.rsplit('/').find(|s| !s.is_empty())?;
    let decoded = percent_decode(last);
    let clean: String = decoded
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let clean = clean.trim_matches([' ', '.']).to_string();
    (!clean.is_empty()).then_some(clean)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = std::str::from_utf8(&b[i + 1..i + 3]).ok();
            if let Some(v) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Checks `url` (http or https, a name Gall can browse, a server that answers range
/// requests) and creates its stub. Returns the stub's path, to navigate into.
pub fn open(url: &str) -> Result<PathBuf> {
    let url = url.trim();
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://")) {
        return Err(CoreError::Other(
            "Only http:// and https:// addresses can be opened".into(),
        ));
    }
    let name = file_name_of(url)
        .ok_or_else(|| CoreError::Other("The address does not name a file".into()))?;
    let format = super::archive::detect(Path::new(&name)).map(|(f, _)| f);
    if !format.is_some_and(super::archive_view::browsable) {
        return Err(CoreError::Other(format!(
            "“{name}” is not an archive Gall can browse"
        )));
    }
    if format == Some(super::archive::ArchiveFormat::Rar) {
        return Err(CoreError::Other(
            "RAR archives cannot be read from a web address; download it first".into(),
        ));
    }
    let (len, ranges) = fetcher()
        .and_then(|f| f.probe(url))
        .map_err(|e| CoreError::Other(format!("{url}: {e}")))?;
    if !ranges {
        return Err(CoreError::Other(
            "The server does not allow reading part of the file, so it would have to be downloaded whole".into(),
        ));
    }
    let root = stub_root().ok_or_else(|| CoreError::Other("no cache folder".into()))?;
    write_stub(&root, url, &name, len)
}

pub(crate) fn write_stub(root: &Path, url: &str, name: &str, len: u64) -> Result<PathBuf> {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut h);
    let dir = root.join(format!("{:016x}", h.finish()));
    fs::create_dir_all(&dir).ctx("create", &dir)?;
    let stub = dir.join(name);
    let body = format!("{MAGIC}\n{url}\n{len}\n");
    // Rewritten each time: the size may have changed, and the stamp with it, so the
    // archive's cached listing is read again.
    if fs::read_to_string(&stub).ok().as_deref() != Some(body.as_str()) {
        fs::write(&stub, body).ctx("write", &stub)?;
        evict_url(url);
    }
    Ok(stub)
}

/// The remote archive a stub stands for; None for every other path (a quick prefix
/// check first, so ordinary archives pay nothing).
pub fn url_of(path: &Path) -> Option<Remote> {
    let root = stub_root()?;
    if !path.starts_with(&root) {
        return None;
    }
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > 16 * 1024 {
        return None;
    }
    let text = fs::read_to_string(path).ok()?;
    let mut lines = text.lines();
    if lines.next()? != MAGIC {
        return None;
    }
    let url = lines.next()?.to_string();
    let len = lines.next()?.parse().ok()?;
    Some(Remote { url, len })
}

type BlockKey = (String, u64, u64);

/// Blocks fetched recently, shared by every reader (listing, then extracting, then
/// previewing the same archive fetch each block once).
struct BlockCache {
    blocks: HashMap<BlockKey, Arc<Vec<u8>>>,
    order: VecDeque<BlockKey>,
}

fn block_cache() -> &'static Mutex<BlockCache> {
    static C: OnceLock<Mutex<BlockCache>> = OnceLock::new();
    C.get_or_init(|| {
        Mutex::new(BlockCache {
            blocks: HashMap::new(),
            order: VecDeque::new(),
        })
    })
}

fn evict_url(url: &str) {
    let mut c = block_cache().lock().unwrap();
    c.blocks.retain(|(u, _, _), _| u != url);
    c.order.retain(|(u, _, _)| u != url);
}

fn block(url: &str, n: u64, len: u64) -> io::Result<Arc<Vec<u8>>> {
    let key = (url.to_string(), len, n);
    if let Some(b) = block_cache().lock().unwrap().blocks.get(&key) {
        return Ok(b.clone());
    }
    let start = n * BLOCK;
    let want = BLOCK.min(len.saturating_sub(start));
    let data = Arc::new(fetcher()?.fetch(url, start, want)?);
    if (data.len() as u64) < want {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "the server sent fewer bytes than asked for",
        ));
    }
    let mut c = block_cache().lock().unwrap();
    if c.blocks.insert(key.clone(), data.clone()).is_none() {
        c.order.push_back(key);
    }
    while c.order.len() > CACHED_BLOCKS {
        if let Some(old) = c.order.pop_front() {
            c.blocks.remove(&old);
        }
    }
    Ok(data)
}

/// Reads a remote archive like a file, a block per request.
pub struct RangeReader {
    url: String,
    len: u64,
    pos: u64,
}

impl RangeReader {
    pub fn open(remote: &Remote) -> Result<Self> {
        fetcher().map_err(|e| CoreError::Other(e.to_string()))?;
        Ok(Self {
            url: remote.url.clone(),
            len: remote.len,
            pos: 0,
        })
    }
}

impl Read for RangeReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.len || buf.is_empty() {
            return Ok(0);
        }
        let n = self.pos / BLOCK;
        let data = block(&self.url, n, self.len)?;
        let off = (self.pos - n * BLOCK) as usize;
        let take = buf.len().min(data.len().saturating_sub(off));
        buf[..take].copy_from_slice(&data[off..off + take]);
        self.pos += take as u64;
        Ok(take)
    }
}

impl Seek for RangeReader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let next = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(by) => self.len.checked_add_signed(by),
            SeekFrom::Current(by) => self.pos.checked_add_signed(by),
        };
        self.pos = next.ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        Ok(self.pos)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Serves registered URLs from memory and counts requests.
    pub(crate) struct MemoryFetcher {
        pub files: Mutex<HashMap<String, Vec<u8>>>,
        pub requests: AtomicUsize,
    }

    impl RangeFetcher for &'static MemoryFetcher {
        fn probe(&self, url: &str) -> io::Result<(u64, bool)> {
            let f = self.files.lock().unwrap();
            let data = f.get(url).ok_or(io::ErrorKind::NotFound)?;
            Ok((data.len() as u64, true))
        }
        fn fetch(&self, url: &str, start: u64, len: u64) -> io::Result<Vec<u8>> {
            self.requests.fetch_add(1, Ordering::Relaxed);
            let f = self.files.lock().unwrap();
            let data = f.get(url).ok_or(io::ErrorKind::NotFound)?;
            let s = (start as usize).min(data.len());
            let e = (s + len as usize).min(data.len());
            Ok(data[s..e].to_vec())
        }
    }

    /// The one fetcher of the test process (the fetcher can be set once).
    pub(crate) fn memory() -> &'static MemoryFetcher {
        static M: OnceLock<&'static MemoryFetcher> = OnceLock::new();
        M.get_or_init(|| {
            let m: &'static MemoryFetcher = Box::leak(Box::new(MemoryFetcher {
                files: Mutex::new(HashMap::new()),
                requests: AtomicUsize::new(0),
            }));
            set_fetcher(Box::new(m));
            m
        })
    }

    #[test]
    fn names_come_from_the_last_segment() {
        assert_eq!(
            file_name_of("https://x.org/a/b/My%20Photos.zip?dl=1#top").as_deref(),
            Some("My Photos.zip")
        );
        assert_eq!(
            file_name_of("https://x.org/a/b.iso/").as_deref(),
            Some("b.iso")
        );
        assert_eq!(file_name_of("https://x.org/").as_deref(), None);
        assert_eq!(file_name_of("https://x.org/%2e%2e").as_deref(), None);
        assert_eq!(
            file_name_of("https://x.org/a%2Fb.zip").as_deref(),
            Some("a_b.zip")
        );
        assert_eq!(file_name_of("no scheme"), None);
    }

    #[test]
    fn reader_reads_and_seeks_across_blocks() {
        let m = memory();
        let data: Vec<u8> = (0..(BLOCK as usize * 2 + 100))
            .map(|i| (i % 251) as u8)
            .collect();
        m.files
            .lock()
            .unwrap()
            .insert("https://t/reader.bin".into(), data.clone());
        let mut r = RangeReader::open(&Remote {
            url: "https://t/reader.bin".into(),
            len: data.len() as u64,
        })
        .unwrap();
        r.seek(SeekFrom::Start(BLOCK - 10)).unwrap();
        let mut buf = vec![0u8; 30];
        r.read_exact(&mut buf).unwrap();
        assert_eq!(buf, data[BLOCK as usize - 10..BLOCK as usize + 20]);
        r.seek(SeekFrom::End(-5)).unwrap();
        let mut tail = Vec::new();
        r.read_to_end(&mut tail).unwrap();
        assert_eq!(tail, data[data.len() - 5..]);
    }

    #[test]
    fn stubs_round_trip_and_ordinary_files_are_not_remote() {
        let root = test_stub_root();
        let stub = write_stub(root, "https://h/a.zip", "a.zip", 1234).unwrap();
        assert_eq!(
            url_of(&stub),
            Some(Remote {
                url: "https://h/a.zip".into(),
                len: 1234
            })
        );
        let t = tempfile::tempdir().unwrap();
        let other = t.path().join("plain.zip");
        fs::write(&other, b"PK").unwrap();
        assert_eq!(url_of(&other), None);
    }

    #[test]
    fn block_cache_does_not_serve_stale_shorter_block_after_remote_grows() {
        let m = memory();
        let url = "https://t/growing-archive.zip";
        let v1 = vec![0x11u8; 1000];
        m.files.lock().unwrap().insert(url.into(), v1.clone());
        let mut r1 = RangeReader::open(&Remote {
            url: url.into(),
            len: v1.len() as u64,
        })
        .unwrap();
        let mut got1 = Vec::new();
        r1.read_to_end(&mut got1).unwrap();
        assert_eq!(got1, v1);

        let v2: Vec<u8> = (0..5000).map(|i| (i % 251) as u8).collect();
        m.files.lock().unwrap().insert(url.into(), v2.clone());
        let mut r2 = RangeReader::open(&Remote {
            url: url.into(),
            len: v2.len() as u64,
        })
        .unwrap();
        r2.seek(SeekFrom::Start(4978)).unwrap();
        let mut tail = vec![0u8; 22];
        r2.read_exact(&mut tail).unwrap();
        assert_eq!(tail, v2[4978..5000]);
    }
}
