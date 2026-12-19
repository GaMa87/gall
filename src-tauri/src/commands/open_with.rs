//! Commands: open with.

use super::*;

/// Applications registered for `path` (Linux, Windows, macOS), system default first.
#[tauri::command]
pub async fn open_with_apps(path: PathBuf) -> R<Vec<gall_core::util::openwith::AppChoice>> {
    tauri::async_runtime::spawn_blocking(move || gall_core::util::openwith::apps_for(&path))
        .await
        .map_err(e)
}

/// All installed applications on this OS (for "Show all applications" in Open with…).
#[tauri::command]
pub async fn open_with_all_apps() -> R<Vec<gall_core::util::openwith::AppChoice>> {
    tauri::async_runtime::spawn_blocking(gall_core::util::openwith::all_apps)
        .await
        .map_err(e)
}

/// Sets the OS-wide default application for `path`'s file type (Linux `mimeapps.list`, macOS LaunchServices).
#[tauri::command]
pub async fn open_with_set_default(app: AppHandle, path: PathBuf, id: String) -> R<String> {
    off_main(app, move |_| {
        gall_core::util::openwith::set_system_default(&real_path(&path)?, &id).map_err(e)
    })
    .await
}

#[tauri::command]
pub async fn open_with_app(app: AppHandle, path: PathBuf, id: String) -> R<()> {
    off_main(app, move |state| {
        let terminal = state.settings.read_locked().terminal.clone();
        gall_core::util::openwith::open_with_app_in(&real_path(&path)?, &id, &terminal).map_err(e)
    })
    .await
}

/// Shows the system "Open with" dialog; false where there is none.
#[tauri::command]
pub async fn open_with_dialog(app: AppHandle, path: PathBuf) -> R<bool> {
    off_main(app, move |_| {
        gall_core::util::openwith::system_dialog(&real_path(&path)?).map_err(e)
    })
    .await
}

/// Opens paths with a choice's command (see `AppChoice::command`), batching when supported.
#[tauri::command]
pub async fn open_with_run(app: AppHandle, paths: Vec<PathBuf>, command: String) -> R<()> {
    off_main(app, move |state| {
        let terminal = state.settings.read_locked().terminal.clone();
        let materialized = archive_view::materialize(&paths).map_err(e)?;
        gall_core::util::openwith::run_choice_many_in(&materialized, &command, &terminal).map_err(e)
    })
    .await
}

/// Terminals installed on this computer, preferred first.
#[tauri::command]
pub async fn terminal_apps() -> R<Vec<gall_core::util::openwith::AppChoice>> {
    tauri::async_runtime::spawn_blocking(gall_core::util::terminal::terminal_apps)
        .await
        .map_err(e)
}

/// Text editors installed on this computer (Edit with…).
#[tauri::command]
pub async fn editor_apps() -> R<Vec<gall_core::util::openwith::AppChoice>> {
    tauri::async_runtime::spawn_blocking(gall_core::util::terminal::editor_apps)
        .await
        .map_err(e)
}

/// Opens a terminal in `dir` with a command template (Terminal here with…).
#[tauri::command]
pub async fn open_terminal_with(app: AppHandle, dir: String, command: String) -> R<()> {
    off_main(app, move |_| {
        terminal::open_terminal_with(Path::new(&dir), &command).map_err(e)
    })
    .await
}

#[tauri::command]
pub async fn open_with_command(app: AppHandle, path: PathBuf, command: String) -> R<()> {
    off_main(app, move |state| {
        if command.trim().is_empty() {
            return Err("empty command".into());
        }
        let terminal = state.settings.read_locked().terminal.clone();
        gall_core::util::openwith::run_choice_in(
            &real_path(&path)?,
            &command.replace("{file}", "{path}"),
            &terminal,
        )
        .map_err(e)
    })
    .await
}

#[tauri::command]
pub async fn reveal_path(app: AppHandle, window: tauri::WebviewWindow, path: String) -> R<()> {
    // Inside an archive: show the archive file itself.
    let path = archive_view::split_outer(Path::new(&path))
        .map(|(ar, _)| ar.to_string_lossy().into_owned())
        .unwrap_or(path);
    #[cfg(target_os = "linux")]
    if crate::filemanager_dbus::should_reveal_internally(crate::filemanager_dbus::owns_name()) {
        return crate::filemanager_dbus::reveal_in_window(
            &app,
            window.label(),
            PathBuf::from(&path),
        );
    }
    #[cfg(not(target_os = "linux"))]
    let _ = window;
    // The file manager is asked over D-Bus on Linux, which can take seconds.
    tauri::async_runtime::spawn_blocking(move || app.opener().reveal_item_in_dir(path).map_err(e))
        .await
        .map_err(e)?
}

/// What is in the trash (sidebar › Trash window), most recently deleted first.
#[tauri::command]
pub async fn trash_list() -> R<Vec<gall_core::fs::trashbin::TrashEntry>> {
    tauri::async_runtime::spawn_blocking(gall_core::fs::trashbin::list)
        .await
        .map_err(e)?
        .map_err(e)
}

/// The trash items on local drives, to show while [`trash_list`] waits for the other mounts;
/// null when there is nothing to wait for.
#[tauri::command]
pub async fn trash_list_local() -> R<Option<Vec<gall_core::fs::trashbin::TrashEntry>>> {
    tauri::async_runtime::spawn_blocking(gall_core::fs::trashbin::list_local)
        .await
        .map_err(e)
}

/// Puts trash items back where they were deleted from.
#[tauri::command]
pub async fn trash_restore(ids: Vec<String>) -> R<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let _update_gate = mutation_guard();
        gall_core::fs::trashbin::restore(&ids)
    })
    .await
    .map_err(e)?
    .map_err(e)
}

/// Deletes trash items for good (`ids` empty: empties the trash).
#[tauri::command]
pub async fn trash_purge(ids: Vec<String>) -> R<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let _update_gate = mutation_guard();
        if ids.is_empty() {
            gall_core::fs::trashbin::empty()
        } else {
            gall_core::fs::trashbin::purge(&ids)
        }
    })
    .await
    .map_err(e)?
    .map_err(e)
}

#[tauri::command]
pub async fn open_terminal(app: AppHandle, dir: String) -> R<()> {
    off_main(app, move |state| {
        let t = state.settings.read_locked().terminal.clone();
        terminal::open_terminal(Path::new(&dir), &t).map_err(e)
    })
    .await
}
