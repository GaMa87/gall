//! Windows file clipboard: `CF_HDROP` plus `Preferred DropEffect`, the formats Explorer uses,
//! so files copied or cut in Explorer paste into Gall and the other way round. The byte
//! layout lives in `gall_core::util::hdrop`; this file only talks to the clipboard.

use gall_core::util::hdrop;
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use windows::core::w;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};

const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;

/// Closes the clipboard when dropped.
struct Open;

impl Open {
    /// Another program can hold the clipboard for a moment: retry briefly.
    fn new() -> Result<Open, String> {
        let mut last = String::new();
        for _ in 0..10 {
            // SAFETY: no window handle: the clipboard is opened for the current task.
            match unsafe { OpenClipboard(Some(HWND::default())) } {
                Ok(()) => return Ok(Open),
                Err(err) => last = err.to_string(),
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        Err(format!("clipboard unavailable: {last}"))
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: only created after a successful OpenClipboard.
        let _ = unsafe { CloseClipboard() };
    }
}

fn effect_format() -> u32 {
    // SAFETY: a static NUL-terminated wide string.
    unsafe { RegisterClipboardFormatW(w!("Preferred DropEffect")) }
}

/// A movable global block holding `bytes`, ready for `SetClipboardData`.
fn global_from(bytes: &[u8]) -> Result<HGLOBAL, String> {
    // SAFETY: the block is locked only while it is filled, with exactly its allocated size.
    unsafe {
        let mem = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)).map_err(|e| e.to_string())?;
        let p = GlobalLock(mem);
        if p.is_null() {
            let _ = GlobalFree(Some(mem));
            return Err("clipboard memory is not available".into());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p.cast::<u8>(), bytes.len());
        let _ = GlobalUnlock(mem);
        Ok(mem)
    }
}

/// Puts `bytes` on the (open, emptied) clipboard under `format`. On success the system owns the block.
fn put(format: u32, bytes: &[u8]) -> Result<(), String> {
    let mem = global_from(bytes)?;
    // SAFETY: `mem` is a valid movable block; ownership passes to the clipboard on success.
    match unsafe { SetClipboardData(format, Some(HANDLE(mem.0))) } {
        Ok(_) => Ok(()),
        Err(err) => {
            // SAFETY: the clipboard did not take the block.
            let _ = unsafe { GlobalFree(Some(mem)) };
            Err(err.to_string())
        }
    }
}

/// The bytes of one clipboard format, `None` when absent. The clipboard must be open.
fn get(format: u32) -> Option<Vec<u8>> {
    // SAFETY: the handle belongs to the clipboard; it is only read while locked.
    unsafe {
        IsClipboardFormatAvailable(format).ok()?;
        let h = GetClipboardData(format).ok()?;
        let mem = HGLOBAL(h.0);
        let size = GlobalSize(mem);
        let p = GlobalLock(mem);
        if p.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(p.cast::<u8>(), size).to_vec();
        let _ = GlobalUnlock(mem);
        Some(bytes)
    }
}

/// Copies or cuts `paths` for Explorer: the drop list, the effect, and the paths as text.
/// Paths are written as UTF-16 units without the `\\?\` prefix, which Explorer and most
/// programs do not expect in a drop list.
pub fn set_files(paths: &[PathBuf], cut: bool) -> Result<(), String> {
    let list: Vec<Vec<u16>> = paths
        .iter()
        .map(|p| {
            gall_core::nav::path::strip_verbatim(p.clone())
                .as_os_str()
                .encode_wide()
                .collect()
        })
        .collect();
    let mut text: Vec<u8> = Vec::new();
    for (i, p) in list.iter().enumerate() {
        let sep: &[u16] = if i == 0 { &[] } else { &[13, 10] };
        for u in sep.iter().chain(p) {
            text.extend_from_slice(&u.to_le_bytes());
        }
    }
    text.extend_from_slice(&[0, 0]);
    let _open = Open::new()?;
    // SAFETY: the clipboard is open.
    unsafe { EmptyClipboard() }.map_err(|e| e.to_string())?;
    put(CF_HDROP, &hdrop::build_hdrop(&list))?;
    put(effect_format(), &hdrop::drop_effect(cut))?;
    put(CF_UNICODETEXT, &text)
}

/// The files on the clipboard (from Explorer or Gall) and whether they were cut.
/// `DragQueryFileW` reads the list, so an ANSI list from an older program is decoded
/// with the system code page.
pub fn read_files() -> Option<(Vec<PathBuf>, bool)> {
    let _open = Open::new().ok()?;
    // SAFETY: the clipboard is open; the handle belongs to it and is only read here,
    // with buffers of the length `DragQueryFileW` reports plus the NUL.
    let paths: Vec<PathBuf> = unsafe {
        IsClipboardFormatAvailable(CF_HDROP).ok()?;
        let drop = HDROP(GetClipboardData(CF_HDROP).ok()?.0);
        let count = DragQueryFileW(drop, u32::MAX, None);
        (0..count)
            .filter_map(|i| {
                let len = DragQueryFileW(drop, i, None) as usize;
                if len == 0 {
                    return None;
                }
                let mut buf = vec![0u16; len + 1];
                let got = DragQueryFileW(drop, i, Some(&mut buf)) as usize;
                buf.truncate(got.min(len));
                Some(PathBuf::from(OsString::from_wide(&buf)))
            })
            .collect()
    };
    if paths.is_empty() {
        return None;
    }
    let cut = hdrop::is_cut(get(effect_format()).as_deref());
    Some((paths, cut))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Uses the real clipboard (it replaces its content), so it only runs on request:
    /// `cargo test -p gall windows_clipboard -- --ignored`.
    #[test]
    #[ignore]
    fn files_round_trip_through_the_system_clipboard() {
        let mut odd: Vec<u16> = r"C:\Users\Public\odd".encode_utf16().collect();
        odd.push(0xD800);
        let paths = vec![
            PathBuf::from(r"C:\Users\Public\Čšž dokument 日本語.txt"),
            PathBuf::from(format!(r"C:\{}\long.txt", "d".repeat(280))),
            PathBuf::from(OsString::from_wide(&odd)),
        ];
        for cut in [false, true] {
            set_files(&paths, cut).unwrap();
            assert_eq!(read_files(), Some((paths.clone(), cut)));
        }
        // The `\\?\` prefix is left out of the drop list.
        set_files(&[PathBuf::from(r"\\?\C:\x\y.txt")], false).unwrap();
        assert_eq!(
            read_files(),
            Some((vec![PathBuf::from(r"C:\x\y.txt")], false))
        );
    }

    /// A list an older program put there with `fWide` 0 is read too.
    #[test]
    #[ignore]
    fn reads_an_ansi_drop_list() {
        let mut d = vec![0u8; 20];
        d[0..4].copy_from_slice(&20u32.to_le_bytes());
        d.extend_from_slice(b"C:\\a.txt\0D:\\b.txt\0\0");
        {
            let _open = Open::new().unwrap();
            // SAFETY: the clipboard is open.
            unsafe { EmptyClipboard() }.unwrap();
            put(CF_HDROP, &d).unwrap();
        }
        let want = vec![PathBuf::from(r"C:\a.txt"), PathBuf::from(r"D:\b.txt")];
        assert_eq!(read_files(), Some((want, false)));
    }
}

#[cfg(test)]
mod interop {
    use super::*;

    /// Writes a real file to the clipboard, for a script to check what Explorer-style readers see.
    #[test]
    #[ignore]
    fn write_for_external_reader() {
        let p = std::env::var("GALL_CLIP_FILE").expect("GALL_CLIP_FILE");
        set_files(&[PathBuf::from(p)], std::env::var("GALL_CLIP_CUT").is_ok()).unwrap();
    }

    /// Prints what is on the clipboard (a file list put there by another program).
    #[test]
    #[ignore]
    fn print_clipboard_files() {
        println!("CLIPFILES {:?}", read_files());
    }
}
