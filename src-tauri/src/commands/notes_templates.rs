//! Commands: notes / templates.

use super::*;

#[tauri::command]
pub async fn create_note(app: AppHandle, dir: String, text: String) -> R<String> {
    off_main(app, move |state| {
        let _update_gate = mutation_guard();
        notes::create_note(Path::new(&dir), &text, state.journal())
            .map(lossy)
            .map_err(e)
    })
    .await
}

#[tauri::command]
pub async fn toggle_note(app: AppHandle, path: String) -> R<String> {
    off_main(app, move |state| {
        let _update_gate = mutation_guard();
        notes::toggle_done(Path::new(&path), state.journal())
            .map(lossy)
            .map_err(e)
    })
    .await
}

#[tauri::command]
pub async fn update_note(app: AppHandle, path: String, text: String) -> R<()> {
    off_main(app, move |_| {
        let _update_gate = mutation_guard();
        notes::update_note(Path::new(&path), &text).map_err(e)
    })
    .await
}

#[tauri::command]
pub async fn templates_list(app: AppHandle) -> R<Vec<templates::Template>> {
    off_main(app, |state| {
        templates::list(&state.dirs.templates()).map_err(e)
    })
    .await
}

#[tauri::command]
pub async fn template_add(app: AppHandle, file: String) -> R<String> {
    off_main(app, move |state| {
        let _update_gate = mutation_guard();
        templates::add_from(&state.dirs.templates(), Path::new(&file))
            .map(lossy)
            .map_err(e)
    })
    .await
}
