//! Reading one archive member by byte range, for players that seek (`<video>` and
//! `<audio>` previews). The player gets bytes long before the whole member is out:
//!
//! - ISO images and zip members stored without compression or encryption are read in
//!   place: any byte is one seek away, so seeking is instant even in a 4 GB file.
//! - Other members are extracted in the background into the member cache while the
//!   player reads what has arrived; a read past that point waits for it. When the
//!   extraction ends the file stays cached, so the next preview, copy or open of the
//!   member uses it at once. Nobody reading for a while stops the extraction.

use super::*;
use std::io::Seek;
use std::sync::Condvar;
use std::time::Instant;

/// A read past the extracted part gives up after this long without progress.
const WAIT: Duration = Duration::from_secs(60);
/// An extraction no player has read from for this long is stopped.
const ABANDONED: Duration = Duration::from_secs(15);

/// One member, readable at any offset.
pub struct MemberStream {
    pub len: u64,
    /// The member's file name (for the content type).
    pub name: String,
    kind: Kind,
}

enum Kind {
    /// Stored bytes inside the archive: (offset in the archive, length) per extent.
    Direct {
        src: Mutex<Box<dyn Source>>,
        extents: Vec<(u64, u64)>,
    },
    /// Already extracted into the cache.
    File(Mutex<fs::File>),
    /// Being extracted.
    Growing(Arc<Growing>),
}

struct Growing {
    state: Mutex<Progress>,
    arrived: Condvar,
    reader: Mutex<fs::File>,
    readers: Mutex<(usize, Instant)>,
}

#[derive(Default)]
struct Progress {
    written: u64,
    done: Option<std::result::Result<(), String>>,
}

impl Drop for MemberStream {
    fn drop(&mut self) {
        if let Kind::Growing(g) = &self.kind {
            let mut r = g.readers.lock().unwrap();
            r.0 = r.0.saturating_sub(1);
            r.1 = Instant::now();
        }
    }
}

type Key = (PathBuf, String);

fn running() -> &'static Mutex<HashMap<Key, Arc<Growing>>> {
    static R: OnceLock<Mutex<HashMap<Key, Arc<Growing>>>> = OnceLock::new();
    R.get_or_init(Default::default)
}

/// Opens the member at a virtual path (`…/a.zip/clip.mp4`) for reading by range.
pub fn open(path: &Path) -> Result<MemberStream> {
    let (archive, inner) = split(path)
        .filter(|(_, inner)| !inner.is_empty())
        .ok_or_else(|| CoreError::NotFound(path.to_path_buf()))?;
    let (items, unique_files) = index_info(&archive)?;
    let item = items
        .binary_search_by(|it| it.name.as_str().cmp(&inner))
        .ok()
        .map(|at| &items[at])
        .filter(|it| !it.is_dir)
        .ok_or_else(|| CoreError::NotFound(path.to_path_buf()))?;
    let len = item.size;
    let name = inner.rsplit('/').next().unwrap_or(&inner).to_string();
    let (format, _) = detect(&archive).ok_or_else(|| not_archive(&archive))?;
    if let Some(extents) = stored_extents(&archive, format, &inner)? {
        let src = Mutex::new(open_source(&archive)?);
        return Ok(MemberStream {
            len,
            name,
            kind: Kind::Direct { src, extents },
        });
    }
    let temp = std::env::temp_dir();
    let cache = resolve_cache_paths(user_cache_dir(), &temp, process_fallback_cache_base)?;
    validate_private_dir(&cache.base)?;
    let root = cache_root_in(&cache.base, &archive)?;
    let members = member_paths(&items);
    let target = root.join("entries").join(&members[&inner]);
    let cached = fs::symlink_metadata(&target).is_ok()
        && validate_private_file(&target).is_ok_and(|m| m.len() == len);
    // A tar with a repeated name keeps its last entry, which only a full pass finds.
    let tar_like = !matches!(
        format,
        ArchiveFormat::Zip | ArchiveFormat::SevenZ | ArchiveFormat::Rar | ArchiveFormat::Iso
    );
    if cached || (tar_like && !unique_files) {
        let real = if cached {
            target
        } else {
            materialize(&[path.to_path_buf()])?.remove(0)
        };
        let file = crate::fs::open_regular(&real).ctx("open", &real)?;
        return Ok(MemberStream {
            len,
            name,
            kind: Kind::File(Mutex::new(file)),
        });
    }
    let key = (archive.clone(), inner.clone());
    let mut run = running().lock().unwrap();
    let g = match run.get(&key) {
        Some(g) => g.clone(),
        None => {
            let g = start(
                &archive,
                &inner,
                format,
                &root,
                target,
                members[&inner].clone(),
            )?;
            run.insert(key, g.clone());
            g
        }
    };
    {
        let mut r = g.readers.lock().unwrap();
        r.0 += 1;
        r.1 = Instant::now();
    }
    Ok(MemberStream {
        len,
        name,
        kind: Kind::Growing(g),
    })
}

/// Where a member's bytes lie unchanged in the archive, if they do.
fn stored_extents(
    archive: &Path,
    format: ArchiveFormat,
    inner: &str,
) -> Result<Option<Vec<(u64, u64)>>> {
    let err = |what: &str, e: &dyn std::fmt::Display| CoreError::Other(format!("{what}: {e}"));
    match format {
        ArchiveFormat::Iso => {
            let mut src = open_source(archive)?;
            let items = crate::fs::iso::entries(&mut src).map_err(|e| err("iso", &e))?;
            Ok(items
                .into_iter()
                .rev()
                .find(|it| !it.is_dir && clean(&it.name).as_deref() == Some(inner))
                .map(|it| it.extents))
        }
        ArchiveFormat::Zip => {
            let mut z = zip::ZipArchive::new(open_source(archive)?).map_err(|e| err("zip", &e))?;
            let Some(i) = last_zip_index(&mut z, inner)? else {
                return Ok(None);
            };
            let f = z.by_index_raw(i).map_err(|e| err("zip", &e))?;
            if f.compression() != zip::CompressionMethod::Stored || f.encrypted() {
                return Ok(None);
            }
            Ok(f.data_start().map(|at| vec![(at, f.size())]))
        }
        _ => Ok(None),
    }
}

/// The last entry of a zip with this cleaned name (the one extraction keeps).
fn last_zip_index<R: Read + io::Seek>(
    z: &mut zip::ZipArchive<R>,
    inner: &str,
) -> Result<Option<usize>> {
    let mut found = None;
    for i in 0..z.len() {
        let f = z
            .by_index_data(i)
            .map_err(|e| CoreError::Other(format!("zip: {e}")))?;
        if f.enclosed_name()
            .and_then(|p| clean(&p.to_string_lossy()))
            .as_deref()
            == Some(inner)
            && !f.is_dir()
        {
            found = Some(i);
        }
    }
    Ok(found)
}

/// Starts extracting `inner` into a private staging file under `root`; it is moved to
/// `target` (the member cache) once complete.
fn start(
    archive: &Path,
    inner: &str,
    format: ArchiveFormat,
    root: &Path,
    target: PathBuf,
    member_rel: PathBuf,
) -> Result<Arc<Growing>> {
    ensure_private_dir(root)?;
    let (tmp, writer) = create_private_staging_file(root)?;
    let reader = fs::File::open(&tmp).ctx("open", &tmp)?;
    let g = Arc::new(Growing {
        state: Mutex::new(Progress::default()),
        arrived: Condvar::new(),
        reader: Mutex::new(reader),
        readers: Mutex::new((0, Instant::now())),
    });
    let (archive, inner, root) = (archive.to_path_buf(), inner.to_string(), root.to_path_buf());
    let g2 = g.clone();
    std::thread::Builder::new()
        .name("archive-stream".into())
        .spawn(move || {
            let guard = StagingFile(Some(tmp.clone()));
            let mut sink = Sink {
                file: writer,
                g: &g2,
            };
            let mut result = pump(&archive, &inner, format, &mut sink).and_then(|()| {
                drop(sink);
                let lock = extraction_lock(&root);
                let _held = lock.lock().unwrap();
                let entries = root.join("entries");
                ensure_private_dir(&entries)?;
                if let Some(parent) = member_rel.parent().filter(|p| !p.as_os_str().is_empty()) {
                    ensure_private_dir_chain(&entries, parent)?;
                }
                fs::rename(&tmp, &target).ctx("move", &target)
            });
            if result.is_ok() {
                guard.disarm();
            } else if let Err(e) = &result {
                log::debug!("archive stream of {inner} stopped: {e}");
            }
            let mut st = g2.state.lock().unwrap();
            st.done = Some(result.as_mut().map(|_| ()).map_err(|e| e.to_string()));
            drop(st);
            g2.arrived.notify_all();
            running().lock().unwrap().remove(&(archive, inner));
        })
        .map_err(|e| CoreError::Other(format!("thread: {e}")))?;
    Ok(g)
}

/// Writes extracted bytes and tells waiting readers; stops once nobody reads.
struct Sink<'g> {
    file: fs::File,
    g: &'g Growing,
}

impl io::Write for Sink<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        {
            let r = self.g.readers.lock().unwrap();
            if r.0 == 0 && r.1.elapsed() > ABANDONED {
                return Err(io::Error::other("no one is reading the stream any more"));
            }
        }
        let n = self.file.write(buf)?;
        self.g.state.lock().unwrap().written += n as u64;
        self.g.arrived.notify_all();
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

/// Decompresses one member into `sink`.
fn pump(
    archive: &Path,
    inner: &str,
    format: ArchiveFormat,
    sink: &mut dyn io::Write,
) -> Result<()> {
    let err = |what: &str, e: &dyn std::fmt::Display| CoreError::Other(format!("{what}: {e}"));
    let copy_err = |e: io::Error| CoreError::Other(format!("extract: {e}"));
    match format {
        ArchiveFormat::Zip => {
            let mut z = zip::ZipArchive::new(open_source(archive)?).map_err(|e| err("zip", &e))?;
            let i = last_zip_index(&mut z, inner)?
                .ok_or_else(|| CoreError::NotFound(virtual_path(archive, inner).into()))?;
            let mut f = zip_entry(&mut z, i, archive)?;
            io::copy(&mut f, sink).map_err(|e| {
                if password_for(archive).is_some() {
                    need_password(archive)
                } else {
                    copy_err(e)
                }
            })?;
        }
        ArchiveFormat::SevenZ => {
            let mut file = open_source(archive)?;
            let password = sevenz_password(archive);
            let ar = sevenz_rust2::Archive::read(&mut file, &password)
                .map_err(|e| sevenz_err(archive, e))?;
            let Some(at) = ar
                .files
                .iter()
                .rposition(|f| !f.is_directory() && clean(f.name()).as_deref() == Some(inner))
            else {
                return Err(CoreError::NotFound(virtual_path(archive, inner).into()));
            };
            let Some(block) = ar.stream_map.file_block_index.get(at).copied().flatten() else {
                return Ok(()); // an empty file
            };
            let mut cur = ar.stream_map.block_first_file_index[block];
            let threads = std::thread::available_parallelism().map_or(1, |n| n.get() as u32);
            sevenz_rust2::BlockDecoder::new(threads, block, &ar, &password, &mut file)
                .for_each_entries(&mut |_, data| {
                    let this = cur;
                    cur += 1;
                    if this == at {
                        io::copy(data, sink)?;
                        return Ok(false);
                    }
                    Ok(true)
                })
                .map_err(|e| sevenz_err(archive, e))?;
        }
        ArchiveFormat::Rar => {
            let mut reader = rar_open(archive)?;
            let id = reader
                .entries()
                .rev()
                .find(|e| !e.is_dir() && clean(e.name()).as_deref() == Some(inner))
                .map(|e| e.id())
                .ok_or_else(|| CoreError::NotFound(virtual_path(archive, inner).into()))?;
            reader
                .copy_entry_to(id, sink)
                .map_err(|e| rar_err(archive, e))?;
        }
        ArchiveFormat::Iso => unreachable!("ISO members are read in place"),
        _ => {
            let mut ar = tar::Archive::new(tar_stream(open_source(archive)?, format)?);
            for e in ar.entries().map_err(|e| err("tar", &e))? {
                let mut e = e.map_err(|e| err("tar", &e))?;
                let name = e.path().ok().and_then(|p| clean(&p.to_string_lossy()));
                if e.header().entry_type().is_file() && name.as_deref() == Some(inner) {
                    io::copy(&mut e, sink).map_err(copy_err)?;
                    return Ok(());
                }
            }
            return Err(CoreError::NotFound(virtual_path(archive, inner).into()));
        }
    }
    Ok(())
}

impl MemberStream {
    /// How the member is read: "direct", "file" or "growing" (for tests and logs).
    pub fn kind_name(&self) -> &'static str {
        match self.kind {
            Kind::Direct { .. } => "direct",
            Kind::File(_) => "file",
            Kind::Growing(_) => "growing",
        }
    }

    /// Reads bytes at `pos`; waits for a member that is still being extracted. Returns
    /// 0 at the end.
    pub fn read_at(&self, pos: u64, buf: &mut [u8]) -> io::Result<usize> {
        if pos >= self.len || buf.is_empty() {
            return Ok(0);
        }
        let want = buf
            .len()
            .min((self.len - pos).min(usize::MAX as u64) as usize);
        match &self.kind {
            Kind::Direct { src, extents } => {
                let Some((at, left)) = crate::fs::iso::locate(extents, pos) else {
                    return Ok(0);
                };
                let mut src = src.lock().unwrap();
                src.seek(io::SeekFrom::Start(at))?;
                let n = want.min(left.min(usize::MAX as u64) as usize);
                src.read(&mut buf[..n])
            }
            Kind::File(f) => {
                let mut f = f.lock().unwrap();
                f.seek(io::SeekFrom::Start(pos))?;
                f.read(&mut buf[..want])
            }
            Kind::Growing(g) => {
                let mut st = g.state.lock().unwrap();
                loop {
                    if st.written > pos {
                        break;
                    }
                    match &st.done {
                        Some(Err(e)) => return Err(io::Error::other(e.clone())),
                        Some(Ok(())) => return Ok(0),
                        None => {}
                    }
                    let (next, timeout) = g.arrived.wait_timeout(st, WAIT).unwrap();
                    st = next;
                    if timeout.timed_out() && st.written <= pos && st.done.is_none() {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                }
                let have = (st.written - pos).min(want as u64) as usize;
                drop(st);
                let mut f = g.reader.lock().unwrap();
                f.seek(io::SeekFrom::Start(pos))?;
                f.read(&mut buf[..have])
            }
        }
    }

    /// Fills `buf` from `pos` (fewer bytes only at the end).
    pub fn read_exact_at(&self, mut pos: u64, buf: &mut [u8]) -> io::Result<usize> {
        let mut got = 0;
        while got < buf.len() {
            let n = self.read_at(pos, &mut buf[got..])?;
            if n == 0 {
                break;
            }
            got += n;
            pos += n as u64;
        }
        Ok(got)
    }
}

/// The content type of a media file, by its name.
pub fn media_type(name: &str) -> &'static str {
    match name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("mp4" | "m4v") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mkv") => "video/x-matroska",
        Some("mov") => "video/quicktime",
        Some("ogv") => "video/ogg",
        Some("avi") => "video/x-msvideo",
        Some("mp3") => "audio/mpeg",
        Some("ogg" | "oga" | "opus") => "audio/ogg",
        Some("wav") => "audio/wav",
        Some("flac") => "audio/flac",
        Some("m4a") => "audio/mp4",
        Some("aac") => "audio/aac",
        _ => "application/octet-stream",
    }
}

/// Answers a `Range` request for a member: (status, headers, body). Open-ended ranges
/// are answered `max` bytes at a time, which players handle by asking again.
pub fn answer_range(
    s: &MemberStream,
    range: Option<&str>,
    max: u64,
) -> (u16, Vec<(&'static str, String)>, Vec<u8>) {
    let len = s.len;
    let mut headers = vec![
        ("Content-Type", media_type(&s.name).to_string()),
        ("Accept-Ranges", "bytes".to_string()),
        ("Cache-Control", "no-store".to_string()),
    ];
    let (status, start, end) = match range.and_then(|r| parse_range(r, len)) {
        Some((a, b)) => (206, a, b.min(a.saturating_add(max).saturating_sub(1))),
        None if range.is_some() && len > 0 => {
            headers.push(("Content-Range", format!("bytes */{len}")));
            return (416, headers, Vec::new());
        }
        // No range: the start, as a partial answer (the player asks for the rest).
        None if len > max => (206, 0, max - 1),
        None => (200, 0, len.saturating_sub(1)),
    };
    let count = if len == 0 { 0 } else { end - start + 1 };
    let mut body = vec![0u8; count as usize];
    match s.read_exact_at(start, &mut body) {
        Ok(n) => body.truncate(n),
        Err(e) => {
            log::debug!("archive stream read failed: {e}");
            return (500, headers, Vec::new());
        }
    }
    if status == 206 {
        let end = start + body.len().max(1) as u64 - 1;
        headers.push(("Content-Range", format!("bytes {start}-{end}/{len}")));
    }
    (status, headers, body)
}

/// First range of a `Range: bytes=a-b` header (`a-` and `-n` included), clamped.
pub fn parse_range(header: &str, len: u64) -> Option<(u64, u64)> {
    let spec = header.trim().strip_prefix("bytes=")?;
    let (a, b) = spec.split(',').next()?.trim().split_once('-')?;
    if len == 0 {
        return None;
    }
    let (start, end) = if a.is_empty() {
        let n: u64 = b.parse().ok()?;
        if n == 0 {
            return None;
        }
        (len.saturating_sub(n), len - 1)
    } else {
        let start: u64 = a.parse().ok()?;
        let end = if b.is_empty() {
            len - 1
        } else {
            b.parse::<u64>().ok()?.min(len - 1)
        };
        (start, end)
    };
    (start <= end && start < len).then_some((start, end))
}
