//! Free space on the drive that holds a path.

use std::path::Path;

/// Bytes the current user may still write on the drive holding `path`, or None where the
/// system does not say.
#[cfg(unix)]
pub fn available(path: &Path) -> Option<u64> {
    use std::mem::MaybeUninit;
    use std::os::unix::ffi::OsStrExt;

    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut information = MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: the path is NUL-terminated and the output is valid for this call.
    if unsafe { libc::statvfs(path.as_ptr(), information.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: a successful statvfs call initialized the output.
    let information = unsafe { information.assume_init() };
    #[allow(clippy::useless_conversion)] // The field widths differ between systems.
    let available = u128::from(information.f_bavail) * u128::from(information.f_frsize);
    Some(u64::try_from(available).unwrap_or(u64::MAX))
}

/// Bytes the current user may still write on the drive holding `path`, or None where the
/// system does not say.
#[cfg(windows)]
pub fn available(path: &Path) -> Option<u64> {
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

    let directory: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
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

/// Bytes the current user may still write on the drive holding `path`, or None where the
/// system does not say.
#[cfg(not(any(unix, windows)))]
pub fn available(_path: &Path) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn reports_space_for_an_existing_folder_and_none_for_a_missing_one() {
        let dir = tempfile::tempdir().unwrap();
        assert!(super::available(dir.path()).is_some_and(|n| n > 0));
        assert_eq!(super::available(&dir.path().join("missing/deeper")), None);
    }
}
