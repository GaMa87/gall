//! Commands: folder sizes.

use super::*;

/// Running folder size calculations by ticket: a browser cancels its own when it leaves
/// the folder, without stopping the other browser's.
pub(crate) type SizeJobs = std::sync::Mutex<Vec<(u64, Arc<AtomicBool>)>>;
pub(crate) static SIZE_JOBS: std::sync::LazyLock<SizeJobs> =
    std::sync::LazyLock::new(Default::default);
/// The latest cancelled tickets, for calls that start after their cancel.
pub(crate) static SIZE_CANCELLED: std::sync::Mutex<std::collections::VecDeque<u64>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SizeProgress {
    pub(crate) ticket: u64,
    pub(crate) path: String,
    pub(crate) size: gall_core::fs::dirsize::DirSize,
}

/// Total size of everything in folder `path`; running totals arrive as
/// `folder-size-progress` events. Null when cancelled (see [`folder_sizes_cancel`]).
#[tauri::command]
pub async fn folder_size(
    app: AppHandle,
    path: PathBuf,
    ticket: u64,
) -> R<Option<gall_core::fs::dirsize::DirSize>> {
    // A cancel can overtake this call (it runs on the main thread, this one on a worker):
    // then the calculation is over before it starts.
    let cancel = {
        let cancelled = SIZE_CANCELLED.locked();
        let cancel = Arc::new(AtomicBool::new(cancelled.contains(&ticket)));
        SIZE_JOBS.locked().push((ticket, cancel.clone()));
        cancel
    };
    let emitter = app.clone();
    let res = off_main(app, move |_| {
        let name = path.to_string_lossy().into_owned();
        Ok(gall_core::fs::dirsize::dir_size(&path, &cancel, &|s| {
            let _ = emitter.emit(
                "folder-size-progress",
                SizeProgress {
                    ticket,
                    path: name.clone(),
                    size: *s,
                },
            );
        }))
    })
    .await;
    SIZE_JOBS.locked().retain(|(_, c)| Arc::strong_count(c) > 1);
    res
}

/// Stops the folder size calculations started with `ticket`.
#[tauri::command]
pub fn folder_sizes_cancel(ticket: u64) {
    {
        let mut done = SIZE_CANCELLED.locked();
        if done.len() >= 64 {
            done.pop_front();
        }
        done.push_back(ticket);
    }
    let mut jobs = SIZE_JOBS.locked();
    for (_, c) in jobs.iter().filter(|(t, _)| *t == ticket) {
        c.store(true, Ordering::Relaxed);
    }
    jobs.retain(|(t, _)| *t != ticket);
}

/// Git status of the items in `dir` and its branch; null outside a repository.
#[tauri::command]
pub async fn git_status(
    app: AppHandle,
    dir: PathBuf,
) -> R<Option<gall_core::fs::gitstatus::GitStatus>> {
    off_main(app, move |_| Ok(gall_core::fs::gitstatus::status(&dir))).await
}

/// The repository path when Git refuses the repository around `dir` as owned by another
/// user (null otherwise).
#[tauri::command]
pub async fn git_untrusted(app: AppHandle, dir: PathBuf) -> R<Option<String>> {
    off_main(app, move |_| {
        Ok(gall_core::fs::gitstatus::untrusted(&dir).map(lossy))
    })
    .await
}

/// Adds the repository Git refuses around `dir` to the global `safe.directory`.
#[tauri::command]
pub async fn git_trust(app: AppHandle, dir: PathBuf) -> R<String> {
    off_main(app, move |_| {
        gall_core::fs::gitstatus::trust(&dir).map(lossy)
    })
    .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PathUndoResult {
    pub path: String,
    pub undo_id: Option<u64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PathsUndoResult {
    pub paths: Vec<String>,
    pub undo_id: Option<u64>,
}

/// Batch rename: `(path, new name)` pairs as one undo step; returns the new paths.
#[tauri::command]
pub async fn batch_rename(app: AppHandle, items: Vec<(PathBuf, String)>) -> R<Vec<String>> {
    batch_rename_with_undo(app, items).await.map(|r| r.paths)
}

#[tauri::command]
pub async fn batch_rename_with_undo(
    app: AppHandle,
    items: Vec<(PathBuf, String)>,
) -> R<PathsUndoResult> {
    off_main(app, move |state| {
        let _update_gate = mutation_guard();
        let (out, undo_id) = ops::batch_rename_recorded(&items, state.journal()).map_err(e)?;
        Ok(PathsUndoResult {
            paths: out.into_iter().map(lossy).collect(),
            undo_id,
        })
    })
    .await
}

#[tauri::command]
pub async fn create_dir(app: AppHandle, parent: String, name: String) -> R<String> {
    create_dir_with_undo(app, parent, name)
        .await
        .map(|r| r.path)
}

/// Ensures `path` exists as a directory (creating any missing parents; used by Tandem ghost recovery).
#[tauri::command]
pub async fn ensure_dir(app: AppHandle, path: String) -> R<String> {
    off_main(app, move |_| {
        let _update_gate = mutation_guard();
        let target = Path::new(&path);
        std::fs::create_dir_all(target).map_err(|err| format!("create folder: {err}"))?;
        Ok(lossy(target.to_path_buf()))
    })
    .await
}

#[tauri::command]
pub async fn create_dir_with_undo(
    app: AppHandle,
    parent: String,
    name: String,
) -> R<PathUndoResult> {
    off_main(app, move |state| {
        let _update_gate = mutation_guard();
        let (p, undo_id) =
            ops::create_dir_recorded(Path::new(&parent), &name, state.journal()).map_err(e)?;
        Ok(PathUndoResult {
            path: lossy(p),
            undo_id: Some(undo_id),
        })
    })
    .await
}

#[tauri::command]
pub async fn create_file(
    app: AppHandle,
    parent: String,
    name: String,
    template: Option<String>,
) -> R<String> {
    create_file_with_undo(app, parent, name, template)
        .await
        .map(|r| r.path)
}

#[tauri::command]
pub async fn create_file_with_undo(
    app: AppHandle,
    parent: String,
    name: String,
    template: Option<String>,
) -> R<PathUndoResult> {
    off_main(app, move |state| {
        let _update_gate = mutation_guard();
        let (p, undo_id) = ops::create_file_recorded(
            Path::new(&parent),
            &name,
            template.as_deref().map(Path::new),
            None,
            state.journal(),
        )
        .map_err(e)?;
        Ok(PathUndoResult {
            path: lossy(p),
            undo_id: Some(undo_id),
        })
    })
    .await
}

/// Ctrl+D: copies each item next to itself as a background task (progress, cancel).
/// Returns where the copies will be, so the UI can select them as they appear.
#[tauri::command]
pub async fn duplicate(app: AppHandle, paths: Vec<PathBuf>) -> R<Vec<String>> {
    off_main(app, move |state| {
        let targets = ops::duplicate_targets(&paths);
        start_task_in(
            state,
            TaskRequest {
                kind: TaskKind::Duplicate,
                sources: paths,
                dest: None,
                conflict: ConflictPolicy::KeepBoth,
                archive_name: None,
                format: None,
                extract_mode: Default::default(),
                trash_archive: false,
                merge: false,
            },
        )?;
        Ok(targets.into_iter().map(lossy).collect())
    })
    .await
}

#[tauri::command]
pub async fn trash(state: State<'_, AppState>, paths: Vec<PathBuf>) -> R<Option<u64>> {
    let journal = state.journal().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _update_gate = mutation_guard();
        let (res, undo_id) = ops::trash_items_recorded(&paths, &journal);
        res.map(|()| undo_id).map_err(e)
    })
    .await
    .map_err(e)?
}

#[tauri::command]
pub async fn symlink(app: AppHandle, target: String, dest_dir: String) -> R<String> {
    off_main(app, move |state| {
        let _update_gate = mutation_guard();
        ops::symlink(Path::new(&target), Path::new(&dest_dir), state.journal())
            .map(lossy)
            .map_err(e)
    })
    .await
}

/// An empty journal or folder history is a normal undo outcome.
pub(crate) fn undo_result(result: gall_core::Result<String>) -> R<Option<String>> {
    match result {
        Ok(message) => Ok(Some(message)),
        Err(gall_core::CoreError::NothingToUndo) => Ok(None),
        Err(err) => Err(e(err)),
    }
}

/// Undo can move items back across drives or read the whole trash: off the main thread.
#[tauri::command]
pub async fn undo(app: AppHandle, permanent: Option<bool>) -> R<Option<String>> {
    let permanent = permanent.unwrap_or(false);
    off_main(app, move |state| {
        let _update_gate = mutation_guard();
        undo_result(state.journal().undo_with(permanent))
    })
    .await
}

#[tauri::command]
pub async fn undo_peek(app: AppHandle) -> R<Option<String>> {
    off_main(app, |state| Ok(state.journal().peek_description())).await
}

/// Per-panel undo: the most recent operation that touched `dir`.
#[tauri::command]
pub async fn undo_in(app: AppHandle, dir: String, permanent: Option<bool>) -> R<Option<String>> {
    let permanent = permanent.unwrap_or(false);
    off_main(app, move |state| {
        let _update_gate = mutation_guard();
        undo_result(state.journal().undo_in_with(Path::new(&dir), permanent))
    })
    .await
}

#[tauri::command]
pub async fn undo_peek_in(app: AppHandle, dir: String) -> R<Option<String>> {
    off_main(app, move |state| {
        Ok(state.journal().peek_in(Path::new(&dir)))
    })
    .await
}

/// Undo a specific operation by its stable journal ID (used by notification Undo actions).
#[tauri::command]
pub async fn undo_by_id(app: AppHandle, id: u64, permanent: Option<bool>) -> R<Option<String>> {
    let permanent = permanent.unwrap_or(false);
    off_main(app, move |state| {
        let _update_gate = mutation_guard();
        undo_result(state.journal().undo_by_id_with(id, permanent))
    })
    .await
}

/// The real file for a path inside an archive (extracted into the cache); other paths
/// unchanged. Opening, "Open with" and dragging out work on the extracted copy.
pub(crate) fn real_path(path: &Path) -> R<PathBuf> {
    archive_view::materialize(&[path.to_path_buf()])
        .map(|mut v| v.remove(0))
        .map_err(e)
}

/// Opens an archive on the web for browsing: returns the local path that stands for it.
#[tauri::command]
pub async fn archive_open_url(url: String) -> R<PathBuf> {
    tauri::async_runtime::spawn_blocking(move || gall_core::fs::remote::open(&url).map_err(e))
        .await
        .map_err(e)?
}

/// An archive (or a folder inside one) as a real folder in the cache, for comparing.
#[tauri::command]
pub async fn archive_tree(path: PathBuf) -> R<PathBuf> {
    tauri::async_runtime::spawn_blocking(move || archive_view::materialize_tree(&path).map_err(e))
        .await
        .map_err(e)?
}

/// What extracting an archive would write, to warn before a likely zip bomb.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveSummary {
    pub(crate) files: usize,
    pub(crate) unpacked: u64,
    pub(crate) packed: u64,
    pub(crate) suspicious: bool,
}

#[tauri::command]
pub async fn archive_summary(path: PathBuf) -> R<ArchiveSummary> {
    tauri::async_runtime::spawn_blocking(move || {
        let (archive, _) = archive_view::split(&path)
            .ok_or_else(|| format!("{} is not an archive Gall can browse", path.display()))?;
        let (files, unpacked, packed, suspicious) = archive_view::summary(&archive).map_err(e)?;
        Ok(ArchiveSummary {
            files,
            unpacked,
            packed,
            suspicious,
        })
    })
    .await
    .map_err(e)?
}

/// Real files for paths that may lie inside archives (copy, clipboard, drag out).
#[tauri::command]
pub async fn archive_materialize(paths: Vec<PathBuf>) -> R<Vec<PathBuf>> {
    tauri::async_runtime::spawn_blocking(move || archive_view::materialize(&paths).map_err(e))
        .await
        .map_err(e)?
}

/// Password for an encrypted archive, kept in memory until Gall exits.
#[tauri::command]
pub fn archive_password(path: PathBuf, password: String) {
    archive_view::set_password(&path, &password);
}

#[tauri::command]
pub async fn shortcut_resolve(path: String) -> R<Option<FileEntry>> {
    tauri::async_runtime::spawn_blocking(move || {
        let path = real_path(Path::new(&path))?;
        gall_core::util::shortcut::resolve(&path).map_err(e)
    })
    .await
    .map_err(e)?
}

#[tauri::command]
pub async fn open_path(app: AppHandle, state: State<'_, AppState>, path: String) -> R<()> {
    let app_for_opener = app.clone();
    let terminal = state.settings.read_locked().terminal.clone();
    let rules = state.settings.read_locked().open_rules.clone();
    let p = PathBuf::from(&path);
    let fallback_path = tauri::async_runtime::spawn_blocking(move || -> R<Option<String>> {
        let resolved = real_path(&p)?;
        // An application chosen with Open with › Ctrl+Enter wins over the system default.
        if let Some(rule) = gall_core::storage::settings::OpenRule::find(&rules, &resolved) {
            gall_core::util::openwith::run_choice_in(&resolved, &rule.command, &terminal)
                .map_err(e)?;
            return Ok(None);
        }
        // Linux: programs, AppImages, scripts and .desktop files with the execute bit run,
        // as in a file manager; MIME lookup alone would not execute them.
        if let Some(r) = gall_core::util::openwith::open_executable(&resolved, &terminal) {
            r.map_err(e)?;
            return Ok(None);
        }
        // Native default opener: Freedesktop MIME + Terminal=true on Linux, ShellExecuteW on
        // Windows, LaunchServices `/usr/bin/open` on macOS.
        if let Some(r) = gall_core::util::openwith::open_default_in(&resolved, &terminal) {
            r.map_err(e)?;
            return Ok(None);
        }
        Ok(Some(resolved.to_string_lossy().into_owned()))
    })
    .await
    .map_err(e)??;
    if let Some(p) = fallback_path {
        app_for_opener
            .opener()
            .open_path(p, None::<&str>)
            .map_err(e)?;
    }
    Ok(())
}

/// Opens multiple files, batching files that share a rule or multi-file default handler (`%F`/`%U`).
#[tauri::command]
pub async fn open_paths(app: AppHandle, state: State<'_, AppState>, paths: Vec<PathBuf>) -> R<()> {
    if paths.is_empty() {
        return Ok(());
    }
    let app_for_opener = app.clone();
    let terminal = state.settings.read_locked().terminal.clone();
    let rules = state.settings.read_locked().open_rules.clone();
    let fallbacks = tauri::async_runtime::spawn_blocking(move || -> R<Vec<String>> {
        let materialized = archive_view::materialize(&paths).map_err(e)?;
        let mut by_rule: Vec<(String, Vec<PathBuf>)> = Vec::new();
        let mut defaults: Vec<PathBuf> = Vec::new();
        for p in materialized {
            if let Some(rule) = gall_core::storage::settings::OpenRule::find(&rules, &p) {
                if let Some(g) = by_rule.iter_mut().find(|g| g.0 == rule.command) {
                    g.1.push(p);
                } else {
                    by_rule.push((rule.command.clone(), vec![p]));
                }
                continue;
            }
            if let Some(r) = gall_core::util::openwith::open_executable(&p, &terminal) {
                r.map_err(e)?;
                continue;
            }
            defaults.push(p);
        }
        for (command, batch) in by_rule {
            gall_core::util::openwith::run_choice_many_in(&batch, &command, &terminal)
                .map_err(e)?;
        }
        let mut flatpak_fallbacks = Vec::new();
        if !defaults.is_empty() {
            if cfg!(target_os = "linux") && gall_core::util::hostspawn::in_flatpak() {
                flatpak_fallbacks.extend(
                    defaults
                        .into_iter()
                        .map(|p| p.to_string_lossy().into_owned()),
                );
            } else {
                gall_core::util::openwith::open_default_many_in(&defaults, &terminal).map_err(e)?;
            }
        }
        Ok(flatpak_fallbacks)
    })
    .await
    .map_err(e)??;
    for p in fallbacks {
        app_for_opener
            .opener()
            .open_path(p, None::<&str>)
            .map_err(e)?;
    }
    Ok(())
}

/// Runs `path` with administrator privileges (Windows `runas` verb).
#[tauri::command]
pub async fn open_elevated(app: AppHandle, path: PathBuf) -> R<()> {
    off_main(app, move |_| {
        gall_core::util::openwith::open_elevated(&real_path(&path)?).map_err(e)
    })
    .await
}
