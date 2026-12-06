//! The freedesktop trash folders that can hold the items deleted from given paths.
//!
//! `trash::os_limited::list` looks for a trash folder at every mount point. On a network or FUSE
//! mount that lookup can take most of a minute (measured: 29 to 51 s on an rclone mount whose
//! folder cache had expired), even when the deleted files never were there. Undo knows where its
//! files came from, and the trash specification then leaves two places: the home trash and the
//! trash at the top of each file's own mount. Only those are read here.
//!
//! The Trash window uses the same reader to show the items on local drives at once, while the
//! full listing is still waiting for the network and FUSE mounts.

use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};

use chrono::TimeZone;

/// The items, deleted from any folder, in the trash folders that serve `paths`. Anything that
/// cannot be read is left out: the caller falls back to the full listing when an item is missing.
pub(crate) fn items_for(paths: &[PathBuf]) -> Vec<trash::TrashItem> {
    // Unit tests with their own trash must never read the user's.
    #[cfg(test)]
    if let Some(root) = crate::fs::ops::test_support::isolated_near_root() {
        let mut out = Vec::new();
        if let Some(root) = root {
            read_trash(&root, &root, true, &mut out);
        }
        return out;
    }
    let Ok(mounts) = std::fs::read("/proc/self/mounts") else {
        return Vec::new();
    };
    let mounts: Vec<PathBuf> = mount_table(&mounts).into_iter().map(|(m, _)| m).collect();
    // SAFETY: `getuid` has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    let mut out = Vec::new();
    if let Some(home) = home_trash() {
        // Paths in the home trash are absolute; a relative one counts from the data folder.
        if let Some(data) = home.parent() {
            read_trash(&home, data, true, &mut out);
        }
    }
    let mut topdirs: Vec<&Path> = paths
        .iter()
        .filter_map(|p| topdir(&resolve_existing(p.parent()?), &mounts))
        .collect();
    topdirs.sort_unstable();
    topdirs.dedup();
    for top in topdirs {
        for dir in volume_trashes(top, uid) {
            read_trash(&dir, top, false, &mut out);
        }
    }
    out
}

/// The items in the trash folders of local drives, and whether any mount was left out because
/// reading it may wait on a network: then only the full listing is complete.
pub(crate) fn local_items() -> (Vec<trash::TrashItem>, bool) {
    // Unit tests with their own trash must never read the user's.
    #[cfg(test)]
    if let Some(root) = crate::fs::ops::test_support::isolated_near_root() {
        let mut out = Vec::new();
        if let Some(root) = root {
            read_trash(&root, &root, true, &mut out);
        }
        return (out, false);
    }
    let Ok(table) = std::fs::read("/proc/self/mounts") else {
        return (Vec::new(), true);
    };
    let table = mount_table(&table);
    // SAFETY: `getuid` has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    let mut out = Vec::new();
    if let Some(home) = home_trash() {
        if let Some(data) = home.parent() {
            if !on_slow_mount(&resolve_existing_local(&home, &table), &table) {
                read_trash(&home, data, true, &mut out);
            }
        }
    }
    let mut tops: Vec<&Path> = table
        .iter()
        .map(|(m, _)| m.as_path())
        // Also a local drive mounted inside a network folder waits for the network.
        .filter(|m| !on_slow_mount(m, &table))
        .collect();
    tops.sort_unstable();
    tops.dedup();
    for top in tops {
        for dir in volume_trashes(top, uid) {
            read_trash(&dir, top, false, &mut out);
        }
    }
    let left_out = table.iter().any(|(_, fs)| is_slow_fs(fs));
    (out, left_out)
}

/// Filesystems whose files may be on a network: the network ones, every FUSE filesystem
/// (`fuseblk`, a local block device, is not one of them) and `autofs`, which mounts on access.
fn is_slow_fs(fs: &str) -> bool {
    fs == "autofs" || fs.starts_with("fuse.") || super::drives::NETWORK_FS.contains(&fs)
}

/// True when `path` is on, or below, a slow mount. Decided from the mount table alone, so that
/// asking never touches the mount.
fn on_slow_mount(path: &Path, table: &[(PathBuf, String)]) -> bool {
    table
        .iter()
        .any(|(mount, fs)| is_slow_fs(fs) && path.starts_with(mount))
}

/// `path` with its links resolved, unless it is on a slow mount already as written.
fn resolve_existing_local(path: &Path, table: &[(PathBuf, String)]) -> PathBuf {
    if on_slow_mount(path, table) {
        path.to_path_buf()
    } else {
        resolve_existing(path)
    }
}

fn home_trash() -> Option<PathBuf> {
    let set = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    set("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| set("HOME").map(|home| Path::new(&home).join(".local/share")))
        .map(|data| data.join("Trash"))
}

/// The mount points and their filesystem types in the text of `/proc/self/mounts`, which
/// escapes blanks and backslashes in a mount point as three octal digits.
fn mount_table(table: &[u8]) -> Vec<(PathBuf, String)> {
    table
        .split(|&b| b == b'\n')
        .filter_map(|line| {
            let mut fields = line.split(|&b| b == b' ').skip(1);
            let field = fields.next()?;
            let fs = String::from_utf8_lossy(fields.next().unwrap_or_default()).into_owned();
            let mut out = Vec::with_capacity(field.len());
            let mut at = 0;
            while at < field.len() {
                let escaped = (field[at] == b'\\')
                    .then(|| field.get(at + 1..at + 4))
                    .flatten()
                    .and_then(|digits| std::str::from_utf8(digits).ok())
                    .and_then(|digits| u8::from_str_radix(digits, 8).ok());
                match escaped {
                    Some(byte) => {
                        out.push(byte);
                        at += 4;
                    }
                    None => {
                        out.push(field[at]);
                        at += 1;
                    }
                }
            }
            Some((PathBuf::from(OsString::from_vec(out)), fs))
        })
        .collect()
}

/// The deepest mount point that contains `path`.
fn topdir<'a>(path: &Path, mounts: &'a [PathBuf]) -> Option<&'a Path> {
    mounts
        .iter()
        .map(PathBuf::as_path)
        .filter(|m| path.starts_with(m))
        .max_by_key(|m| m.as_os_str().len())
}

/// `path` with its links resolved as far as it still exists: the folder a file was deleted
/// from may be gone by now.
fn resolve_existing(path: &Path) -> PathBuf {
    for ancestor in path.ancestors() {
        if let Ok(real) = ancestor.canonicalize() {
            return match path.strip_prefix(ancestor) {
                Ok(rest) if !rest.as_os_str().is_empty() => real.join(rest),
                _ => real,
            };
        }
    }
    path.to_path_buf()
}

/// `$top/.Trash/$uid` (only inside a real, sticky `.Trash`) and `$top/.Trash-$uid`.
fn volume_trashes(top: &Path, uid: u32) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let shared = top.join(".Trash");
    if std::fs::symlink_metadata(&shared)
        .is_ok_and(|m| m.is_dir() && m.permissions().mode() & 0o1000 != 0)
    {
        out.push(shared.join(uid.to_string()));
    }
    out.push(top.join(format!(".Trash-{uid}")));
    out
}

/// `absolute`: whether a record may name an absolute place, as the specification allows in the
/// home trash only. The trash of a drive counts every place from its mount point, so a crafted
/// drive cannot propose a place outside itself.
fn read_trash(trash_dir: &Path, base: &Path, absolute: bool, out: &mut Vec<trash::TrashItem>) {
    let Ok(entries) = std::fs::read_dir(trash_dir.join("info")) else {
        return;
    };
    for entry in entries.flatten() {
        // Not a link or a folder: reading a pipe here could wait forever.
        if !entry.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        let info = entry.path();
        if info.extension().is_none_or(|e| e != "trashinfo") {
            continue;
        }
        let Ok(text) = std::fs::read(&info) else {
            continue;
        };
        if let Some(item) = parse_info(&text, info.into_os_string(), base, absolute) {
            out.push(item);
        }
    }
}

/// One `.trashinfo` file. The first `Path` and `DeletionDate` count; a file that is still being
/// written lacks one of them and is left out.
fn parse_info(text: &[u8], id: OsString, base: &Path, absolute: bool) -> Option<trash::TrashItem> {
    let mut lines = text.split(|&b| b == b'\n');
    if lines.next()?.trim_ascii() != b"[Trash Info]" {
        return None;
    }
    let (mut path, mut deleted) = (None, None);
    for line in lines {
        let Some(split) = line.iter().position(|&b| b == b'=') else {
            continue;
        };
        let value = line[split + 1..].trim_ascii();
        match line[..split].trim_ascii() {
            b"Path" if path.is_none() => path = Some(percent_decode(value)),
            b"DeletionDate" if deleted.is_none() => deleted = Some(value),
            _ => {}
        }
    }
    let path = PathBuf::from(OsString::from_vec(path?));
    if path.as_os_str().as_bytes().contains(&0)
        || (path.is_absolute() && !absolute)
        || (path.is_relative() && path.components().any(|c| c == Component::ParentDir))
    {
        return None;
    }
    let path = base.join(path);
    // The specification stores local time without a zone.
    let local = chrono::NaiveDateTime::parse_from_str(
        std::str::from_utf8(deleted?).ok()?,
        "%Y-%m-%dT%H:%M:%S",
    )
    .ok()?;
    let time_deleted = chrono::Local.from_local_datetime(&local).earliest()?;
    Some(trash::TrashItem {
        id,
        name: path.file_name()?.to_owned(),
        original_parent: path.parent()?.to_path_buf(),
        time_deleted: time_deleted.timestamp(),
    })
}

fn percent_decode(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        let escaped = (text[at] == b'%')
            .then(|| text.get(at + 1..at + 3))
            .flatten()
            .filter(|hex| hex.iter().all(u8::is_ascii_hexdigit))
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match escaped {
            Some(byte) => {
                out.push(byte);
                at += 3;
            }
            None => {
                out.push(text[at]);
                at += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_deepest_mount_serves_a_path() {
        let table =
            mount_table(b"x / btrfs rw 0 0\ny /mnt/My\\040Drive fuse.rclone rw 0 0\nz /mnt xfs");
        assert_eq!(table[1].1, "fuse.rclone");
        let mounts: Vec<PathBuf> = table.into_iter().map(|(m, _)| m).collect();
        assert_eq!(mounts[1], Path::new("/mnt/My Drive"));
        let top = |p: &str| topdir(Path::new(p), &mounts);
        assert_eq!(top("/tmp/a"), Some(Path::new("/")));
        assert_eq!(top("/mnt/a"), Some(Path::new("/mnt")));
        assert_eq!(top("/mnt/My Drive/a"), Some(Path::new("/mnt/My Drive")));
    }

    #[test]
    fn network_and_fuse_mounts_and_what_is_below_them_are_left_for_the_full_listing() {
        for fs in ["nfs4", "cifs", "fuse.rclone", "fuse.gvfsd-fuse", "autofs"] {
            assert!(is_slow_fs(fs), "{fs}");
        }
        for fs in ["btrfs", "ext4", "vfat", "ntfs3", "fuseblk", "tmpfs"] {
            assert!(!is_slow_fs(fs), "{fs}");
        }
        let table = mount_table(b"x / ext4\ny /mnt/cloud fuse.rclone\nz /mnt/cloud/usb vfat");
        assert!(!on_slow_mount(
            Path::new("/home/u/.local/share/Trash"),
            &table
        ));
        assert!(on_slow_mount(Path::new("/mnt/cloud"), &table));
        assert!(on_slow_mount(Path::new("/mnt/cloud/usb"), &table));
        assert!(!on_slow_mount(Path::new("/mnt/cloudy"), &table));
    }

    #[test]
    fn a_volume_trash_is_read_with_paths_relative_to_its_mount() {
        let top = tempfile::tempdir().unwrap();
        let info = top.path().join(".Trash-7").join("info");
        std::fs::create_dir_all(&info).unwrap();
        std::fs::write(
            info.join("a b.trashinfo"),
            "[Trash Info]\nPath=docs/a%20b%3Dc.txt\nDeletionDate=2026-01-02T03:04:05\n",
        )
        .unwrap();
        // Still being written, escaping the volume, and not a trash record at all.
        std::fs::write(info.join("half.trashinfo"), "[Trash Info]\nPath=x").unwrap();
        std::fs::write(
            info.join("out.trashinfo"),
            "[Trash Info]\nPath=../x\nDeletionDate=2026-01-02T03:04:05\n",
        )
        .unwrap();
        std::fs::write(
            info.join("abs.trashinfo"),
            "[Trash Info]\nPath=/home/u/.config/autostart/x.desktop\nDeletionDate=2026-01-02T03:04:05\n",
        )
        .unwrap();
        std::fs::write(info.join("note.txt"), "[Trash Info]").unwrap();

        let dirs = volume_trashes(top.path(), 7);
        let mut items = Vec::new();
        for dir in &dirs {
            read_trash(dir, top.path(), false, &mut items);
        }
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(
            items[0].original_path(),
            top.path().join("docs").join("a b=c.txt")
        );
        assert_eq!(items[0].id, info.join("a b.trashinfo").into_os_string());
        let expected = chrono::Local.with_ymd_and_hms(2026, 1, 2, 3, 4, 5).unwrap();
        assert_eq!(items[0].time_deleted, expected.timestamp());
    }

    #[test]
    fn a_deleted_folder_still_resolves_to_its_place() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().canonicalize().unwrap();
        let link = real.join("link");
        std::fs::create_dir(real.join("target")).unwrap();
        std::os::unix::fs::symlink(real.join("target"), &link).unwrap();
        assert_eq!(
            resolve_existing(&link.join("gone/deeper")),
            real.join("target/gone/deeper")
        );
    }
}
