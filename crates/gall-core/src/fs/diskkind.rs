//! Whether a path is on storage that serves several readers or writers at once as fast as
//! one. On a spinning disk it does not: the head moves between the files. Work is shared
//! between threads or processes only where the answer is a clear yes; whatever cannot be
//! told (network and FUSE mounts, USB devices, other systems) is a no.

use std::path::Path;

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn solid_state(_path: &Path) -> bool {
    false
}

/// macOS: a local volume whose disk the I/O Registry reports as solid state ("Medium Type"
/// in "Device Characteristics", found up the chain of parents: an APFS volume, its
/// container, the physical store, the drive). USB and network volumes are a no, as on
/// Linux. A path that does not exist yet is judged by its closest existing folder.
#[cfg(target_os = "macos")]
pub(crate) fn solid_state(path: &Path) -> bool {
    let Some(real) = path.ancestors().find_map(|p| std::fs::canonicalize(p).ok()) else {
        return false;
    };
    let Some(device) = mac::local_device(&real) else {
        return false;
    };
    mac::device_is_solid(&device)
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::{c_char, c_void, CStr, CString};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    type CFTypeRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFDictionaryRef = *const c_void;
    type CFAllocatorRef = *const c_void;
    type IoObject = u32;

    const UTF8: u32 = 0x0800_0100;
    const ITERATE_RECURSIVELY: u32 = 1;
    const ITERATE_PARENTS: u32 = 2;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithCString(
            alloc: CFAllocatorRef,
            text: *const c_char,
            encoding: u32,
        ) -> CFStringRef;
        fn CFGetTypeID(cf: CFTypeRef) -> usize;
        fn CFDictionaryGetTypeID() -> usize;
        fn CFDictionaryGetValue(dict: CFDictionaryRef, key: *const c_void) -> *const c_void;
        fn CFEqual(a: CFTypeRef, b: CFTypeRef) -> u8;
        fn CFRelease(cf: CFTypeRef);
    }

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOBSDNameMatching(port: u32, options: u32, name: *const c_char) -> *mut c_void;
        fn IOServiceGetMatchingService(port: u32, matching: *mut c_void) -> IoObject;
        fn IORegistryEntrySearchCFProperty(
            entry: IoObject,
            plane: *const c_char,
            key: CFStringRef,
            alloc: CFAllocatorRef,
            options: u32,
        ) -> CFTypeRef;
        fn IOObjectRelease(object: IoObject) -> i32;
    }

    /// An owned Core Foundation object.
    struct Cf(CFTypeRef);

    impl Cf {
        fn string(text: &str) -> Option<Cf> {
            let text = CString::new(text).ok()?;
            // SAFETY: a valid NUL-terminated UTF-8 string; the result is owned (Create rule).
            let made = unsafe { CFStringCreateWithCString(std::ptr::null(), text.as_ptr(), UTF8) };
            (!made.is_null()).then_some(Cf(made))
        }
    }

    impl Drop for Cf {
        fn drop(&mut self) {
            // SAFETY: `self.0` is a non-null object this value owns.
            unsafe { CFRelease(self.0) }
        }
    }

    /// The BSD name of the disk a local volume is mounted from (`disk3s1s1`).
    pub(super) fn local_device(path: &Path) -> Option<String> {
        let path = CString::new(path.as_os_str().as_bytes()).ok()?;
        // SAFETY: `statfs` fills the zeroed struct it is given for a NUL-terminated path.
        let mut fs: libc::statfs = unsafe { std::mem::zeroed() };
        // SAFETY: `path` is NUL-terminated and `fs` is a writable statfs for the call.
        if unsafe { libc::statfs(path.as_ptr(), &mut fs) } != 0 {
            return None;
        }
        if fs.f_flags & libc::MNT_LOCAL as u32 == 0 {
            return None;
        }
        // SAFETY: the kernel NUL-terminates `f_mntfromname`.
        let from = unsafe { CStr::from_ptr(fs.f_mntfromname.as_ptr()) }
            .to_str()
            .ok()?;
        let name = from.strip_prefix("/dev/")?;
        name.starts_with("disk").then(|| name.to_owned())
    }

    /// The string under `key` of the dictionary property `table`, the nearest found from
    /// `entry` up through its parents, compared with `expected`.
    fn property_is(entry: IoObject, table: &str, key: &str, expected: &str) -> Option<bool> {
        let (table, key, expected) = (Cf::string(table)?, Cf::string(key)?, Cf::string(expected)?);
        // SAFETY: valid registry entry and key; the result is owned (Copy rule) or null.
        let found = unsafe {
            IORegistryEntrySearchCFProperty(
                entry,
                c"IOService".as_ptr(),
                table.0,
                std::ptr::null(),
                ITERATE_RECURSIVELY | ITERATE_PARENTS,
            )
        };
        if found.is_null() {
            return None;
        }
        let found = Cf(found);
        // SAFETY: the type is checked before the dictionary is read; the value is borrowed
        // from it and compared while it lives.
        unsafe {
            if CFGetTypeID(found.0) != CFDictionaryGetTypeID() {
                return None;
            }
            let value = CFDictionaryGetValue(found.0, key.0);
            if value.is_null() {
                return None;
            }
            Some(CFEqual(value, expected.0) != 0)
        }
    }

    pub(super) fn device_is_solid(name: &str) -> bool {
        let Ok(name) = CString::new(name) else {
            return false;
        };
        // SAFETY: the matching dictionary is consumed by `IOServiceGetMatchingService`;
        // the service it returns is released below.
        let service = unsafe {
            let matching = IOBSDNameMatching(0, 0, name.as_ptr());
            if matching.is_null() {
                return false;
            }
            IOServiceGetMatchingService(0, matching)
        };
        if service == 0 {
            return false;
        }
        let solid = property_is(
            service,
            "Device Characteristics",
            "Medium Type",
            "Solid State",
        ) == Some(true)
            // USB bridges often report the wrong kind of disk.
            && property_is(service, "Protocol Characteristics", "Physical Interconnect", "USB")
                != Some(true);
        // SAFETY: `service` is a registry entry this function owns.
        unsafe { IOObjectRelease(service) };
        solid
    }
}

/// A path that does not exist yet is judged by its closest existing folder.
#[cfg(target_os = "linux")]
pub(crate) fn solid_state(path: &Path) -> bool {
    let Some(real) = path.ancestors().find_map(|p| std::fs::canonicalize(p).ok()) else {
        return false;
    };
    let Ok(mounts) = std::fs::read_to_string("/proc/self/mountinfo") else {
        return false;
    };
    mount_of(&mounts, &real).is_some_and(|(kind, source)| match kind {
        // In memory.
        "tmpfs" | "ramfs" => true,
        _ => block_name(&source).is_some_and(|name| all_solid(Path::new("/sys"), kind, &name)),
    })
}

/// The kernel's name of the block device a mount comes from (`dm-0`, `sda1`).
#[cfg(target_os = "linux")]
fn block_name(source: &str) -> Option<String> {
    if !source.starts_with("/dev/") {
        return None;
    }
    let device = std::fs::canonicalize(source).ok()?;
    Some(device.file_name()?.to_str()?.to_owned())
}

/// The type and source of the mount that holds `path`: the deepest mount point above it,
/// and of several on one point the last (it covers the earlier ones).
#[cfg(target_os = "linux")]
fn mount_of<'a>(mounts: &'a str, path: &Path) -> Option<(&'a str, String)> {
    let mut best: Option<(usize, &str, String)> = None;
    for line in mounts.lines() {
        let Some((before, after)) = line.split_once(" - ") else {
            continue;
        };
        let Some(point) = before.split(' ').nth(4) else {
            continue;
        };
        let point = unescape(point);
        if !path.starts_with(&point) {
            continue;
        }
        let mut after = after.split(' ');
        let (Some(kind), Some(source)) = (after.next(), after.next()) else {
            continue;
        };
        let depth = Path::new(&point).components().count();
        if best.as_ref().is_none_or(|(known, ..)| depth >= *known) {
            best = Some((depth, kind, unescape(source)));
        }
    }
    best.map(|(_, kind, source)| (kind, source))
}

/// `mountinfo` writes a space, tab, newline or backslash as `\` and three octal digits.
#[cfg(target_os = "linux")]
fn unescape(field: &str) -> String {
    let mut out = field.to_owned();
    for (code, plain) in [
        ("\\040", " "),
        ("\\011", "\t"),
        ("\\012", "\n"),
        ("\\134", "\\"),
    ] {
        out = out.replace(code, plain);
    }
    out
}

/// Whether the block device `name` is solid state. A Btrfs file system can span several
/// devices, of which the mount names one: all of them have to be.
#[cfg(target_os = "linux")]
fn all_solid(sys: &Path, kind: &str, name: &str) -> bool {
    if kind == "btrfs" {
        let members = std::fs::read_dir(sys.join("fs/btrfs"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|volume| volume.path().join("devices"))
            .find(|devices| devices.join(name).symlink_metadata().is_ok());
        let Some(Ok(members)) = members.map(std::fs::read_dir) else {
            return false;
        };
        return members.flatten().all(|member| {
            member
                .file_name()
                .to_str()
                .is_some_and(|name| device_is_solid(sys, name))
        });
    }
    device_is_solid(sys, name)
}

#[cfg(target_os = "linux")]
fn device_is_solid(sys: &Path, name: &str) -> bool {
    let Ok(mut device) = std::fs::canonicalize(sys.join("class/block").join(name)) else {
        return false;
    };
    // A partition has no queue of its own: its disk is the folder above.
    if device.join("partition").exists() {
        device.pop();
    }
    // A mapped device (encryption, LVM, RAID) is what the devices below it are.
    let below: Vec<_> = std::fs::read_dir(device.join("slaves"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|slave| slave.file_name().into_string().ok())
        .collect();
    if !below.is_empty() {
        return below.iter().all(|name| device_is_solid(sys, name));
    }
    // USB bridges often report the wrong kind of disk.
    if device.components().any(|part| {
        part.as_os_str()
            .to_str()
            .is_some_and(|part| part.starts_with("usb"))
    }) {
        return false;
    }
    std::fs::read_to_string(device.join("queue/rotational")).is_ok_and(|flag| flag.trim() == "0")
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn the_deepest_and_last_mount_holds_a_path() {
        let mounts = "\
35 2 0:32 /@ / rw shared:1 - btrfs /dev/mapper/root rw
40 35 8:1 / /mnt/disk rw - ext4 /dev/sda1 rw
41 40 0:50 / /mnt/disk rw - fuse.rclone remote: rw
42 35 8:17 / /mnt/my\\040disk rw - ext4 /dev/sdb1 rw
";
        let found = |path: &str| mount_of(mounts, Path::new(path)).unwrap();
        assert_eq!(found("/home/a"), ("btrfs", "/dev/mapper/root".to_owned()));
        assert_eq!(found("/mnt/disk/a"), ("fuse.rclone", "remote:".to_owned()));
        assert_eq!(found("/mnt/my disk/a"), ("ext4", "/dev/sdb1".to_owned()));
        assert_eq!(found("/mnt/diskette").0, "btrfs");
    }

    /// A made-up `/sys`: only a device known not to spin counts, through partitions,
    /// mapped devices and every member of a Btrfs volume.
    #[test]
    fn only_devices_known_not_to_spin_are_solid() {
        let t = tempfile::tempdir().unwrap();
        let sys = t.path();
        let class = sys.join("class/block");
        fs::create_dir_all(&class).unwrap();
        let device = |at: &str, name: &str, rotational: Option<&str>| {
            let dir = sys.join("devices").join(at);
            fs::create_dir_all(&dir).unwrap();
            if let Some(flag) = rotational {
                fs::create_dir_all(dir.join("queue")).unwrap();
                fs::write(dir.join("queue/rotational"), flag).unwrap();
            }
            std::os::unix::fs::symlink(&dir, class.join(name)).unwrap();
            dir
        };
        device("pci0/nvme0n1", "nvme0n1", Some("0\n"));
        let part = device("pci0/nvme0n1/nvme0n1p2", "nvme0n1p2", None);
        fs::write(part.join("partition"), "2").unwrap();
        device("pci0/sda", "sda", Some("1\n"));
        device("pci0/usb1/sdb", "sdb", Some("0\n"));
        // Mapped devices say "solid" here; what is below them decides.
        for (name, below) in [("dm-0", "nvme0n1p2"), ("dm-1", "sda")] {
            let dm = device(&format!("virtual/{name}"), name, Some("0\n"));
            fs::create_dir_all(dm.join("slaves").join(below)).unwrap();
        }
        for name in ["nvme0n1", "nvme0n1p2", "dm-0"] {
            assert!(all_solid(sys, "ext4", name), "{name}");
        }
        for name in ["sda", "sdb", "dm-1", "missing"] {
            assert!(!all_solid(sys, "ext4", name), "{name}");
        }
        let volume = sys.join("fs/btrfs/id/devices");
        fs::create_dir_all(volume.join("dm-0")).unwrap();
        assert!(all_solid(sys, "btrfs", "dm-0"));
        fs::create_dir_all(volume.join("sda")).unwrap();
        assert!(!all_solid(sys, "btrfs", "dm-0"));
        assert!(!all_solid(sys, "btrfs", "nvme0n1"), "no such volume");
    }
}

#[cfg(all(test, target_os = "macos"))]
mod mac_tests {
    use super::*;

    /// The system volume comes from a disk; what is not a local disk (the device file
    /// system, a name the registry does not know) is never solid state. Whether the disk
    /// itself is solid depends on the machine, so it is only reported.
    #[test]
    fn only_local_disks_are_asked_about() {
        let root = mac::local_device(Path::new("/")).expect("/ is on a local disk");
        assert!(root.starts_with("disk"), "{root}");
        assert_eq!(mac::local_device(Path::new("/dev")), None, "devfs");
        assert!(!solid_state(Path::new("/dev/null")));
        assert!(!mac::device_is_solid("disk999s999"));
        assert!(!mac::device_is_solid("no\0name"));
        // A path that does not exist yet is judged by its closest existing folder.
        let t = tempfile::tempdir().unwrap();
        assert_eq!(
            solid_state(&t.path().join("not/yet/there")),
            solid_state(t.path())
        );
        eprintln!("/ on {root}: solid state {}", solid_state(Path::new("/")));
    }
}
