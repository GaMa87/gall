//! Commands: preview.

use super::*;

#[tauri::command]
pub async fn preview_info(state: State<'_, AppState>, path: String) -> R<PreviewInfo> {
    let limit = state.settings.read_locked().preview_text_limit;
    tauri::async_runtime::spawn_blocking(move || {
        preview::preview_info(Path::new(&path), limit).map_err(e)
    })
    .await
    .map_err(e)?
}

pub(crate) fn video_probe_guarded(
    path: &Path,
    cache: &Path,
    cancel: &AtomicBool,
) -> preview::video::VideoProbe {
    // A member inside an archive streams by range; probing would extract it whole first.
    if gall_core::fs::gvfs::is_slow_or_gvfs_mount(path)
        || archive_view::split(path).is_some_and(|(_, inner)| !inner.is_empty())
    {
        return preview::video::VideoProbe {
            platform: std::env::consts::OS.into(),
            ..Default::default()
        };
    }
    preview::video::probe(path, cache, cancel)
}

pub(crate) fn excerpts_guarded(paths: &[String], lines: usize) -> Vec<Option<String>> {
    paths
        .iter()
        .map(|p| {
            let path = Path::new(p);
            if gall_core::fs::gvfs::is_slow_or_gvfs_mount(path) {
                None
            } else {
                preview::excerpt(path, lines)
            }
        })
        .collect()
}

/// Running media probes by (window, ticket): every window numbers its own tickets.
pub(crate) static PROBE_JOBS: std::sync::LazyLock<ProbeJobs> =
    std::sync::LazyLock::new(Default::default);

#[derive(Default)]
pub(crate) struct ProbeJobs(pub(crate) std::sync::Mutex<ProbeJobList>);

#[derive(Default)]
pub(crate) struct ProbeJobList {
    pub(crate) running: Vec<((String, u64), Arc<AtomicBool>)>,
    /// The latest cancelled probes, for calls that start after their cancel.
    pub(crate) cancelled: std::collections::VecDeque<(String, u64)>,
}

impl ProbeJobs {
    /// The cancel flag of a starting probe, already set when its cancel came first.
    pub(crate) fn start(&self, id: (String, u64)) -> Arc<AtomicBool> {
        let mut jobs = self.0.locked();
        let cancel = Arc::new(AtomicBool::new(jobs.cancelled.contains(&id)));
        jobs.running.push((id, cancel.clone()));
        cancel
    }

    pub(crate) fn finish(&self, id: &(String, u64)) {
        self.0.locked().running.retain(|(i, _)| i != id);
    }

    pub(crate) fn cancel(&self, id: (String, u64)) {
        let mut jobs = self.0.locked();
        for (_, flag) in jobs.running.iter().filter(|(i, _)| *i == id) {
            flag.store(true, Ordering::Relaxed);
        }
        if jobs.cancelled.len() >= 64 {
            jobs.cancelled.pop_front();
        }
        jobs.cancelled.push_back(id);
    }
}

/// Codec and a still frame for a video the built-in player could not play (needs FFmpeg).
/// [`video_probe_cancel`] with the same `ticket` kills the running tool.
#[tauri::command]
pub async fn video_probe(
    window: tauri::Window,
    state: State<'_, AppState>,
    path: String,
    ticket: u64,
) -> R<preview::video::VideoProbe> {
    let cache = state.dirs.data.join("cache").join("posters");
    let id = (window.label().to_string(), ticket);
    let cancel = PROBE_JOBS.start(id.clone());
    let probe = tauri::async_runtime::spawn_blocking(move || {
        video_probe_guarded(Path::new(&path), &cache, &cancel)
    })
    .await
    .map_err(e);
    PROBE_JOBS.finish(&id);
    probe
}

#[tauri::command]
pub fn video_probe_cancel(window: tauri::Window, ticket: u64) {
    PROBE_JOBS.cancel((window.label().to_string(), ticket));
}

#[tauri::command]
pub async fn excerpts(paths: Vec<String>, lines: usize) -> Vec<Option<String>> {
    tauri::async_runtime::spawn_blocking(move || excerpts_guarded(&paths, lines))
        .await
        .unwrap_or_default()
}
