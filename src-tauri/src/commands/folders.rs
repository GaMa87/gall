//! Commands: listing / drives / prefs.

use super::*;

#[tauri::command]
pub async fn list_dir(
    state: State<'_, AppState>,
    path: String,
    opts: ListOptions,
) -> R<Vec<FileEntry>> {
    let index = state.index.clone();
    tauri::async_runtime::spawn_blocking(move || {
        // A stopped WSL distribution is started first, with a timeout and a clear message.
        gall_core::fs::wsl::prepare(Path::new(&path)).map_err(e)?;
        let list = listing::list_dir(Path::new(&path), opts).map_err(e)?;
        // Quick Open learns what the pane just read, so new files appear without a rescan.
        let children: Vec<(String, bool)> =
            list.iter().map(|f| (f.name.clone(), f.is_dir)).collect();
        index.upsert_dir(Path::new(&path), &children);
        Ok(list)
    })
    .await
    .map_err(e)?
}

/// The entries of exactly these paths (a result set spans many folders).
#[tauri::command]
pub async fn list_paths(paths: Vec<PathBuf>) -> R<Vec<FileEntry>> {
    tauri::async_runtime::spawn_blocking(move || listing::list_paths(&paths))
        .await
        .map_err(e)
}

/// Groups of files with identical content among `paths` (for result sets).
#[tauri::command]
pub async fn identical_groups(paths: Vec<PathBuf>) -> R<Vec<Vec<String>>> {
    tauri::async_runtime::spawn_blocking(move || {
        gall_core::fs::dupes::identical_groups(&paths)
            .into_iter()
            .map(|g| g.into_iter().map(lossy).collect())
            .collect()
    })
    .await
    .map_err(e)
}

#[tauri::command]
pub fn identical_cancel() {
    gall_core::fs::dupes::cancel();
}

#[tauri::command]
pub async fn list_drives() -> R<Vec<drives::Drive>> {
    tauri::async_runtime::spawn_blocking(drives::list_drives)
        .await
        .map_err(e)
}

/// Cloud storage folders (OneDrive, Dropbox, Google Drive, iCloud, …) on this computer.
#[tauri::command]
pub async fn list_cloud_folders() -> R<Vec<gall_core::fs::cloud::CloudFolder>> {
    tauri::async_runtime::spawn_blocking(|| {
        // On Windows/macOS, Google Drive for Desktop appears as a drive labelled "Google Drive".
        // On Linux, cloud folders live in $HOME or $XDG_RUNTIME_DIR/gvfs, so avoid re-walking mounts.
        let drives = if cfg!(any(windows, target_os = "macos")) {
            drives::list_drives()
        } else {
            Vec::new()
        };
        gall_core::fs::cloud::detect(&drives)
    })
    .await
    .map_err(e)
}
