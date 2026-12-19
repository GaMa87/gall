//! Commands: quick open index / find in files.

use super::*;

/// Adds `path` to the `.gallignore` next to it, so Quick Open, find in files and the
/// name search skip it. Returns the `.gallignore` path, or None when it was already
/// listed there. Quick Open drops it at once, and every later rebuild reads the
/// `.gallignore`, so no rebuild is forced (a whole-system walk per hidden item); an
/// already-running scan is cancelled if it may still publish the newly hidden item.
#[tauri::command]
pub async fn hide_from_search(app: AppHandle, path: String) -> R<Option<String>> {
    tauri::async_runtime::spawn_blocking(move || {
        let _update_gate = mutation_guard();
        let p = Path::new(&path);
        let (file, added) = gall_core::fs::ignorefile::hide_from_search(p).map_err(e)?;
        let st = app.state::<AppState>();
        st.index.forget_under(p);
        let mut folder_scan = st.folder_scan.locked();
        if let Some(f) = folder_scan.as_ref() {
            let active = f.index.is_building() || f.index.age().is_none();
            if active {
                f.cancel.store(true, Ordering::Relaxed);
            }
            f.index.forget_under(p);
            if active {
                folder_scan.take();
            }
        }
        drop(folder_scan);
        if let Some(f) = st.everything_scan.locked().take() {
            f.cancel.store(true, Ordering::Relaxed);
        }
        if st.index.is_building() {
            index_rebuild_bg(&app, &st, 0);
        }
        Ok(added.then(|| file.to_string_lossy().into_owned()))
    })
    .await
    .map_err(e)?
}

/// Undoes "Hide from search", or makes an exception for an item a pattern hides.
#[tauri::command]
pub async fn show_in_search(
    app: AppHandle,
    path: String,
) -> R<gall_core::fs::ignorefile::ShowOutcome> {
    use gall_core::fs::ignorefile::ShowOutcome;
    tauri::async_runtime::spawn_blocking(move || {
        let _update_gate = mutation_guard();
        let out = gall_core::fs::ignorefile::show_in_search(Path::new(&path)).map_err(e)?;
        if matches!(
            out,
            ShowOutcome::Removed { .. } | ShowOutcome::Excepted { .. }
        ) {
            let st = app.state::<AppState>();
            // The folder scan is read again on its next use, with the item.
            if let Some(f) = st.folder_scan.locked().take() {
                f.cancel.store(true, Ordering::Relaxed);
            }
            if let Some(f) = st.everything_scan.locked().take() {
                f.cancel.store(true, Ordering::Relaxed);
            }
            index_rebuild_bg(&app, &st, 0);
        }
        Ok(out)
    })
    .await
    .map_err(e)?
}

/// Which items of `dir` a `.gallignore` hides from search (dimmed in the list).
#[tauri::command]
pub async fn search_hidden(
    app: AppHandle,
    dir: String,
) -> R<gall_core::fs::ignorefile::HiddenState> {
    tauri::async_runtime::spawn_blocking(move || {
        let st = gall_core::fs::ignorefile::hidden_state(Path::new(&dir));
        // Noticed a hand edit to a .gallignore here or above: Quick Open follows it.
        if gall_core::fs::ignorefile::take_changed() {
            let st = app.state::<AppState>();
            if let Some(f) = st.everything_scan.locked().take() {
                f.cancel.store(true, Ordering::Relaxed);
            }
            index_rebuild_bg(&app, &st, 0);
        }
        st
    })
    .await
    .map_err(e)
}

pub(crate) fn index_options(s: &Settings) -> (Vec<PathBuf>, gall_core::fs::index::IndexOptions) {
    use gall_core::fs::index::{system_roots, IndexOptions};
    let roots: Vec<PathBuf> = if s.index_roots.is_empty() {
        system_roots()
    } else {
        s.index_roots
            .iter()
            .map(|r| PathBuf::from(npath::expand(r)))
            .collect()
    };
    let opts = IndexOptions {
        include_hidden: s.index_hidden,
        respect_gitignore: s.index_respect_gitignore,
        exclude: s.index_exclude.clone(),
        ..Default::default()
    };
    (roots, opts)
}

/// Cancels the running build so a requested rebuild starts right away.
pub(crate) static INDEX_CANCEL: AtomicBool = AtomicBool::new(false);

/// Starts a background rebuild unless one is running or the index is younger
/// than `max_age_s`. Emits `index-updated` when done.
///
/// A forced rebuild (`max_age_s == 0`) requested while one is running (e.g. the indexed
/// folders changed during the first full scan) cancels it and makes the build thread start
/// over, so the request is never dropped. The request is recorded in the index before anything
/// else: `status().building` is then true without a gap from the request to the end of the
/// build that includes it, which is what callers wait for.
/// Where the finished index is kept so the next start can search before its first scan ends.
pub fn index_cache_path() -> Option<PathBuf> {
    dirs::cache_dir().map(|d| d.join("gall").join("index.cache"))
}

pub fn index_rebuild_bg(app: &AppHandle, state: &AppState, max_age_s: u64) -> bool {
    let idx = state.index.clone();
    let forced = max_age_s == 0;
    if forced {
        idx.request_rebuild();
    }
    if idx.is_building() {
        if forced {
            INDEX_CANCEL.store(true, Ordering::SeqCst);
        }
        return false;
    }
    if idx.age().is_some_and(|a| a.as_secs() < max_age_s) {
        return false;
    }
    idx.request_rebuild();
    idx.set_preferred(&dirs::home_dir().into_iter().collect::<Vec<_>>());
    let app = app.clone();
    let thread_idx = idx.clone();
    let started = std::thread::Builder::new()
        .name("file-index".into())
        .spawn(move || loop {
            INDEX_CANCEL.store(false, Ordering::SeqCst);
            let (roots, opts) = {
                let st = app.state::<AppState>();
                let s = st.settings.read_locked();
                index_options(&s)
            };
            let ran = thread_idx.rebuild(&roots, &opts, &INDEX_CANCEL);
            if ran {
                if let Some(cache) = index_cache_path() {
                    let _ = thread_idx.save_cache(&cache);
                }
                let _ = app.emit("index-updated", thread_idx.status());
            }
            // Another build owns the disk walk and the requests: it reruns if one came later.
            // A cancelled build left the old snapshot in place, so it always runs again.
            if !ran || !(thread_idx.rebuild_requested() || INDEX_CANCEL.load(Ordering::SeqCst)) {
                break;
            }
        })
        .is_ok();
    if !started {
        idx.withdraw_request();
    }
    started
}
#[tauri::command]
pub fn index_status(state: State<'_, AppState>) -> gall_core::fs::index::IndexStatus {
    state.index.status()
}

/// `force` rebuilds now; otherwise only when the index is older than a minute.
#[tauri::command]
pub fn index_refresh(app: AppHandle, state: State<'_, AppState>, force: bool) -> bool {
    index_rebuild_bg(&app, &state, if force { 0 } else { 60 })
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ScopeInfo {
    /// The system index holds the folder.
    pub(crate) covered: bool,
    /// Not covered: Quick Open's own scan of it is still running.
    pub(crate) scanning: bool,
    /// Not covered: items found by that scan.
    pub(crate) entries: usize,
}

pub(crate) fn check_index_scope(roots: &[PathBuf], p: &Path) -> Option<ScopeInfo> {
    if gall_core::fs::gvfs::is_slow_or_gvfs_mount(p) {
        return Some(ScopeInfo {
            covered: false,
            scanning: false,
            entries: 0,
        });
    }
    if gall_core::fs::index::index_covers(roots, p) {
        return Some(ScopeInfo {
            covered: true,
            scanning: false,
            entries: 0,
        });
    }
    None
}

pub(crate) fn index_covers_guarded(
    app: &AppHandle,
    state: &AppState,
    roots: &[PathBuf],
    p: &Path,
) -> ScopeInfo {
    if let Some(info) = check_index_scope(roots, p) {
        return info;
    }
    let fi = folder_scan(app, state, p);
    ScopeInfo {
        covered: false,
        scanning: fi.is_building() || fi.age().is_none(),
        entries: fi.status().entries,
    }
}

/// Whether the system index holds `path`. When it does not (WSL, a network share),
/// the folder scan starts right away, so results are ready by the time one types.
#[tauri::command]
pub async fn index_covers(app: AppHandle, path: String) -> R<ScopeInfo> {
    off_main(app.clone(), move |state| {
        let roots = index_options(&state.settings.read_locked()).0;
        Ok(index_covers_guarded(&app, state, &roots, Path::new(&path)))
    })
    .await
}

/// Seconds a folder scan is reused before Quick Open scans the folder again.
pub(crate) const FOLDER_SCAN_FRESH_S: u64 = 120;

/// What a folder scan depends on besides the folder: scanned again when it changes.
pub(crate) fn scan_key(o: &gall_core::fs::index::IndexOptions) -> String {
    format!(
        "{}|{}|{}",
        o.include_hidden,
        o.respect_gitignore,
        o.exclude.join("\n")
    )
}

/// The index of a folder the system index does not hold (see [`index_covers`]):
/// reused while fresh and built with the current settings, else scanned again in the
/// background (`index-updated` when done).
pub(crate) fn folder_scan(app: &AppHandle, state: &AppState, root: &Path) -> Arc<FileIndex> {
    let opts = index_options(&state.settings.read_locked()).1;
    let key = scan_key(&opts);
    let mut g = state.folder_scan.locked();
    if let Some(f) = g.as_ref() {
        let stale = f
            .index
            .age()
            .is_some_and(|a| a.as_secs() >= FOLDER_SCAN_FRESH_S);
        if root.starts_with(&f.root) && !stale && f.key == key && !f.cancel.load(Ordering::Relaxed)
        {
            return f.index.clone();
        }
        f.cancel.store(true, Ordering::Relaxed);
    }
    let index = Arc::new(FileIndex::new());
    let cancel = Arc::new(AtomicBool::new(false));
    *g = Some(crate::state::FolderScan {
        root: root.to_path_buf(),
        index: index.clone(),
        cancel: cancel.clone(),
        key,
    });
    let (app, idx, root) = (app.clone(), index.clone(), root.to_path_buf());
    let _ = std::thread::Builder::new()
        .name("folder-scan".into())
        .spawn(move || {
            // A stopped WSL distribution is started first, as when opening it.
            if gall_core::fs::wsl::prepare(&root).is_err() {
                return;
            }
            idx.rebuild(std::slice::from_ref(&root), &opts, &cancel);
            if !cancel.load(Ordering::Relaxed) {
                let st = app.state::<AppState>();
                let _ = app.emit("index-updated", st.index.status());
            }
        });
    index
}

/// Signal raised when an on-demand `everything_scan` finishes its initial build.
pub(crate) type ScanSignal = Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>;

/// Unfiltered scan of `roots` (for Quick Open's `Alt+I` mode, in either a single
/// folder or `everywhere`): keeps all ignored items and marks each normally-hidden
/// entry so Quick Open can badge/dim them. Returns the index and an optional signal
/// waited on briefly when a fresh scan starts.
pub(crate) fn everything_scan(
    app: &AppHandle,
    state: &AppState,
    roots: &[PathBuf],
    priority: &[PathBuf],
    max_entries: usize,
) -> (Arc<FileIndex>, Option<ScanSignal>) {
    let mut opts = index_options(&state.settings.read_locked()).1;
    opts.everything = true;
    opts.priority_roots = priority.to_vec();
    opts.max_entries = max_entries;
    let roots_key = roots
        .iter()
        .map(|r| r.to_string_lossy())
        .collect::<Vec<_>>()
        .join("\0");
    let key = format!("{roots_key}::{}", scan_key(&opts));
    let first_root = roots.first().cloned().unwrap_or_default();
    let mut g = state.everything_scan.locked();
    if let Some(f) = g.as_ref() {
        let stale = f
            .index
            .age()
            .is_some_and(|a| a.as_secs() >= FOLDER_SCAN_FRESH_S);
        // Exact roots match: hidden-ness depends on the search root (starting inside
        // an ignored folder keeps its direct children visible).
        if f.key == key && !stale && !f.cancel.load(Ordering::Relaxed) {
            return (f.index.clone(), None);
        }
        f.cancel.store(true, Ordering::Relaxed);
    }
    let index = Arc::new(FileIndex::new());
    index.set_preferred(&dirs::home_dir().into_iter().collect::<Vec<_>>());
    let cancel = Arc::new(AtomicBool::new(false));
    let done = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
    *g = Some(crate::state::FolderScan {
        root: first_root,
        index: index.clone(),
        cancel: cancel.clone(),
        key,
    });
    let (app, idx, roots, done_tx) = (app.clone(), index.clone(), roots.to_vec(), done.clone());
    let _ = std::thread::Builder::new()
        .name("everything-scan".into())
        .spawn(move || {
            for r in &roots {
                let _ = gall_core::fs::wsl::prepare(r);
            }
            idx.rebuild(&roots, &opts, &cancel);
            {
                let mut finished = done_tx.0.locked();
                *finished = true;
                done_tx.1.notify_all();
            }
            if !cancel.load(Ordering::Relaxed) {
                let st = app.state::<AppState>();
                let _ = app.emit("index-updated", st.index.status());
            }
        });
    (index, Some(done))
}

pub(crate) fn priority_dirs(priority: Option<String>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(p) = priority.filter(|s| !s.is_empty()) {
        out.push(PathBuf::from(p));
    }
    if let Some(h) = dirs::home_dir() {
        if !out.contains(&h) {
            out.push(h);
        }
    }
    out
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn index_query(
    app: AppHandle,
    state: State<'_, AppState>,
    query: String,
    scope: Option<String>,
    limit: usize,
    include_ignored: Option<bool>,
    priority: Option<String>,
    all: Option<bool>,
) -> R<gall_core::fs::index::IndexResult> {
    let include_ignored = include_ignored.unwrap_or(false);
    // Quick Open shows a page of the best matches; collecting them into a result set asks for all.
    let cap = if all.unwrap_or(false) { 20_000 } else { 500 };
    let clamped_limit = limit.clamp(1, cap);
    if gall_core::fs::index::is_path_prefix_query(&query) {
        let include_hidden = include_ignored || state.settings.read_locked().index_hidden;
        return tauri::async_runtime::spawn_blocking(move || {
            gall_core::fs::index::query_path_prefix(&query, include_hidden, clamped_limit)
                .unwrap_or(gall_core::fs::index::IndexResult {
                    hits: Vec::new(),
                    total: 0,
                    searched: 0,
                    elapsed_ms: 0,
                    scanning: false,
                })
        })
        .await
        .map_err(e);
    }
    let scope = scope.map(PathBuf::from);
    let roots = index_options(&state.settings.read_locked()).0;
    if include_ignored && !query.trim().is_empty() {
        if scope
            .as_deref()
            .is_some_and(gall_core::fs::gvfs::is_slow_or_gvfs_mount)
        {
            return Ok(gall_core::fs::index::IndexResult {
                hits: Vec::new(),
                total: 0,
                searched: 0,
                elapsed_ms: 0,
                scanning: false,
            });
        }
        let (idx, wait) = if let Some(root) = scope.as_ref() {
            everything_scan(&app, &state, std::slice::from_ref(root), &[], 500_000)
        } else {
            let prio = priority_dirs(priority);
            everything_scan(&app, &state, &roots, &prio, 1_500_000)
        };
        return tauri::async_runtime::spawn_blocking(move || {
            if let Some(sig) = wait {
                let guard = sig.0.locked();
                if !*guard {
                    let _ = sig
                        .1
                        .wait_timeout(guard, std::time::Duration::from_millis(150));
                }
            }
            let mut r = idx.query(&query, scope.as_deref(), limit.clamp(1, cap));
            r.scanning = idx.is_building() || idx.age().is_none();
            r
        })
        .await
        .map_err(e);
    }
    let live = scope
        .as_deref()
        .filter(|s| {
            !query.trim().is_empty()
                && !gall_core::fs::gvfs::is_slow_or_gvfs_mount(s)
                && !gall_core::fs::index::index_covers(&roots, s)
        })
        .map(|s| folder_scan(&app, &state, s));
    let idx = live.clone().unwrap_or_else(|| state.index.clone());
    tauri::async_runtime::spawn_blocking(move || {
        let mut r = idx.query(&query, scope.as_deref(), limit.clamp(1, cap));
        r.scanning = live.is_some() && (idx.is_building() || idx.age().is_none());
        r
    })
    .await
    .map_err(e)
}

/// Counts entries hidden by search filters under `scope` (or across all indexed
/// roots when `scope` is `None` / "everywhere") that match Quick Open's fuzzy
/// `query`, within a strict budget. Cancels any prior in-flight count.
#[tauri::command]
pub async fn index_hidden_count(
    state: State<'_, AppState>,
    query: String,
    scope: Option<String>,
    priority: Option<String>,
) -> R<gall_core::fs::search_filter::HiddenCount> {
    use gall_core::fs::search_filter::{CountBudget, FilterConfig};
    let cancel = Arc::new(AtomicBool::new(false));
    if let Some(prev) = state.quick_hidden_cancel.locked().replace(cancel.clone()) {
        prev.store(true, Ordering::Relaxed);
    }
    if query.trim().is_empty() || gall_core::fs::index::is_path_prefix_query(&query) {
        return Ok(gall_core::fs::search_filter::HiddenCount::default());
    }
    let (roots, filter_cfg) = {
        let s = state.settings.read_locked();
        let roots = index_options(&s).0;
        let filter_cfg = FilterConfig {
            include_hidden: s.index_hidden,
            respect_gitignore: s.index_respect_gitignore,
            exclude: s.index_exclude.clone(),
            use_gallignore: true,
        };
        (roots, filter_cfg)
    };
    tauri::async_runtime::spawn_blocking(move || match scope {
        Some(dir) => gall_core::fs::index::count_hidden(
            Path::new(&dir),
            &query,
            &filter_cfg,
            CountBudget::name_default(),
            &cancel,
        ),
        None => {
            let prio = priority_dirs(priority);
            gall_core::fs::index::count_hidden_roots(
                &roots,
                &prio,
                &query,
                &filter_cfg,
                CountBudget::name_default(),
                &cancel,
            )
        }
    })
    .await
    .map_err(e)
}

#[tauri::command]
pub fn index_hidden_cancel(state: State<'_, AppState>) {
    if let Some(c) = state.quick_hidden_cancel.locked().take() {
        c.store(true, Ordering::Relaxed);
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GrepBatch {
    pub(crate) id: u64,
    pub(crate) files: Vec<grep::FileMatches>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GrepDone {
    pub(crate) id: u64,
    pub(crate) stats: grep::GrepStats,
    pub(crate) cancelled: bool,
    pub(crate) error: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GrepHidden {
    pub(crate) id: u64,
    pub(crate) count: usize,
    pub(crate) capped: bool,
}

#[tauri::command]
pub fn grep_start(
    app: AppHandle,
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    id: u64,
    root: String,
    pattern: String,
    mut opts: grep::GrepOptions,
) {
    let cancel = Arc::new(AtomicBool::new(false));
    if let Some(prev) = state
        .grep_cancel
        .locked()
        .insert(window.label().to_string(), cancel.clone())
    {
        prev.store(true, Ordering::Relaxed);
    }
    {
        let s = state.settings.read_locked();
        opts.default_exclude = s.index_exclude.clone();
        // Same hidden-files choice as Quick Open (`.git` stays out via `default_exclude`).
        opts.include_hidden = s.index_hidden;
        // Keep the user's gitignore setting even under `everything`, so `grep::grep`
        // knows which matches would normally have been gitignored; `grep::grep` itself
        // skips gitignore enforcement when `opts.everything` is true.
        opts.respect_gitignore = s.search_respect_gitignore;
    }
    std::thread::spawn(move || {
        // Workers push into a channel; this thread batches emits (~10/s).
        let (tx, rx) = crossbeam_channel::unbounded::<grep::FileMatches>();
        let app2 = app.clone();
        let pump = std::thread::spawn(move || {
            let mut batch = Vec::new();
            let mut last = std::time::Instant::now();
            loop {
                match rx.recv_timeout(std::time::Duration::from_millis(100)) {
                    Ok(f) => batch.push(f),
                    Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                    Err(_) => break,
                }
                if !batch.is_empty() && (batch.len() >= 100 || last.elapsed().as_millis() >= 100) {
                    let _ = app2.emit(
                        "grep-batch",
                        GrepBatch {
                            id,
                            files: std::mem::take(&mut batch),
                        },
                    );
                    last = std::time::Instant::now();
                }
            }
            if !batch.is_empty() {
                let _ = app2.emit("grep-batch", GrepBatch { id, files: batch });
            }
        });
        let res = grep::grep(Path::new(&root), &pattern, &opts, &cancel, &|f| {
            let _ = tx.send(f);
        });
        drop(tx);
        let _ = pump.join();
        let (stats, error) = match res {
            Ok(s) => (s, None),
            Err(err) => (grep::GrepStats::default(), Some(err)),
        };
        let cancelled = cancel.load(Ordering::Relaxed);
        let has_error = error.is_some();
        let _ = app.emit(
            "grep-done",
            GrepDone {
                id,
                stats,
                cancelled,
                error,
            },
        );
        // Count hidden matches lazily after visible grep finishes.
        if !opts.everything && !cancelled && !has_error {
            if let Ok(hidden) = grep::count_hidden(
                Path::new(&root),
                &pattern,
                &opts,
                gall_core::fs::search_filter::CountBudget::grep_default(),
                &cancel,
            ) {
                if !cancel.load(Ordering::Relaxed) && hidden.count > 0 {
                    let _ = app.emit(
                        "grep-hidden",
                        GrepHidden {
                            id,
                            count: hidden.count,
                            capped: hidden.capped,
                        },
                    );
                }
            }
        }
    });
}

#[tauri::command]
pub fn grep_cancel(window: tauri::WebviewWindow, state: State<'_, AppState>) {
    if let Some(c) = state.grep_cancel.locked().remove(window.label()) {
        c.store(true, Ordering::Relaxed);
    }
}

#[tauri::command]
pub async fn grep_context(
    path: String,
    line: u64,
    before: u64,
    after: u64,
) -> R<Vec<(u64, String)>> {
    tauri::async_runtime::spawn_blocking(move || {
        grep::read_context(Path::new(&path), line, before.min(200), after.min(200)).map_err(e)
    })
    .await
    .map_err(e)?
}
