//! Read-only ISO 9660 disc images (`.iso`): the directory tree and file contents,
//! with long names from Joliet (preferred) or Rock Ridge. Files are stored whole and
//! uncompressed, so any byte of a member is one seek away; that lets previews stream
//! straight from the image. UDF-only images (no ISO 9660 tree) are refused.

use std::collections::HashSet;
use std::io::{self, Read, Seek, SeekFrom};

const SECTOR: u64 = 2048;
/// Upper bound on entries read, so a crafted image cannot loop or exhaust memory.
const MAX_ENTRIES: usize = 4_000_000;
/// Deepest folder nesting followed (ISO 9660 allows 8; Rock Ridge images go deeper).
const MAX_DEPTH: usize = 64;

/// One file or folder of the image.
#[derive(Debug, Clone, PartialEq)]
pub struct IsoEntry {
    /// `/`-separated path inside the image, without a leading slash.
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    /// Epoch milliseconds.
    pub modified: Option<i64>,
    /// Where the bytes are: (byte offset in the image, length). Most files have one;
    /// files over 4 GiB are split into several extents.
    pub extents: Vec<(u64, u64)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Names {
    Joliet,
    /// ISO 9660 names, upgraded by Rock Ridge `NM` entries where present.
    Plain,
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("iso: {msg}"))
}

fn u32_le(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// Lists every entry of the image, folders included, in directory order.
pub fn entries<R: Read + Seek>(r: &mut R) -> io::Result<Vec<IsoEntry>> {
    // Volume descriptors start at sector 16 and end with type 255.
    let mut primary: Option<[u8; 34]> = None;
    let mut joliet: Option<[u8; 34]> = None;
    let mut sector = [0u8; SECTOR as usize];
    for n in 16..16 + 64 {
        r.seek(SeekFrom::Start(n * SECTOR))?;
        if r.read_exact(&mut sector).is_err() {
            break;
        }
        if &sector[1..6] != b"CD001" {
            break;
        }
        let mut root = [0u8; 34];
        root.copy_from_slice(&sector[156..190]);
        match sector[0] {
            1 if primary.is_none() => primary = Some(root),
            2 if matches!(&sector[88..91], b"%/@" | b"%/C" | b"%/E") => joliet = Some(root),
            255 => break,
            _ => {}
        }
    }
    let (root, names) = match (joliet, primary) {
        (Some(j), _) => (j, Names::Joliet),
        (None, Some(p)) => (p, Names::Plain),
        _ => {
            return Err(bad(
                "no ISO 9660 file system (UDF-only images are not supported)",
            ))
        }
    };
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let start = u32_le(&root, 2) as u64 * SECTOR;
    let len = u32_le(&root, 10) as u64;
    walk(r, start, len, "", names, 0, &mut seen, &mut out)?;
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn walk<R: Read + Seek>(
    r: &mut R,
    at: u64,
    len: u64,
    prefix: &str,
    names: Names,
    depth: usize,
    seen: &mut HashSet<u64>,
    out: &mut Vec<IsoEntry>,
) -> io::Result<()> {
    if depth > MAX_DEPTH || !seen.insert(at) {
        return Ok(()); // a loop or absurd depth: stop quietly
    }
    // A directory is at most a few MB; refuse a length that is clearly corrupt.
    if len > 64 << 20 {
        return Err(bad("directory too large"));
    }
    let mut data = vec![0u8; len as usize];
    r.seek(SeekFrom::Start(at))?;
    r.read_exact(&mut data)?;
    let mut subdirs: Vec<(u64, u64, String)> = Vec::new();
    // The entry whose last record said more extents follow.
    let mut more: Option<usize> = None;
    let mut i = 0usize;
    while i < data.len() {
        let rec_len = data[i] as usize;
        if rec_len == 0 {
            // Records never cross a sector: the rest of this sector is padding.
            i = (i / SECTOR as usize + 1) * SECTOR as usize;
            continue;
        }
        if rec_len < 34 || i + rec_len > data.len() {
            break;
        }
        let rec = &data[i..i + rec_len];
        i += rec_len;
        let name_len = rec[32] as usize;
        if 33 + name_len > rec.len() {
            continue;
        }
        let raw = &rec[33..33 + name_len];
        if raw == [0] || raw == [1] {
            continue; // "." and ".."
        }
        let flags = rec[25];
        let is_dir = flags & 0x02 != 0;
        let name = match names {
            Names::Joliet => joliet_name(raw),
            Names::Plain => {
                let su_start = 33 + name_len + (1 - name_len % 2);
                rock_ridge_name(rec.get(su_start..).unwrap_or(&[]))
                    .unwrap_or_else(|| plain_name(raw, is_dir))
            }
        };
        if name.is_empty() || name == "." || name == ".." || name.contains('/') {
            continue;
        }
        let full = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let extent = u32_le(rec, 2) as u64 * SECTOR;
        let size = u32_le(rec, 10) as u64;
        if is_dir {
            subdirs.push((extent, size, full.clone()));
        }
        // A file over 4 GiB is several records of one name; all but the last carry 0x80.
        if let Some(at) = more.take() {
            let last: &mut IsoEntry = &mut out[at];
            if !is_dir && last.name == full && last.extents.len() < 1024 {
                last.extents.push((extent, size));
                last.size += size;
                if flags & 0x80 != 0 {
                    more = Some(at);
                }
                continue;
            }
        }
        if out.len() >= MAX_ENTRIES {
            return Err(bad("too many entries"));
        }
        if !is_dir && flags & 0x80 != 0 {
            more = Some(out.len());
        }
        out.push(IsoEntry {
            name: full,
            is_dir,
            size: if is_dir { 0 } else { size },
            modified: record_time(&rec[18..25]),
            extents: if is_dir {
                Vec::new()
            } else {
                vec![(extent, size)]
            },
        });
    }
    for (at, len, name) in subdirs {
        walk(r, at, len, &name, names, depth + 1, seen, out)?;
    }
    Ok(())
}

fn joliet_name(raw: &[u8]) -> String {
    let units: Vec<u16> = raw
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_be_bytes(*c))
        .collect();
    let s = String::from_utf16_lossy(&units);
    strip_version(&s).to_string()
}

fn plain_name(raw: &[u8], is_dir: bool) -> String {
    let s = String::from_utf8_lossy(raw);
    let s = strip_version(&s);
    // "README." (a file without an extension) keeps no trailing dot.
    let s = if is_dir {
        s
    } else {
        s.strip_suffix('.').unwrap_or(s)
    };
    s.to_string()
}

fn strip_version(s: &str) -> &str {
    match s.rsplit_once(';') {
        Some((base, v)) if !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) => base,
        _ => s,
    }
}

/// The Rock Ridge alternate name (`NM` entries, possibly continued) in a System Use area.
fn rock_ridge_name(su: &[u8]) -> Option<String> {
    let mut i = 0;
    let mut name = Vec::new();
    let mut found = false;
    while i + 4 <= su.len() {
        let len = su[i + 2] as usize;
        if len < 4 || i + len > su.len() {
            break;
        }
        if &su[i..i + 2] == b"NM" && len >= 5 {
            let flags = su[i + 4];
            if flags & 0x06 != 0 {
                return None; // "." or ".." alias
            }
            name.extend_from_slice(&su[i + 5..i + len]);
            found = true;
            if flags & 0x01 == 0 {
                break; // not continued
            }
        }
        i += len;
    }
    found.then(|| String::from_utf8_lossy(&name).into_owned())
}

/// The 7-byte recording date of a directory record, as epoch milliseconds.
fn record_time(b: &[u8]) -> Option<i64> {
    use chrono::NaiveDate;
    let date = NaiveDate::from_ymd_opt(1900 + b[0] as i32, b[1] as u32, b[2] as u32)?;
    let t = date.and_hms_opt(b[3] as u32, b[4] as u32, b[5] as u32)?;
    let offset_min = (b[6] as i8) as i64 * 15;
    Some((t.and_utc().timestamp() - offset_min * 60) * 1000)
}

/// Reads one file's bytes from its extents, in order.
pub struct ExtentReader<'r, R> {
    inner: &'r mut R,
    extents: Vec<(u64, u64)>,
    next: usize,
    left: u64,
}

impl<'r, R: Read + Seek> ExtentReader<'r, R> {
    pub fn new(inner: &'r mut R, extents: &[(u64, u64)]) -> Self {
        Self {
            inner,
            extents: extents.to_vec(),
            next: 0,
            left: 0,
        }
    }
}

impl<R: Read + Seek> Read for ExtentReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.left == 0 {
            let Some(&(at, len)) = self.extents.get(self.next) else {
                return Ok(0);
            };
            self.next += 1;
            self.inner.seek(SeekFrom::Start(at))?;
            self.left = len;
        }
        let want = buf.len().min(self.left as usize);
        let n = self.inner.read(&mut buf[..want])?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.left -= n as u64;
        Ok(n)
    }
}

/// Where byte `pos` of a file lies in the image, and how many bytes follow it in the
/// same extent.
pub fn locate(extents: &[(u64, u64)], mut pos: u64) -> Option<(u64, u64)> {
    for &(at, len) in extents {
        if pos < len {
            return Some((at + pos, len - pos));
        }
        pos -= len;
    }
    None
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Cursor;

    /// A directory record.
    fn record(name: &[u8], extent: u32, size: u32, dir: bool, su: &[u8]) -> Vec<u8> {
        let pad = 1 - name.len() % 2;
        let len = 33 + name.len() + pad + su.len();
        let mut r = vec![0u8; len];
        r[0] = len as u8;
        r[2..6].copy_from_slice(&extent.to_le_bytes());
        r[6..10].copy_from_slice(&extent.to_be_bytes());
        r[10..14].copy_from_slice(&size.to_le_bytes());
        r[14..18].copy_from_slice(&size.to_be_bytes());
        r[18..25].copy_from_slice(&[124, 6, 15, 12, 30, 0, 0]); // 2024-06-15 12:30:00 UTC
        r[25] = if dir { 2 } else { 0 };
        r[32] = name.len() as u8;
        r[33..33 + name.len()].copy_from_slice(name);
        r[33 + name.len() + pad..].copy_from_slice(su);
        r
    }

    fn put(img: &mut Vec<u8>, sector: u64, bytes: &[u8]) {
        let at = (sector * SECTOR) as usize;
        if img.len() < at + bytes.len() {
            img.resize(
                (at + bytes.len()).div_ceil(SECTOR as usize) * SECTOR as usize,
                0,
            );
        }
        img[at..at + bytes.len()].copy_from_slice(bytes);
    }

    fn descriptor(kind: u8, root: &[u8], joliet: bool) -> Vec<u8> {
        let mut d = vec![0u8; SECTOR as usize];
        d[0] = kind;
        d[1..6].copy_from_slice(b"CD001");
        d[6] = 1;
        if joliet {
            d[88..91].copy_from_slice(b"%/E");
        }
        d[156..156 + root.len()].copy_from_slice(root);
        d
    }

    fn ucs2(s: &str) -> Vec<u8> {
        s.encode_utf16().flat_map(|u| u.to_be_bytes()).collect()
    }

    /// A small image: `readme.txt` ("hello iso") and `docs/notes.md` ("# notes"), with a
    /// Joliet tree when `joliet`, otherwise plain names with Rock Ridge long names.
    pub(crate) fn sample(joliet: bool) -> Vec<u8> {
        let mut img = Vec::new();
        // Sectors: 20 root, 21 docs, 22 readme data, 23 notes data.
        let name = |plain: &[u8], long: &str| -> (Vec<u8>, Vec<u8>) {
            if joliet {
                (ucs2(long), Vec::new())
            } else {
                let mut nm = vec![b'N', b'M', (5 + long.len()) as u8, 1, 0];
                nm.extend_from_slice(long.as_bytes());
                (plain.to_vec(), nm)
            }
        };
        let mut root = record(&[0], 20, SECTOR as u32, true, &[]);
        root.extend(record(&[1], 20, SECTOR as u32, true, &[]));
        let (n, su) = name(b"DOCS", "docs");
        root.extend(record(&n, 21, SECTOR as u32, true, &su));
        let (n, su) = name(b"README.TXT;1", "readme.txt");
        root.extend(record(&n, 22, 9, false, &su));
        put(&mut img, 20, &root);
        let mut docs = record(&[0], 21, SECTOR as u32, true, &[]);
        docs.extend(record(&[1], 20, SECTOR as u32, true, &[]));
        let (n, su) = name(b"NOTES.MD;1", "notes.md");
        docs.extend(record(&n, 23, 7, false, &su));
        put(&mut img, 21, &docs);
        put(&mut img, 22, b"hello iso");
        put(&mut img, 23, b"# notes");
        let root_rec = record(&[0], 20, SECTOR as u32, true, &[]);
        put(&mut img, 16, &descriptor(1, &root_rec, false));
        if joliet {
            put(&mut img, 17, &descriptor(2, &root_rec, true));
            put(&mut img, 18, &descriptor(255, &[], false));
        } else {
            put(&mut img, 17, &descriptor(255, &[], false));
        }
        img
    }

    #[test]
    fn reads_joliet_and_rock_ridge_trees() {
        for joliet in [true, false] {
            let img = sample(joliet);
            let mut c = Cursor::new(img);
            let all = entries(&mut c).unwrap();
            let names: Vec<_> = all.iter().map(|e| (e.name.as_str(), e.is_dir)).collect();
            assert_eq!(
                names,
                [
                    ("docs", true),
                    ("readme.txt", false),
                    ("docs/notes.md", false)
                ],
                "joliet={joliet}"
            );
            let readme = &all[1];
            assert_eq!(readme.size, 9);
            assert_eq!(readme.modified, Some(1_718_454_600_000));
            let mut text = String::new();
            ExtentReader::new(&mut c, &readme.extents)
                .read_to_string(&mut text)
                .unwrap();
            assert_eq!(text, "hello iso");
        }
    }

    #[test]
    fn plain_names_lose_version_and_trailing_dot() {
        assert_eq!(plain_name(b"README.;1", false), "README");
        assert_eq!(plain_name(b"A.TXT;1", false), "A.TXT");
        assert_eq!(plain_name(b"DIR", true), "DIR");
    }

    #[test]
    fn locates_bytes_across_extents() {
        let ex = [(1000, 10), (5000, 4)];
        assert_eq!(locate(&ex, 0), Some((1000, 10)));
        assert_eq!(locate(&ex, 9), Some((1009, 1)));
        assert_eq!(locate(&ex, 10), Some((5000, 4)));
        assert_eq!(locate(&ex, 14), None);
    }

    #[test]
    fn refuses_what_is_not_an_iso() {
        let mut c = Cursor::new(vec![0u8; 40 * SECTOR as usize]);
        assert!(entries(&mut c).is_err());
    }
}
