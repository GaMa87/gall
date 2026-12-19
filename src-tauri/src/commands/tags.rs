//! Commands: tags / destinations.

use super::*;

#[tauri::command]
pub async fn tags_in(app: AppHandle, dir: String) -> R<Vec<Tagged>> {
    off_main(app, move |state| state.db.tags_in(&dir).map_err(e)).await
}

#[tauri::command]
pub fn set_tag(state: State<'_, AppState>, paths: Vec<String>, color: u8) -> R<()> {
    state.db.set_tags(&paths, color).map_err(e)
}

#[tauri::command]
pub async fn tagged(app: AppHandle, color: Option<u8>) -> R<Vec<Tagged>> {
    off_main(app, move |state| state.db.tagged(color).map_err(e)).await
}

#[tauri::command]
pub async fn destinations(app: AppHandle) -> R<Vec<String>> {
    off_main(app, |state| state.db.destinations().map_err(e)).await
}

#[tauri::command]
pub fn clear_destinations(state: State<'_, AppState>) -> R<()> {
    state.db.clear_destinations().map_err(e)
}
