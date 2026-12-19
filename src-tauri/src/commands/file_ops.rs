//! Commands: file operations.

use super::*;

/// Starts a background file task (checking the destination touches the disk).
#[tauri::command]
pub async fn start_task(app: AppHandle, req: TaskRequest) -> R<u64> {
    off_main(app, move |state| start_task_in(state, req)).await
}

pub(crate) fn start_task_in(state: &AppState, req: TaskRequest) -> R<u64> {
    let _update_gate = mutation_guard();
    if let (Some(dest), TaskKind::Copy | TaskKind::Move) = (&req.dest, req.kind) {
        let keep = state.settings.read_locked().recent_destinations;
        let _ = state.db.record_destination(&dest.to_string_lossy(), keep);
    }
    state.tasks.start(req).map_err(e)
}

#[tauri::command]
pub fn cancel_task(state: State<'_, AppState>, id: u64) -> bool {
    state.tasks.cancel(id)
}

/// Runs file-system work on a worker thread, with the app state at hand. Commands that
/// are not `async` run on the main thread, where a slow or hung drive (a sleeping NFS or
/// SMB share) would freeze the whole window.
pub(crate) async fn off_main<T, F>(app: AppHandle, f: F) -> R<T>
where
    T: Send + 'static,
    F: FnOnce(&AppState) -> R<T> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(move || f(&app.state::<AppState>()))
        .await
        .map_err(e)?
}

pub(crate) fn lossy(p: PathBuf) -> String {
    p.to_string_lossy().into_owned()
}

#[tauri::command]
pub async fn find_conflicts(
    app: AppHandle,
    sources: Vec<PathBuf>,
    dest: PathBuf,
) -> R<Vec<PathBuf>> {
    off_main(app, move |_| Ok(ops::find_conflicts(&sources, &dest))).await
}

/// Conflicts of a copy or move into `dest`, with what merging folders would leave.
#[tauri::command]
pub async fn conflict_info(
    app: AppHandle,
    sources: Vec<PathBuf>,
    dest: PathBuf,
) -> R<ops::ConflictInfo> {
    off_main(app, move |_| Ok(ops::conflict_info(&sources, &dest))).await
}

/// The paths of `paths` that still exist (after a delete that stopped part-way).
#[tauri::command]
pub async fn find_existing(app: AppHandle, paths: Vec<PathBuf>) -> R<Vec<PathBuf>> {
    off_main(app, move |_| {
        Ok(paths
            .into_iter()
            .filter(|p| std::fs::symlink_metadata(p).is_ok())
            .collect())
    })
    .await
}

#[tauri::command]
pub async fn rename(app: AppHandle, path: String, new_name: String) -> R<String> {
    off_main(app, move |state| {
        let _update_gate = mutation_guard();
        // Tags follow through the move hook (see lib.rs).
        ops::rename(Path::new(&path), &new_name, state.journal())
            .map(lossy)
            .map_err(e)
    })
    .await
}
