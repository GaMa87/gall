//! Commands: search.

use super::*;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SearchBatch {
    pub(crate) id: u64,
    pub(crate) entries: Vec<search::SearchHit>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SearchDone {
    pub(crate) id: u64,
    pub(crate) hits: usize,
    pub(crate) cancelled: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SearchHidden {
    pub(crate) id: u64,
    pub(crate) count: usize,
    pub(crate) capped: bool,
}

#[tauri::command]
pub fn search_start(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    id: u64,
    root: String,
    pattern: String,
    include_hidden: bool,
    everything: Option<bool>,
) {
    let everything = everything.unwrap_or(false);
    let app = window.app_handle().clone();
    let cancel = Arc::new(AtomicBool::new(false));
    if let Some(prev) = state
        .search_cancel
        .locked()
        .insert(window.label().to_string(), cancel.clone())
    {
        prev.store(true, Ordering::Relaxed);
    }
    std::thread::spawn(move || {
        use gall_core::fs::search_filter::{CountBudget, FilterConfig};
        let mut batch = Vec::new();
        let mut last = std::time::Instant::now();
        let (opts, filter_cfg) = {
            let st = app.state::<AppState>();
            let s = st.settings.read_locked();
            let filter_cfg = FilterConfig {
                include_hidden,
                respect_gitignore: s.search_respect_gitignore,
                exclude: s.index_exclude.clone(),
                use_gallignore: true,
            };
            let opts = search::SearchOptions {
                include_hidden,
                respect_gitignore: !everything && s.search_respect_gitignore,
                exclude: if everything {
                    vec![]
                } else {
                    s.index_exclude.clone()
                },
                everything,
                ..Default::default()
            };
            (opts, filter_cfg)
        };
        let hits = search::search_annotated(
            Path::new(&root),
            &pattern,
            opts,
            Some(&filter_cfg),
            &cancel,
            |entry| {
                batch.push(entry);
                if batch.len() >= 200 || last.elapsed().as_millis() > 150 {
                    let _ = app.emit(
                        "search-batch",
                        SearchBatch {
                            id,
                            entries: std::mem::take(&mut batch),
                        },
                    );
                    last = std::time::Instant::now();
                }
            },
        );
        if !batch.is_empty() {
            let _ = app.emit("search-batch", SearchBatch { id, entries: batch });
        }
        let cancelled = cancel.load(Ordering::Relaxed);
        let _ = app.emit(
            "search-done",
            SearchDone {
                id,
                hits,
                cancelled,
            },
        );
        // Count hidden matches lazily after visible search finishes so visible results
        // are never delayed.
        if !everything && !cancelled {
            let hidden = search::count_hidden(
                Path::new(&root),
                &pattern,
                &filter_cfg,
                CountBudget::name_default(),
                &cancel,
            );
            if !cancel.load(Ordering::Relaxed) && hidden.count > 0 {
                let _ = app.emit(
                    "search-hidden",
                    SearchHidden {
                        id,
                        count: hidden.count,
                        capped: hidden.capped,
                    },
                );
            }
        }
    });
}

#[tauri::command]
pub fn search_cancel(window: tauri::WebviewWindow, state: State<'_, AppState>) {
    if let Some(c) = state.search_cancel.locked().remove(window.label()) {
        c.store(true, Ordering::Relaxed);
    }
}
