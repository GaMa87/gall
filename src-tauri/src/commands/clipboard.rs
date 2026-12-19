//! Commands: clipboard.

use super::*;

pub(crate) fn system_clipboard() -> R<arboard::Clipboard> {
    arboard::Clipboard::new().map_err(|err| format!("clipboard unavailable: {err}"))
}

/// Ctrl+C / Ctrl+X: remember files internally and put them on the system clipboard.
/// On Linux/Wayland, offers `x-special/gnome-copied-files`, `text/uri-list` (CRLF),
/// and `text/plain;charset=utf-8` via GTK, falling back to `arboard` when headless.
#[tauri::command]
pub async fn clip_set_files(
    app: AppHandle,
    state: State<'_, AppState>,
    paths: Vec<PathBuf>,
    cut: bool,
) -> R<()> {
    *state.clipboard.locked() = FileClipboard {
        paths: paths.clone(),
        cut,
    };
    tauri::async_runtime::spawn_blocking(move || -> R<()> {
        #[cfg(target_os = "linux")]
        match crate::linux_clipboard::set_files(&app, &paths, cut) {
            Ok(true) => return Ok(()),
            // Timed out: the GTK write may still land, so do not write a second time.
            Err(err) => return Err(err),
            Ok(false) => {}
        }
        #[cfg(not(target_os = "linux"))]
        let _ = &app;
        // Windows: the Explorer formats (drop list + copy/cut effect). When the clipboard cannot
        // be written, the plain-text fallback below still carries the paths.
        #[cfg(windows)]
        if crate::windows_clipboard::set_files(&paths, cut).is_ok() {
            return Ok(());
        }
        // macOS: `public.file-url` items via `NSPasteboard` (Finder interoperable) plus plain text.
        #[cfg(target_os = "macos")]
        if crate::macos_clipboard::set_files(&paths, cut).is_ok() {
            return Ok(());
        }
        let text = paths
            .iter()
            .map(|p| p.to_string_lossy())
            .collect::<Vec<_>>()
            .join("\n");
        if let Ok(mut c) = system_clipboard() {
            let _ = c.set_text(text);
        }
        Ok(())
    })
    .await
    .map_err(e)?
}

#[tauri::command]
pub async fn clip_get_files(app: AppHandle, state: State<'_, AppState>) -> R<FileClipboard> {
    let internal = state.clipboard.locked().clone();
    // Files another app put on the system clipboard win over the (possibly stale) internal copy;
    // the internal one still serves when the system clipboard has no files (headless, fallback text).
    #[cfg(target_os = "linux")]
    {
        let app_clone = app.clone();
        if let Ok(Some((paths, cut))) = tauri::async_runtime::spawn_blocking(move || {
            crate::linux_clipboard::read_files(&app_clone)
        })
        .await
        {
            return Ok(FileClipboard { paths, cut });
        }
    }
    #[cfg(windows)]
    if let Ok(Some((paths, cut))) =
        tauri::async_runtime::spawn_blocking(crate::windows_clipboard::read_files).await
    {
        return Ok(FileClipboard { paths, cut });
    }
    #[cfg(target_os = "macos")]
    if let Ok(Some((paths, cut))) =
        tauri::async_runtime::spawn_blocking(crate::macos_clipboard::read_files).await
    {
        return Ok(FileClipboard { paths, cut });
    }
    #[cfg(not(target_os = "linux"))]
    let _ = app;
    Ok(internal)
}

/// macOS: reads file paths currently on `NSDragPboard` as a fallback when WKWebView omits
/// `text/uri-list` during a drag from Finder.
#[tauri::command]
pub async fn macos_drag_paths() -> R<Vec<String>> {
    #[cfg(target_os = "macos")]
    {
        tauri::async_runtime::spawn_blocking(|| {
            crate::macos_clipboard::read_drag_files()
                .into_iter()
                .map(lossy)
                .collect()
        })
        .await
        .map_err(e)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok(Vec::new())
    }
}

/// macOS: opens System Settings › Privacy & Security › Full Disk Access.
#[tauri::command]
pub fn open_full_disk_access_settings() -> R<()> {
    #[cfg(target_os = "macos")]
    {
        gall_core::util::cmdline::spawn(
            &[
                "/usr/bin/open".to_string(),
                "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles"
                    .to_string(),
            ],
            None,
        )
        .map_err(e)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err("Full Disk Access settings are only available on macOS".into())
    }
}

/// macOS: opens System Settings › Wi-Fi, where the user joins a phone's hotspot so the phone
/// can send to this Mac without a shared network.
#[tauri::command]
pub fn open_wifi_settings() -> R<()> {
    #[cfg(target_os = "macos")]
    {
        gall_core::util::cmdline::spawn(
            &[
                "/usr/bin/open".to_string(),
                "x-apple.systempreferences:com.apple.wifi-settings-extension".to_string(),
            ],
            None,
        )
        .map_err(e)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err("Wi-Fi settings are only available on macOS".into())
    }
}

#[tauri::command]
pub fn clip_clear_files(state: State<'_, AppState>) {
    *state.clipboard.locked() = FileClipboard::default();
}

#[tauri::command]
pub async fn clip_set_text(app: AppHandle, text: String) -> R<()> {
    tauri::async_runtime::spawn_blocking(move || -> R<()> {
        #[cfg(target_os = "linux")]
        match crate::linux_clipboard::set_text(&app, &text) {
            Ok(true) => return Ok(()),
            Err(err) => return Err(err),
            Ok(false) => {}
        }
        #[cfg(not(target_os = "linux"))]
        let _ = &app;
        system_clipboard()?.set_text(text).map_err(e)
    })
    .await
    .map_err(e)?
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ClipContent {
    Empty,
    Text {
        text: String,
    },
    Url {
        url: String,
    },
    Paths {
        paths: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        cut: Option<bool>,
    },
    Image {
        width: usize,
        height: usize,
    },
}

/// Inspects the system clipboard (O-10): what would Ctrl+V do?
#[tauri::command]
pub async fn clip_inspect(app: AppHandle) -> R<ClipContent> {
    // Reading the clipboard waits for the program that owns it (X11/Wayland): off the main thread.
    tauri::async_runtime::spawn_blocking(move || inspect_clipboard(&app))
        .await
        .map_err(e)?
}

pub(crate) fn classify_clipboard_text(t: String) -> ClipContent {
    // A list of existing absolute paths (one per line) = files from another app.
    let lines: Vec<&str> = t.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let paths: Vec<String> = lines
        .iter()
        .map(|l| npath::file_uri_or_raw(l))
        .filter(|l| Path::new(l).is_absolute() && Path::new(l).exists())
        .collect();
    if !paths.is_empty() && paths.len() == lines.len() {
        return ClipContent::Paths { paths, cut: None };
    }
    match clipname::classify_text(&t) {
        clipname::ClipText::Url(url) => ClipContent::Url { url },
        clipname::ClipText::Path(p) => ClipContent::Paths {
            paths: vec![p],
            cut: None,
        },
        clipname::ClipText::Text if t.trim().is_empty() => ClipContent::Empty,
        clipname::ClipText::Text => ClipContent::Text { text: t },
    }
}

pub(crate) fn inspect_clipboard(app: &AppHandle) -> R<ClipContent> {
    #[cfg(target_os = "linux")]
    if let Some(snap) = crate::linux_clipboard::inspect(app) {
        use crate::linux_clipboard::GtkClipboardSnapshot;
        return Ok(match snap {
            GtkClipboardSnapshot::GnomeFiles { paths, cut } => ClipContent::Paths {
                paths: paths.into_iter().map(lossy).collect(),
                cut: Some(cut),
            },
            GtkClipboardSnapshot::UriList { paths } => ClipContent::Paths {
                paths: paths.into_iter().map(lossy).collect(),
                cut: Some(false),
            },
            GtkClipboardSnapshot::Text(t) => classify_clipboard_text(t),
            GtkClipboardSnapshot::Image { width, height } => ClipContent::Image { width, height },
            GtkClipboardSnapshot::Empty => ClipContent::Empty,
        });
    }
    #[cfg(windows)]
    if let Some((paths, cut)) = crate::windows_clipboard::read_files() {
        return Ok(ClipContent::Paths {
            paths: paths.into_iter().map(lossy).collect(),
            cut: Some(cut),
        });
    }
    #[cfg(target_os = "macos")]
    if let Some((paths, cut)) = crate::macos_clipboard::read_files() {
        return Ok(ClipContent::Paths {
            paths: paths.into_iter().map(lossy).collect(),
            cut: Some(cut),
        });
    }
    #[cfg(not(target_os = "linux"))]
    let _ = app;
    inspect_clipboard_arboard()
}

pub(crate) fn inspect_clipboard_arboard() -> R<ClipContent> {
    let mut c = system_clipboard()?;
    if let Ok(t) = c.get_text() {
        return Ok(classify_clipboard_text(t));
    }
    if let Ok(img) = c.get_image() {
        return Ok(ClipContent::Image {
            width: img.width,
            height: img.height,
        });
    }
    Ok(ClipContent::Empty)
}

/// Writes clipboard text / image / URL shortcut into `dir` as a new file.
#[tauri::command]
pub async fn clip_paste_as_file(app: AppHandle, dir: String, as_kind: String) -> R<String> {
    // Encoding a large screenshot as PNG takes a moment: off the main thread.
    let app_for_clip = app.clone();
    off_main(app, move |state| {
        paste_as_file(&app_for_clip, state, &dir, &as_kind)
    })
    .await
}

pub(crate) fn read_clipboard_image_png(app: &AppHandle) -> R<Vec<u8>> {
    #[cfg(target_os = "linux")]
    if let Some(png) = crate::linux_clipboard::read_image_png(app) {
        return Ok(png);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = app;
    let mut c = system_clipboard()?;
    let img = c.get_image().map_err(e)?;
    let buf =
        image::RgbaImage::from_raw(img.width as u32, img.height as u32, img.bytes.into_owned())
            .ok_or("invalid image data on clipboard")?;
    let mut out = std::io::Cursor::new(Vec::new());
    buf.write_to(&mut out, image::ImageFormat::Png).map_err(e)?;
    Ok(out.into_inner())
}

pub(crate) fn read_clipboard_text(app: &AppHandle) -> R<String> {
    #[cfg(target_os = "linux")]
    if let Some(t) = crate::linux_clipboard::read_text(app) {
        return Ok(t);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = app;
    system_clipboard()?.get_text().map_err(e)
}

pub(crate) fn paste_as_file(
    app: &AppHandle,
    state: &AppState,
    dir: &str,
    as_kind: &str,
) -> R<String> {
    let _update_gate = mutation_guard();
    let now = chrono::Local::now();
    let dirp = Path::new(dir);
    // The free name for a new file, without its folder.
    let unique = |ext: &str| -> R<String> {
        let path = ops::unique_path(dirp, &clipname::timestamp_name(now, ext));
        path.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .ok_or_else(|| "no free name for the pasted file".to_string())
    };
    let journal = state.journal();
    let created = match as_kind {
        "image" => {
            let png = read_clipboard_image_png(app)?;
            let name = unique("png")?;
            ops::create_file(dirp, &name, None, Some(&png), journal).map_err(e)?
        }
        "url" => {
            // The clipboard is read again here and may have changed since the UI chose this
            // kind: only a single-line web address may be written into a shortcut file, as a
            // line break would add keys to it.
            let text = read_clipboard_text(app)?;
            let clipname::ClipText::Url(url) = clipname::classify_text(&text) else {
                return Err("the clipboard no longer holds a web address".into());
            };
            let (ext, body) = clipname::url_shortcut(&url);
            let name = unique(&ext)?;
            ops::create_file(dirp, &name, None, Some(body.as_bytes()), journal).map_err(e)?
        }
        _ => {
            let text = read_clipboard_text(app)?;
            let name = unique("txt")?;
            ops::create_file(dirp, &name, None, Some(text.as_bytes()), journal).map_err(e)?
        }
    };
    Ok(created.to_string_lossy().into_owned())
}

/// Pastes Gall's file clipboard (or external paths) into `dest`.
#[tauri::command]
pub async fn clip_paste_files(
    app: AppHandle,
    dest: PathBuf,
    paths: Option<Vec<PathBuf>>,
    conflict: ConflictPolicy,
    merge: Option<bool>,
) -> R<u64> {
    off_main(app, move |state| {
        let (sources, cut) = match paths {
            Some(p) => (p, false),
            None => {
                let c = state.clipboard.locked().clone();
                (c.paths, c.cut)
            }
        };
        if sources.is_empty() {
            return Err("nothing to paste".into());
        }
        let id = start_task_in(
            state,
            TaskRequest {
                kind: if cut { TaskKind::Move } else { TaskKind::Copy },
                sources,
                dest: Some(dest),
                conflict,
                archive_name: None,
                format: None,
                extract_mode: Default::default(),
                trash_archive: false,
                merge: merge.unwrap_or(false),
            },
        )?;
        if cut {
            *state.clipboard.locked() = FileClipboard::default();
        }
        Ok(id)
    })
    .await
}
