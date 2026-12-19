//! Commands: watching.

use super::*;

#[tauri::command]
pub async fn watch(app: AppHandle, path: String) -> R<()> {
    off_main(app, move |state| {
        state.watcher.watch(Path::new(&path)).map_err(e)
    })
    .await
}

#[tauri::command]
pub fn unwatch(state: State<'_, AppState>, path: String) {
    state.watcher.unwatch(Path::new(&path));
}
