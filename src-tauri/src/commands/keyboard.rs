//! Commands: keyboard modifiers.

use super::*;

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Modifiers {
    /// False when the platform cannot report modifier state.
    pub(crate) known: bool,
    pub(crate) ctrl: bool,
    pub(crate) shift: bool,
    pub(crate) alt: bool,
}

/// Live state of Ctrl/Shift/Alt, read from the windowing system.
///
/// During a drag, WebKitGTK reports the last *negotiated drag action* in
/// `event.ctrlKey/shiftKey` instead of the keys actually held, which makes a
/// pressed modifier "stick". Asking GDK directly gives the real state.
#[tauri::command]
pub async fn modifiers(app: AppHandle) -> Modifiers {
    #[cfg(target_os = "linux")]
    {
        let (tx, rx) = std::sync::mpsc::channel();
        let posted = app.run_on_main_thread(move || {
            let state = gdk::Display::default()
                .and_then(|d| gdk::Keymap::for_display(&d))
                .map(|k| k.modifier_state());
            let _ = tx.send(state);
        });
        if posted.is_err() {
            return Modifiers::default();
        }
        let state = tauri::async_runtime::spawn_blocking(move || {
            rx.recv_timeout(std::time::Duration::from_millis(250))
                .ok()
                .flatten()
        })
        .await
        .ok()
        .flatten();
        match state {
            // GDK_SHIFT_MASK = 1, GDK_CONTROL_MASK = 4, GDK_MOD1_MASK (Alt) = 8
            Some(m) => Modifiers {
                known: true,
                shift: m & 1 != 0,
                ctrl: m & 4 != 0,
                alt: m & 8 != 0,
            },
            None => Modifiers::default(),
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = app;
        Modifiers::default()
    }
}

/// The running hex comparison: a new one (or closing the view) stops it.
pub(crate) static HEX_CANCEL: std::sync::Mutex<Option<Arc<AtomicBool>>> =
    std::sync::Mutex::new(None);

/// Where two files differ byte by byte, for the hex view; null when replaced by a newer
/// comparison or cancelled.
#[tauri::command]
pub async fn hex_diff(left: PathBuf, right: PathBuf) -> R<Option<gall_core::fs::hexdiff::HexDiff>> {
    let cancel = Arc::new(AtomicBool::new(false));
    if let Some(prev) = HEX_CANCEL.locked().replace(cancel.clone()) {
        prev.store(true, Ordering::Relaxed);
    }
    tauri::async_runtime::spawn_blocking(move || {
        gall_core::fs::hexdiff::compare(&left, &right, &cancel).map_err(e)
    })
    .await
    .map_err(e)?
}

#[tauri::command]
pub fn hex_diff_cancel() {
    if let Some(c) = HEX_CANCEL.locked().take() {
        c.store(true, Ordering::Relaxed);
    }
}

/// Bytes of a file for the hex view (at most 256 KiB from `offset`).
/// Returned as a raw binary IPC response to avoid JSON number-array overhead on 60 Hz scrolls.
#[tauri::command]
pub async fn read_bytes(path: PathBuf, offset: u64, len: u64) -> R<tauri::ipc::Response> {
    let bytes = tauri::async_runtime::spawn_blocking(move || {
        gall_core::fs::hexdiff::read_at(&path, offset, len).map_err(e)
    })
    .await
    .map_err(e)??;
    Ok(tauri::ipc::Response::new(bytes))
}

/// macOS: the icon Finder shows for `path` (an application's own icon for a `.app`),
/// as a PNG of `size` points at the main screen's scale; an error elsewhere.
#[tauri::command]
pub async fn app_icon(path: PathBuf, size: u32) -> R<tauri::ipc::Response> {
    let size = size.clamp(16, 256);
    let bytes = tauri::async_runtime::spawn_blocking(move || icon_png(&path, size))
        .await
        .map_err(e)??;
    Ok(tauri::ipc::Response::new(bytes))
}

#[cfg(target_os = "macos")]
pub(crate) fn icon_png(path: &Path, size: u32) -> R<Vec<u8>> {
    use objc2::AnyThread;
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSWorkspace};
    use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};

    if !path.exists() {
        return Err(format!("{} does not exist", path.display()));
    }
    objc2::rc::autoreleasepool(|_| {
        // `iconForFile:` and image drawing are thread safe (AppKit thread safety summary).
        let icon = NSWorkspace::sharedWorkspace()
            .iconForFile(&NSString::from_str(&path.to_string_lossy()));
        // In points: without a context AppKit picks the main screen's scale (2x on Retina).
        let pt = f64::from(size);
        let mut rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(pt, pt));
        // SAFETY: `rect` is a valid pointer for the call; no context or hints.
        let cg = unsafe { icon.CGImageForProposedRect_context_hints(&mut rect, None, None) }
            .ok_or_else(|| "No icon image".to_string())?;
        let rep = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &cg);
        // SAFETY: an empty properties dictionary is valid for PNG encoding.
        let png = unsafe {
            rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
        }
        .ok_or_else(|| "Cannot encode the icon as PNG".to_string())?;
        Ok(png.to_vec())
    })
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn icon_png(_path: &Path, _size: u32) -> R<Vec<u8>> {
    Err("Native icons are read on macOS only".into())
}

/// Drags `paths` as real files, so other apps (Explorer, Finder, mail, Chromium, terminals)
/// can take them: the UI cancels the page's own drag, which carries only text, and calls
/// this while the mouse button is still down. Resolves when the drag ends: "dropped" or "cancelled".
#[tauri::command]
pub async fn start_native_drag(
    app: AppHandle,
    window: tauri::WebviewWindow,
    window_label: Option<String>,
    paths: Vec<PathBuf>,
) -> R<String> {
    let win = match window_label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(label) => app
            .get_webview_window(label)
            .ok_or_else(|| format!("window '{label}' not found"))?,
        None => window,
    };
    #[cfg(windows)]
    {
        let (tx, rx) = std::sync::mpsc::channel::<Result<String, String>>();
        app.run_on_main_thread(move || {
            let res = win.hwnd().map_err(e).and_then(|hwnd| {
                windows_drag::run(windows::Win32::Foundation::HWND(hwnd.0), &paths)
            });
            let _ = tx.send(res);
        })
        .map_err(e)?;
        tauri::async_runtime::spawn_blocking(move || rx.recv().unwrap_or(Err("drag ended".into())))
            .await
            .map_err(e)?
    }
    #[cfg(target_os = "macos")]
    {
        let (tx, rx) = std::sync::mpsc::channel::<Result<String, String>>();
        let tx2 = tx.clone();
        app.run_on_main_thread(move || {
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                drag::start_drag(
                    &win,
                    drag::DragItem::Files(paths),
                    drag::Image::Raw(MACOS_DRAG_ICON.to_vec()),
                    move |result, _| {
                        let _ = tx2.send(Ok(match result {
                            drag::DragResult::Dropped => "dropped".into(),
                            drag::DragResult::Cancel => "cancelled".into(),
                        }));
                    },
                    drag::Options::default(),
                )
            }));
            match res {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    let _ = tx.send(Err(e.to_string()));
                }
                Err(_) => {
                    let _ = tx.send(Err("native drag could not start".into()));
                }
            }
        })
        .map_err(e)?;
        tauri::async_runtime::spawn_blocking(move || rx.recv().unwrap_or(Err("drag ended".into())))
            .await
            .map_err(e)?
    }
    #[cfg(target_os = "linux")]
    {
        let _ = app;
        crate::linux_clipboard::start_native_drag(&win, paths).await
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        let _ = (app, win, paths);
        Err("native drag is not used on this platform".into())
    }
}

/// The Windows drag out of the window, done with the shell's own data object and drag
/// loop. The `drag` crate is not used here: it canonicalizes the paths, which leaves
/// `\\?\UNC\…` for WSL folders, network shares and mapped network drives (and `\\?\C:\…`
/// for long paths or reserved names), which the shell rejects, and then it unwraps the
/// missing item list and takes the whole app down.
#[cfg(windows)]
pub(crate) mod windows_drag {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::IDataObject;
    use windows::Win32::System::Ole::{
        IDropSource, OleInitialize, DROPEFFECT_COPY, DROPEFFECT_NONE,
    };
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows::Win32::UI::Shell::{
        BHID_DataObject, ILCreateFromPathW, ILFree, IShellItemArray,
        SHCreateShellItemArrayFromIDLists, SHDoDragDrop,
    };

    /// An item ID list owned by us, freed on drop.
    struct Pidl(*mut ITEMIDLIST);
    impl Drop for Pidl {
        fn drop(&mut self) {
            // SAFETY: `self.0` came from ILCreateFromPathW, is non-null and is freed only here.
            unsafe { ILFree(Some(self.0)) }
        }
    }

    fn pidl(path: &Path) -> Result<Pidl, String> {
        let path = gall_core::nav::path::strip_verbatim(path.to_path_buf());
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: `wide` is a NUL-terminated path that outlives the call.
        let id = unsafe { ILCreateFromPathW(PCWSTR(wide.as_ptr())) };
        if id.is_null() {
            Err(format!("cannot drag {}", path.display()))
        } else {
            Ok(Pidl(id))
        }
    }

    /// The shell's data object for `paths` (what Explorer itself hands out), or why it
    /// cannot be made. Never panics.
    pub(super) fn data_object(paths: &[PathBuf]) -> Result<IDataObject, String> {
        if paths.is_empty() {
            return Err("nothing to drag".into());
        }
        let ids = paths
            .iter()
            .map(|p| pidl(p))
            .collect::<Result<Vec<_>, _>>()?;
        let list: Vec<*const ITEMIDLIST> = ids.iter().map(|id| id.0.cast_const()).collect();
        // SAFETY: every pointer in `list` is a live PIDL owned by `ids`, which outlives this block.
        unsafe {
            let items: IShellItemArray =
                SHCreateShellItemArrayFromIDLists(&list).map_err(|e| e.to_string())?;
            items
                .BindToHandler(None, &BHID_DataObject)
                .map_err(|e| e.to_string())
        }
    }

    /// Runs the drag on the main thread until it ends: "dropped" or "cancelled".
    pub(super) fn run(hwnd: HWND, paths: &[PathBuf]) -> Result<String, String> {
        let data = data_object(paths)?;
        // The window's event loop has already set OLE up on this (main) thread; asking
        // once more only adds a reference (S_FALSE), so do it once, not per drag.
        static OLE: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();
        // SAFETY: OLE setup on the main thread, which the window's event loop runs on.
        OLE.get_or_init(|| unsafe { OleInitialize(None) }.map_err(|e| e.to_string()))
            .clone()?;
        // No drop source of our own: the shell supplies one with the usual drag image.
        // SAFETY: `hwnd` is our live window and `data` a valid data object on the OLE thread.
        match unsafe { SHDoDragDrop(Some(hwnd), &data, None::<&IDropSource>, DROPEFFECT_COPY) } {
            Ok(effect) if effect != DROPEFFECT_NONE => Ok("dropped".into()),
            Ok(_) => Ok("cancelled".into()),
            Err(e) => Err(e.to_string()),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn data_object_rejects_what_the_shell_cannot_name_without_panicking() {
            assert!(data_object(&[]).is_err());
            let dir = std::env::temp_dir().join(format!("gall-drag-{}", std::process::id()));
            assert!(data_object(&[dir.join("missing.txt")]).is_err());
            assert!(data_object(&[PathBuf::from("relative/forward/slashes.txt")]).is_err());
        }

        #[test]
        fn data_object_accepts_local_verbatim_and_unc_paths() {
            // SAFETY: initializes OLE for this test thread.
            unsafe { OleInitialize(None) }.unwrap();
            let dir = std::env::temp_dir().join(format!("gall-drag-ok-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let file = dir.join("a b.txt");
            std::fs::write(&file, "x").unwrap();
            let file = gall_core::nav::path::canonicalize(&file).unwrap();
            assert!(data_object(std::slice::from_ref(&file)).is_ok());
            // What `std::fs::canonicalize` returns: the form that crashed the `drag` crate.
            let verbatim = std::fs::canonicalize(&file).unwrap();
            assert!(data_object(&[verbatim]).is_ok());
            // The same file through the administrative share, as a UNC path (a WSL folder,
            // a network share or a mapped network drive); skipped where the share is off.
            let s = file.to_string_lossy();
            if let Some(rest) = s
                .get(..2)
                .filter(|d| d.ends_with(':'))
                .map(|d| (d, &s[2..]))
            {
                let unc = PathBuf::from(format!(r"\\localhost\{}${}", &rest.0[..1], rest.1));
                if unc.exists() {
                    assert!(
                        data_object(&[unc.clone(), file.clone()]).is_ok(),
                        "{}",
                        unc.display()
                    );
                    let verbatim_unc =
                        PathBuf::from(format!(r"\\?\UNC\{}", &unc.to_string_lossy()[2..]));
                    assert!(data_object(&[verbatim_unc]).is_ok());
                }
            }
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

/// Installed font families for the font picker (scanned on demand, off the main thread).
#[tauri::command]
pub async fn font_families() -> Vec<gall_core::util::fonts::FontFamily> {
    tauri::async_runtime::spawn_blocking(gall_core::util::fonts::families)
        .await
        .unwrap_or_default()
}

#[cfg(any(target_os = "macos", test))]
const MACOS_DRAG_ICON: &[u8] = include_bytes!("../../icons/32x32.png");

#[cfg(test)]
mod macos_drag_icon_tests {
    #[test]
    fn drag_icon_asset_is_a_valid_png() {
        assert!(super::MACOS_DRAG_ICON.starts_with(b"\x89PNG\r\n\x1a\n"));
    }
}
