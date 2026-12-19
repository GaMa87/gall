//! Commands: Git windows.

use super::*;

#[tauri::command]
pub async fn git_graph(
    path: PathBuf,
    comparison: Option<bool>,
    reflog: Option<bool>,
    limit: Option<usize>,
    reference: Option<String>,
) -> R<gall_core::fs::gitgraph::Graph> {
    tauri::async_runtime::spawn_blocking(move || {
        gall_core::fs::gitgraph::query_history(
            &path,
            comparison.unwrap_or(false),
            reflog.unwrap_or(false),
            limit.unwrap_or(200),
            reference.as_deref(),
        )
    })
    .await
    .map_err(e)?
    .map_err(e)
}
/// History and repository state in one call, with the work tree status read once.
/// Read-only: it must not wait on the mutation gate.
#[tauri::command]
pub async fn git_graph_view(
    path: PathBuf,
    comparison: Option<bool>,
    reflog: Option<bool>,
    limit: Option<usize>,
    reference: Option<String>,
) -> R<gall_core::fs::gitrepository::GraphView> {
    tauri::async_runtime::spawn_blocking(move || {
        gall_core::fs::gitrepository::graph_view(
            &path,
            comparison.unwrap_or(false),
            reflog.unwrap_or(false),
            limit.unwrap_or(200),
            reference.as_deref().filter(|s| !s.is_empty()),
        )
    })
    .await
    .map_err(e)?
    .map_err(e)
}
#[derive(serde::Serialize)]
pub struct ScopedGitHistory {
    pub(crate) history: gall_core::fs::gitinspect::FileHistoryPage,
    pub(crate) repository: gall_core::fs::gitrepository::Repository,
}

#[tauri::command]
pub async fn git_scoped_history(path: PathBuf, file: PathBuf, limit: usize) -> R<ScopedGitHistory> {
    tauri::async_runtime::spawn_blocking(move || {
        let repository = gall_core::fs::gitrepository::snapshot(&path).map_err(e)?;
        let history = gall_core::fs::gitinspect::scoped_history(
            std::path::Path::new(&repository.root),
            &file,
            limit,
            Some(repository.head.as_str()).filter(|head| !head.is_empty()),
        )
        .map_err(e)?;
        Ok(ScopedGitHistory {
            history,
            repository,
        })
    })
    .await
    .map_err(e)?
}

/// Where HEAD and the branches have been. Reads files only.
#[tauri::command]
pub async fn git_reflog(path: PathBuf) -> R<gall_core::fs::gitreflog::Reflog> {
    tauri::async_runtime::spawn_blocking(move || gall_core::fs::gitreflog::reflog(&path))
        .await
        .map_err(e)?
        .map_err(e)
}
/// The operations of this work tree that can be undone and redone. Reads files only.
#[tauri::command]
pub async fn git_journal(path: PathBuf) -> R<gall_core::fs::gitjournal::View> {
    tauri::async_runtime::spawn_blocking(move || gall_core::fs::gitjournal::view(&path))
        .await
        .map_err(e)?
        .map_err(e)
}
/// Runs a blocking Git operation with structured throttled `"git-progress"` events when
/// `progress_id` is supplied. When `None`, executes `f` directly with zero overhead.
pub(crate) fn run_with_git_progress<R>(
    app: &AppHandle,
    progress_id: Option<String>,
    operation: &str,
    phase: &str,
    pipeline: gall_core::fs::gitprogress::Pipeline,
    cancellable: bool,
    f: impl FnOnce() -> R,
) -> R {
    let Some(id) = progress_id.filter(|s| !s.is_empty()) else {
        return f();
    };
    let app = app.clone();
    let tracker = Arc::new(std::sync::Mutex::new(
        gall_core::fs::gitprogress::ProgressTracker::new(
            id,
            operation,
            pipeline,
            cancellable,
            move |progress| {
                let _ = app.emit("git-progress", progress);
            },
        ),
    ));
    {
        let mut guard = tracker.locked();
        guard.start(phase);
    }
    gall_core::fs::gitprogress::with_tracker(tracker, f)
}

pub(crate) fn repository_action_meta(
    request: &gall_core::fs::gitrepository::Request,
) -> (&'static str, &'static str) {
    use gall_core::fs::gitrepository::Request;
    match request {
        Request::Merge { .. } | Request::MergeWithMode { .. } => ("merge", "Merging"),
        Request::Rebase { .. } => ("rebase", "Rebasing"),
        Request::CherryPick { .. } | Request::CherryPickMany { .. } => {
            ("cherryPick", "Cherry-picking")
        }
        Request::Revert { .. } => ("revert", "Reverting"),
        Request::IntegrateMerge { revert: true, .. } => ("revert", "Reverting"),
        Request::IntegrateMerge { revert: false, .. } => ("cherryPick", "Cherry-picking"),
        Request::Reset { .. } => ("reset", "Resetting working tree"),
        Request::StashSave { .. } => ("stash", "Saving stash"),
        Request::StashApply { .. } => ("stash", "Applying stash"),
        Request::StashPop { .. } => ("stash", "Popping stash"),
        Request::StashBranch { .. } => ("stash", "Creating branch from stash"),
        Request::Continue => ("continue", "Continuing operation"),
        Request::Skip => ("skip", "Skipping step"),
        Request::Abort => ("abort", "Aborting operation"),
        _ => ("repository", "Running Git operation"),
    }
}

pub(crate) fn advanced_action_meta(
    request: &gall_core::fs::gitadvanced::Request,
) -> (
    &'static str,
    &'static str,
    gall_core::fs::gitprogress::Pipeline,
) {
    use gall_core::fs::gitadvanced::Request;
    use gall_core::fs::gitprogress::Pipeline;
    match request {
        Request::Clone { .. } => ("clone", "Cloning repository", Pipeline::Clone),
        Request::CreateWorktree { .. } | Request::QuickWorktree(_) => {
            ("worktree", "Creating worktree", Pipeline::Worktree)
        }
        Request::UndoWorktree { .. }
        | Request::RemoveWorktree { .. }
        | Request::RemoveWorktreeWithIgnored { .. }
        | Request::RemoveWorktreeWithSnapshot { .. } => {
            ("worktree", "Removing worktree", Pipeline::Single)
        }
        Request::MoveWorktree { .. } => ("worktree", "Moving worktree", Pipeline::Single),
        Request::RepairWorktree { .. } => ("worktree", "Repairing worktree", Pipeline::Single),
        Request::PruneWorktrees => ("worktree", "Pruning worktrees", Pipeline::Single),
        Request::InitSubmodule { .. } | Request::UpdateSubmodule { .. } => {
            ("submodule", "Updating submodule", Pipeline::Fetch)
        }
        Request::SyncSubmodules { .. } => ("submodule", "Syncing submodules", Pipeline::Fetch),
        Request::DeinitSubmodule { .. } => {
            ("submodule", "Deinitializing submodule", Pipeline::Single)
        }
        Request::BisectStart { .. }
        | Request::BisectGood
        | Request::BisectBad
        | Request::BisectSkip
        | Request::BisectReset
        | Request::BisectCheckout => ("bisect", "Running bisect", Pipeline::Single),
        Request::ExportPatch { .. } | Request::ExportPatches { .. } => {
            ("patch", "Exporting patches", Pipeline::Single)
        }
        Request::ApplyPatch { .. } | Request::ApplyPatchText { .. } => {
            ("patch", "Applying patch", Pipeline::Single)
        }
        Request::CompressDatabase { .. } => {
            ("maintenance", "Compressing Git database", Pipeline::Single)
        }
        Request::RecoverLostObjects => {
            ("maintenance", "Looking for lost objects", Pipeline::Single)
        }
        Request::VerifyRepository => ("maintenance", "Verifying repository", Pipeline::Single),
        Request::WriteCommitGraph => ("maintenance", "Writing commit graph", Pipeline::Single),
        Request::SetConfig { .. } => ("maintenance", "Changing Git settings", Pipeline::Single),
        Request::DeleteGoneBranches { .. } => {
            ("maintenance", "Deleting branches", Pipeline::Single)
        }
        Request::RecoverCommit { .. }
        | Request::DeleteLocks { .. }
        | Request::ClearGcLog
        | Request::SetBackgroundMaintenance { .. } => {
            ("maintenance", "Running Git maintenance", Pipeline::Single)
        }
        _ => ("advanced", "Running Git operation", Pipeline::Single),
    }
}

/// Undoes or redoes until `applied` operations are applied; `expected` is the number shown.
#[tauri::command]
pub async fn git_journal_move(
    app: AppHandle,
    path: PathBuf,
    applied: usize,
    expected: usize,
    progress_id: Option<String>,
) -> R<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let _gate = mutation_guard();
        run_with_git_progress(
            &app,
            progress_id,
            "journal",
            "Restoring Git state",
            gall_core::fs::gitprogress::Pipeline::Single,
            false,
            || gall_core::fs::gitjournal::move_to(&path, applied, expected),
        )
    })
    .await
    .map_err(e)?
    .map_err(e)
}
/// The number of the latest commit search of each window; an older one stops.
pub(crate) static GIT_SEARCHES: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, u64>>,
> = std::sync::LazyLock::new(Default::default);

pub(crate) fn git_search_latest(window: &str, ticket: u64) -> u64 {
    let mut all = GIT_SEARCHES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let latest = all.entry(window.to_owned()).or_default();
    *latest = (*latest).max(ticket);
    *latest
}

#[derive(Clone, serde::Serialize)]
pub(crate) struct GitSearchHits {
    pub(crate) ticket: u64,
    pub(crate) lines: String,
}

/// Searches the whole history. Matches arrive as `git-search-hits` events with the ticket of
/// the search; a newer ticket of the same window (or [`git_search_cancel`]) stops it.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn git_search(
    app: AppHandle,
    window: tauri::WebviewWindow,
    path: PathBuf,
    query: gall_core::fs::gitsearch::CommitQuery,
    reflog: bool,
    reference: Option<String>,
    ticket: u64,
    progress_id: Option<String>,
) -> R<gall_core::fs::gitsearch::SearchEnd> {
    let label = window.label().to_owned();
    git_search_latest(&label, ticket);
    tauri::async_runtime::spawn_blocking(move || {
        run_with_git_progress(
            &app,
            progress_id,
            "search",
            "Searching history",
            gall_core::fs::gitprogress::Pipeline::Single,
            true,
            || {
                gall_core::fs::gitsearch::search(
                    &path,
                    &query,
                    reflog,
                    reference.as_deref().filter(|name| !name.is_empty()),
                    &|| git_search_latest(&label, 0) != ticket,
                    |lines| {
                        let _ = window.emit_to(
                            tauri::EventTarget::webview_window(&label),
                            "git-search-hits",
                            GitSearchHits { ticket, lines },
                        );
                    },
                )
            },
        )
    })
    .await
    .map_err(e)?
    .map_err(e)
}

/// Stops every search of the window up to `ticket`.
#[tauri::command]
pub fn git_search_cancel(window: tauri::WebviewWindow, ticket: u64) {
    git_search_latest(window.label(), ticket + 1);
}
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn git_switch(
    app: AppHandle,
    path: PathBuf,
    target: String,
    branch: bool,
    action: String,
    message: String,
    expected: Option<String>,
    progress_id: Option<String>,
) -> R<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let _gate = mutation_guard();
        run_with_git_progress(
            &app,
            progress_id,
            "checkout",
            if branch {
                "Switching branch"
            } else {
                "Checking out commit"
            },
            gall_core::fs::gitprogress::Pipeline::Single,
            false,
            || {
                if let Some(expected) = expected {
                    if gall_core::fs::gitrepository::snapshot(&path)?.token != expected {
                        return Err(gall_core::CoreError::Other(
                            "Repository changed. Refresh and review checkout again.".into(),
                        ));
                    }
                }
                gall_core::fs::gitgraph::switch(&path, &target, branch, &action, &message)
            },
        )
    })
    .await
    .map_err(e)?
    .map_err(e)
}

#[tauri::command]
pub async fn git_wip_list(path: PathBuf) -> R<Vec<gall_core::fs::gitwip::Wip>> {
    tauri::async_runtime::spawn_blocking(move || gall_core::fs::gitwip::list(&path))
        .await
        .map_err(e)?
        .map_err(e)
}
#[tauri::command]
pub async fn git_wip_discard(path: PathBuf, branch: String) -> R<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let _gate = mutation_guard();
        gall_core::fs::gitwip::discard(&path, &branch)
    })
    .await
    .map_err(e)?
    .map_err(e)
}
#[tauri::command]
pub async fn git_wip_stash(path: PathBuf, branch: String) -> R<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let _gate = mutation_guard();
        gall_core::fs::gitwip::to_stash(&path, &branch)
    })
    .await
    .map_err(e)?
    .map_err(e)
}
#[tauri::command]
pub async fn git_workspace(path: PathBuf) -> R<gall_core::fs::gitworktree::Workspace> {
    tauri::async_runtime::spawn_blocking(move || gall_core::fs::gitworktree::workspace(&path))
        .await
        .map_err(e)?
        .map_err(e)
}
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn git_index_action(
    app: AppHandle,
    path: PathBuf,
    action: gall_core::fs::gitworktree::IndexAction,
    file: Option<String>,
    message: String,
    expected: String,
    progress_id: Option<String>,
) -> R<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let _gate = mutation_guard();
        run_with_git_progress(
            &app,
            progress_id,
            "index",
            "Updating Git index",
            gall_core::fs::gitprogress::Pipeline::Single,
            false,
            || {
                gall_core::fs::gitworktree::index_action(
                    &path,
                    action,
                    file.as_deref(),
                    &message,
                    &expected,
                )
            },
        )
    })
    .await
    .map_err(e)?
    .map_err(e)
}
#[tauri::command]
pub async fn git_file_patch(path: PathBuf, file: String, staged: bool) -> R<String> {
    tauri::async_runtime::spawn_blocking(move || {
        gall_core::fs::gitworktree::patch(&path, &file, staged)
    })
    .await
    .map_err(e)?
    .map_err(e)
}

#[tauri::command]
pub async fn git_checkout_commit_file(path: PathBuf, commit: String, file: String) -> R<()> {
    tauri::async_runtime::spawn_blocking(move || {
        gall_core::fs::gitrepository::checkout_commit_file(&path, &commit, &file)
    })
    .await
    .map_err(e)?
    .map_err(e)
}

#[tauri::command]
pub async fn git_commit_details(
    path: PathBuf,
    commit: String,
    base: Option<String>,
) -> R<gall_core::fs::gitinspect::Details> {
    tauri::async_runtime::spawn_blocking(move || {
        gall_core::fs::gitinspect::details(&path, &commit, base.as_deref())
    })
    .await
    .map_err(e)?
    .map_err(e)
}
#[tauri::command]
pub async fn git_commit_diff(path: PathBuf, commit: String) -> R<String> {
    tauri::async_runtime::spawn_blocking(move || {
        gall_core::fs::gitinspect::commit_diff(&path, &commit)
    })
    .await
    .map_err(e)?
    .map_err(e)
}
/// The commit as an applicable email-style patch, for the clipboard.
#[tauri::command]
pub async fn git_commit_patch_text(path: PathBuf, commit: String) -> R<String> {
    tauri::async_runtime::spawn_blocking(move || {
        gall_core::fs::gitinspect::commit_patch_text(&path, &commit)
    })
    .await
    .map_err(e)?
    .map_err(e)
}
#[tauri::command]
pub async fn git_commit_patch(
    path: PathBuf,
    commit: String,
    base: Option<String>,
    file: String,
) -> R<String> {
    tauri::async_runtime::spawn_blocking(move || {
        gall_core::fs::gitinspect::patch(&path, &commit, base.as_deref(), &file)
    })
    .await
    .map_err(e)?
    .map_err(e)
}
#[tauri::command]
pub async fn git_worktree_comparison(
    path: PathBuf,
) -> R<gall_core::fs::gitinspect::WorktreeComparison> {
    tauri::async_runtime::spawn_blocking(move || {
        gall_core::fs::gitinspect::worktree_comparison(&path)
    })
    .await
    .map_err(e)?
    .map_err(e)
}

#[tauri::command]
pub async fn git_file_history(
    app: AppHandle,
    path: PathBuf,
    file: String,
    limit: Option<usize>,
    commit: Option<String>,
    progress_id: Option<String>,
) -> R<Vec<gall_core::fs::gitinspect::HistoryEntry>> {
    tauri::async_runtime::spawn_blocking(move || {
        run_with_git_progress(
            &app,
            progress_id,
            "fileHistory",
            "Loading file history",
            gall_core::fs::gitprogress::Pipeline::Single,
            false,
            || {
                gall_core::fs::gitinspect::file_history(
                    &path,
                    &file,
                    limit.unwrap_or(200),
                    commit.as_deref(),
                )
            },
        )
    })
    .await
    .map_err(e)?
    .map_err(e)
}
/// The history of lines of a file. A newer ticket of the same window (or
/// [`git_line_history_cancel`]) stops it.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn git_line_history(
    app: AppHandle,
    window: tauri::WebviewWindow,
    path: PathBuf,
    commit: String,
    file: String,
    start: u32,
    end: u32,
    ticket: u64,
    progress_id: Option<String>,
) -> R<gall_core::fs::gitinspect::LineHistory> {
    let label = format!("lines:{}", window.label());
    git_search_latest(&label, ticket);
    tauri::async_runtime::spawn_blocking(move || {
        run_with_git_progress(
            &app,
            progress_id,
            "lineHistory",
            "Loading line history",
            gall_core::fs::gitprogress::Pipeline::Single,
            true,
            || {
                gall_core::fs::gitinspect::line_history(
                    &path,
                    &commit,
                    &file,
                    (start, end),
                    200,
                    &|| git_search_latest(&label, 0) != ticket,
                )
            },
        )
    })
    .await
    .map_err(e)?
    .map_err(e)
}
/// Stops the line history of the window up to `ticket`.
#[tauri::command]
pub fn git_line_history_cancel(window: tauri::WebviewWindow, ticket: u64) {
    git_search_latest(&format!("lines:{}", window.label()), ticket + 1);
}
#[tauri::command]
pub async fn git_commit_content(path: PathBuf, commit: String, file: String) -> R<String> {
    tauri::async_runtime::spawn_blocking(move || {
        gall_core::fs::gitinspect::content(&path, &commit, &file)
    })
    .await
    .map_err(e)?
    .map_err(e)
}
#[tauri::command]
pub async fn git_conflict(
    path: PathBuf,
    file: String,
) -> R<gall_core::fs::gitrepository::Conflict> {
    tauri::async_runtime::spawn_blocking(move || {
        gall_core::fs::gitrepository::conflict(&path, &file)
    })
    .await
    .map_err(e)?
    .map_err(e)
}
#[derive(Clone, serde::Serialize)]
pub(crate) struct GitBlamePart {
    pub(crate) ticket: u64,
    pub(crate) part: gall_core::fs::gitblame::BlamePart,
}

/// Blame of a file. Lines arrive as `git-blame-part` events with the ticket; a second blame of the
/// window does not stop the first, [`git_blame_cancel`] does. With `absolute` the file is a path on
/// disk, else a name in the repository of `path`.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn git_blame_lines(
    app: AppHandle,
    window: tauri::WebviewWindow,
    path: PathBuf,
    commit: Option<String>,
    file: String,
    absolute: bool,
    ticket: u64,
    progress_id: Option<String>,
) -> R<gall_core::fs::gitblame::BlameEnd> {
    let label = window.label().to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        run_with_git_progress(
            &app,
            progress_id,
            "blame",
            "Blaming file",
            gall_core::fs::gitprogress::Pipeline::Single,
            true,
            || {
                let (root, name) = if absolute {
                    gall_core::fs::gitblame::locate(Path::new(&file))?
                } else {
                    (path, file)
                };
                let end = gall_core::fs::gitblame::blame(
                    &root,
                    commit.as_deref(),
                    &name,
                    &|| blame_cancelled(&label, ticket, false),
                    |part| {
                        let _ = window.emit_to(
                            tauri::EventTarget::webview_window(&label),
                            "git-blame-part",
                            GitBlamePart { ticket, part },
                        );
                    },
                );
                blame_cancelled(&label, ticket, true);
                end
            },
        )
    })
    .await
    .map_err(e)?
    .map_err(e)
}

/// Which commits the staged changes belong to. Changes nothing.
#[tauri::command]
pub async fn git_absorb_propose(
    app: AppHandle,
    window: tauri::WebviewWindow,
    path: PathBuf,
    ticket: u64,
    progress_id: Option<String>,
) -> R<gall_core::fs::gitabsorb::Proposal> {
    let label = format!("absorb:{}", window.label());
    tauri::async_runtime::spawn_blocking(move || {
        run_with_git_progress(
            &app,
            progress_id,
            "absorb",
            "Analyzing staged changes",
            gall_core::fs::gitprogress::Pipeline::Single,
            true,
            || {
                let result = gall_core::fs::gitabsorb::propose_cancellable(&path, &|| {
                    blame_cancelled(&label, ticket, false)
                });
                blame_cancelled(&label, ticket, true);
                result
            },
        )
    })
    .await
    .map_err(e)?
    .map_err(e)
}

#[tauri::command]
pub fn git_absorb_cancel(window: tauri::WebviewWindow, ticket: u64) {
    cancel_blame(format!("absorb:{}", window.label()), ticket);
}
/// Puts staged changes into commits; returns how many were rewritten.
#[tauri::command]
pub async fn git_absorb_apply(
    app: AppHandle,
    path: PathBuf,
    assignments: Vec<gall_core::fs::gitabsorb::Assignment>,
    expected: String,
    progress_id: Option<String>,
) -> R<usize> {
    tauri::async_runtime::spawn_blocking(move || {
        let _gate = mutation_guard();
        run_with_git_progress(
            &app,
            progress_id,
            "absorb",
            "Absorbing changes",
            gall_core::fs::gitprogress::Pipeline::Single,
            false,
            || gall_core::fs::gitabsorb::apply(&path, &assignments, &expected),
        )
    })
    .await
    .map_err(e)?
    .map_err(e)
}
/// A version of an image of a repository as a file to show.
#[tauri::command]
pub async fn git_image(
    path: PathBuf,
    side: gall_core::fs::gitimages::Side,
) -> R<gall_core::fs::gitimages::Image> {
    tauri::async_runtime::spawn_blocking(move || gall_core::fs::gitimages::image(&path, &side))
        .await
        .map_err(e)?
        .map_err(e)
}
/// What merging one commit into another would do; `git_forecast_cancel` stops it.
#[tauri::command]
pub async fn git_forecast(
    window: tauri::WebviewWindow,
    path: PathBuf,
    ours: String,
    theirs: String,
    ticket: u64,
) -> R<gall_core::fs::gitforecast::Forecast> {
    let label = format!("forecast:{}", window.label());
    tauri::async_runtime::spawn_blocking(move || {
        let found = gall_core::fs::gitforecast::forecast(&path, &ours, &theirs, &|| {
            blame_cancelled(&label, ticket, false)
        });
        blame_cancelled(&label, ticket, true);
        found
    })
    .await
    .map_err(e)?
    .map_err(e)
}

/// Where one of the three inputs of a merge comes from.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum MergeSource {
    Text {
        text: String,
    },
    /// A file on disk; one that does not exist is a missing stage, not an error.
    File {
        path: PathBuf,
    },
    /// A stage of an unresolved file: 1 the common ancestor, 2 ours, 3 theirs.
    GitStage {
        path: PathBuf,
        file: String,
        stage: u8,
    },
}

/// The three inputs of a merge; `None`: the stage does not exist.
#[derive(Deserialize)]
pub struct MergeRequest {
    pub(crate) base: Option<MergeSource>,
    pub(crate) left: Option<MergeSource>,
    pub(crate) right: Option<MergeSource>,
}

pub(crate) fn merge_bytes(source: &Option<MergeSource>) -> R<Option<Vec<u8>>> {
    use std::io::Read;
    let limit = gall_core::merge::MAX_STAGE_BYTES;
    match source {
        None => Ok(None),
        Some(MergeSource::Text { text }) => Ok(Some(text.clone().into_bytes())),
        Some(MergeSource::File { path }) => match std::fs::File::open(path) {
            Ok(file) => {
                let mut bytes = Vec::new();
                // One byte over the limit tells the merge that the file is too large.
                file.take(limit as u64 + 1)
                    .read_to_end(&mut bytes)
                    .map_err(e)?;
                Ok(Some(bytes))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(e(error)),
        },
        Some(MergeSource::GitStage { path, file, stage }) => {
            gall_core::fs::gitinspect::conflict_stage(path, file, *stage, limit).map_err(e)
        }
    }
}

/// Runs `work` on the inputs of a request off the main thread; `merge_cancel` with the ticket stops it.
pub(crate) async fn merge_job<T: Send + 'static>(
    window: tauri::WebviewWindow,
    request: MergeRequest,
    ticket: u64,
    work: impl FnOnce(&gall_core::merge::Inputs, &dyn Fn() -> bool) -> gall_core::Result<T>
        + Send
        + 'static,
) -> R<T> {
    let label = format!("merge:{}", window.label());
    tauri::async_runtime::spawn_blocking(move || {
        let found = (|| {
            let (base, left, right) = (
                merge_bytes(&request.base)?,
                merge_bytes(&request.left)?,
                merge_bytes(&request.right)?,
            );
            let inputs = gall_core::merge::Inputs {
                base: base.as_deref(),
                left: left.as_deref(),
                right: right.as_deref(),
            };
            work(&inputs, &|| blame_cancelled(&label, ticket, false)).map_err(e)
        })();
        blame_cancelled(&label, ticket, true);
        found
    })
    .await
    .map_err(e)?
}

/// The chunks of a three-way merge, or why there is none (binary, a missing or too large stage). Reads only.
#[tauri::command]
pub async fn merge_three_way(
    window: tauri::WebviewWindow,
    request: MergeRequest,
    ticket: u64,
) -> R<gall_core::merge::Outcome> {
    merge_job(window, request, ticket, |inputs, cancel| {
        gall_core::merge::merge(inputs, cancel)
    })
    .await
}

/// The result of the merge with a choice per conflict, only when every conflict has one. Nothing is written.
#[tauri::command]
pub async fn merge_resolve(
    window: tauri::WebviewWindow,
    request: MergeRequest,
    choices: std::collections::BTreeMap<String, gall_core::merge::Choice>,
    ticket: u64,
) -> R<gall_core::merge::Resolution> {
    merge_job(window, request, ticket, move |inputs, cancel| {
        gall_core::merge::resolve(inputs, &choices, cancel)
    })
    .await
}

/// The unfinished merge with markers for the conflicts that have no choice yet; `None` when the inputs are not text.
#[tauri::command]
pub async fn merge_preview(
    window: tauri::WebviewWindow,
    request: MergeRequest,
    choices: std::collections::BTreeMap<String, gall_core::merge::Choice>,
    ticket: u64,
) -> R<Option<gall_core::merge::Preview>> {
    merge_job(window, request, ticket, move |inputs, cancel| {
        gall_core::merge::preview(inputs, &choices, cancel)
    })
    .await
}

/// Stops a merge of the window.
#[tauri::command]
pub fn merge_cancel(window: tauri::WebviewWindow, ticket: u64) {
    cancel_blame(format!("merge:{}", window.label()), ticket);
}

/// Runs PDF extraction in an isolated child process with memory and wall-clock limits so a crafted
/// PDF cannot retain memory in the main app process and cancellation kills it immediately.
pub(crate) fn extract_pdf_isolated(
    path: &std::path::Path,
    cancelled: &dyn Fn() -> bool,
) -> std::result::Result<gall_core::doc_compare::Extracted, String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    if cancelled() {
        return Err("Cancelled".into());
    }
    let meta = std::fs::metadata(path).map_err(e)?;
    if meta.len() > gall_core::doc_compare::MAX_PDF_BYTES as u64 {
        return Err(format!(
            "The PDF is larger than {} MiB, the most that is read for a comparison",
            gall_core::doc_compare::MAX_PDF_BYTES / (1024 * 1024)
        ));
    }
    let Ok(exe) = std::env::current_exe() else {
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .map_err(e)?
            .take((gall_core::doc_compare::MAX_PDF_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(e)?;
        return gall_core::doc_compare::extract_pdf(&bytes, cancelled).map_err(e);
    };
    let mut child = Command::new(exe)
        .arg(gall_core::doc_compare::PDF_WORKER_ARG)
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(e)?;
    let stdout = child.stdout.take().ok_or("pdf worker stdout missing")?;
    let max_json = (gall_core::doc_compare::MAX_TEXT_BYTES * 4) as u64;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.take(max_json).read_to_end(&mut buf);
        buf
    });

    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            return Err("Cancelled".into());
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            return Err("Reading the PDF timed out".into());
        }
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Err(err.to_string());
            }
        }
    };
    let payload = reader.join().unwrap_or_default();
    if !status.success() || payload.is_empty() {
        return Err("The PDF could not be read safely (memory or format limit exceeded)".into());
    }
    serde_json::from_slice::<std::result::Result<gall_core::doc_compare::Extracted, String>>(
        &payload,
    )
    .map_err(|err| format!("The PDF worker returned invalid output: {err}"))?
}

/// The text and positioned layout blocks of a document (`.docx` or `.pdf`) for comparison.
/// Reads the file up to a limit, never follows an external link, and `doc_extract_cancel` stops it.
/// PDF extraction runs in an isolated child process with memory and wall-clock limits.
#[tauri::command]
pub async fn doc_extract(
    window: tauri::WebviewWindow,
    path: PathBuf,
    ticket: u64,
) -> R<gall_core::doc_compare::Extracted> {
    let label = format!("doc:{}", window.label());
    tauri::async_runtime::spawn_blocking(move || {
        let found = (|| {
            let extension = path
                .extension()
                .map(|x| x.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if extension != "docx" && extension != "pdf" {
                return Err(
                    "Only Word documents (.docx) and PDF files can be compared as text".to_string(),
                );
            }
            let cancelled = || blame_cancelled(&label, ticket, false);
            if extension == "pdf" {
                extract_pdf_isolated(&path, &cancelled)
            } else {
                use std::io::Read;
                let limit = gall_core::doc_compare::MAX_FILE_BYTES as u64;
                let mut bytes = Vec::new();
                std::fs::File::open(&path)
                    .map_err(e)?
                    .take(limit + 1)
                    .read_to_end(&mut bytes)
                    .map_err(e)?;
                gall_core::doc_compare::extract_docx(&bytes, &cancelled).map_err(e)
            }
        })();
        blame_cancelled(&label, ticket, true);
        found
    })
    .await
    .map_err(e)?
}

/// Stops the extraction of the window.
#[tauri::command]
pub fn doc_extract_cancel(window: tauri::WebviewWindow, ticket: u64) {
    cancel_blame(format!("doc:{}", window.label()), ticket);
}

/// Stops a forecast of the window.
#[tauri::command]
pub fn git_forecast_cancel(window: tauri::WebviewWindow, ticket: u64) {
    cancel_blame(format!("forecast:{}", window.label()), ticket);
}

/// Cancelled blames and forecasts that may still be running, by window and ticket.
pub(crate) static CANCELLED_BLAMES: std::sync::Mutex<std::collections::BTreeSet<(String, u64)>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

/// Whether a blame was cancelled; `ended` forgets it.
pub(crate) fn blame_cancelled(label: &str, ticket: u64, ended: bool) -> bool {
    let mut all = CANCELLED_BLAMES.locked();
    let key = (label.to_owned(), ticket);
    if ended {
        all.remove(&key)
    } else {
        all.contains(&key)
    }
}

/// Stops a blame of the window.
#[tauri::command]
pub fn git_blame_cancel(window: tauri::WebviewWindow, ticket: u64) {
    cancel_blame(window.label().to_owned(), ticket);
}

pub(crate) fn cancel_blame(label: String, ticket: u64) {
    {
        let mut all = CANCELLED_BLAMES.locked();
        // One that had ended before is never asked for again: the oldest are dropped.
        while all.len() >= 256 {
            all.pop_first();
        }
        all.insert((label, ticket));
    }
}
#[tauri::command]
pub async fn git_repository(path: PathBuf) -> R<gall_core::fs::gitrepository::Repository> {
    // Read-only: must not wait on the update/mutation gate, which long
    // network jobs hold for their whole duration.
    tauri::async_runtime::spawn_blocking(move || gall_core::fs::gitrepository::snapshot(&path))
        .await
        .map_err(e)?
        .map_err(e)
}
#[tauri::command]
pub async fn git_repository_action(
    app: AppHandle,
    path: PathBuf,
    request: gall_core::fs::gitrepository::Request,
    expected: String,
    progress_id: Option<String>,
) -> R<String> {
    let (operation, phase) = repository_action_meta(&request);
    tauri::async_runtime::spawn_blocking(move || {
        let _gate = mutation_guard();
        run_with_git_progress(
            &app,
            progress_id,
            operation,
            phase,
            gall_core::fs::gitprogress::Pipeline::Single,
            false,
            || gall_core::fs::gitrepository::execute(&path, request, &expected),
        )
    })
    .await
    .map_err(e)?
    .map_err(e)
}
#[tauri::command]
pub async fn git_patch_selection(
    path: PathBuf,
    file: String,
    staged: bool,
) -> R<gall_core::fs::gitworktree::SelectionPatch> {
    tauri::async_runtime::spawn_blocking(move || {
        gall_core::fs::gitworktree::selection_patch(&path, &file, staged)
    })
    .await
    .map_err(e)?
    .map_err(e)
}
#[tauri::command]
pub async fn git_apply_selection(
    app: AppHandle,
    path: PathBuf,
    file: String,
    staged: bool,
    selected: Vec<usize>,
    expected: String,
    progress_id: Option<String>,
) -> R<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let _gate = mutation_guard();
        run_with_git_progress(
            &app,
            progress_id,
            "index",
            if staged {
                "Unstaging changes"
            } else {
                "Staging changes"
            },
            gall_core::fs::gitprogress::Pipeline::Single,
            false,
            || {
                gall_core::fs::gitworktree::apply_selection(
                    &path, &file, staged, &selected, &expected,
                )
            },
        )
    })
    .await
    .map_err(e)?
    .map_err(e)
}
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn git_worktree_transfer(
    app: AppHandle,
    path: PathBuf,
    target: PathBuf,
    file: String,
    staged: bool,
    selected: Option<Vec<usize>>,
    expected: Option<String>,
    apply: bool,
    progress_id: Option<String>,
) -> R<gall_core::fs::gitworktree::Transfer> {
    tauri::async_runtime::spawn_blocking(move || {
        let _gate = apply.then(mutation_guard);
        run_with_git_progress(
            &app,
            progress_id,
            "transfer",
            "Transferring changes",
            gall_core::fs::gitprogress::Pipeline::Single,
            false,
            || {
                gall_core::fs::gitworktree::transfer(
                    &path,
                    &target,
                    &file,
                    staged,
                    selected.as_deref(),
                    expected.as_deref(),
                    apply,
                )
            },
        )
    })
    .await
    .map_err(e)?
    .map_err(e)
}
/// Files and age of every stash.
#[tauri::command]
pub async fn git_stash_list(path: PathBuf) -> R<Vec<gall_core::fs::gitstash::StashInfo>> {
    tauri::async_runtime::spawn_blocking(move || gall_core::fs::gitstash::list(&path))
        .await
        .map_err(e)?
        .map_err(e)
}
/// The changes of a stash.
#[tauri::command]
pub async fn git_stash_preview(
    path: PathBuf,
    id: String,
) -> R<gall_core::fs::gitstash::StashPreview> {
    tauri::async_runtime::spawn_blocking(move || gall_core::fs::gitstash::preview(&path, &id))
        .await
        .map_err(e)?
        .map_err(e)
}
/// Stashes chosen lines of a file.
#[tauri::command]
pub async fn git_stash_selection(
    app: AppHandle,
    path: PathBuf,
    file: String,
    selected: Vec<usize>,
    message: String,
    expected: String,
    progress_id: Option<String>,
) -> R<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let _gate = mutation_guard();
        run_with_git_progress(
            &app,
            progress_id,
            "stash",
            "Saving stash",
            gall_core::fs::gitprogress::Pipeline::Single,
            false,
            || {
                gall_core::fs::gitworktree::stash_selection(
                    &path, &file, &selected, &message, &expected,
                )
            },
        )
    })
    .await
    .map_err(e)?
    .map_err(e)
}
#[tauri::command]
pub async fn git_discard_selection(
    app: AppHandle,
    path: PathBuf,
    file: String,
    selected: Vec<usize>,
    expected: String,
    progress_id: Option<String>,
) -> R<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let _gate = mutation_guard();
        run_with_git_progress(
            &app,
            progress_id,
            "index",
            "Discarding changes",
            gall_core::fs::gitprogress::Pipeline::Single,
            false,
            || gall_core::fs::gitworktree::discard_selection(&path, &file, &selected, &expected),
        )
    })
    .await
    .map_err(e)?
    .map_err(e)
}

pub(crate) type NetworkJobs = std::sync::Mutex<std::collections::HashMap<String, Arc<AtomicBool>>>;
pub(crate) static GIT_NETWORK_JOBS: std::sync::LazyLock<NetworkJobs> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

/// Is a Git network or advanced job running? An update must not replace the
/// application under it (`updates::update_ready`).
pub fn git_jobs_active() -> bool {
    !GIT_NETWORK_JOBS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .is_empty()
}

/// Registers a cancellable job and unregisters it on drop. The job's worker owns the
/// guard, so the entry lasts exactly as long as the work, also when the command future
/// is dropped mid-await.
pub(crate) struct JobGuard {
    pub(crate) id: String,
}

impl JobGuard {
    pub(crate) fn register(id: &str, busy: &str) -> Result<(Self, Arc<AtomicBool>), String> {
        let cancel = Arc::new(AtomicBool::new(false));
        let mut jobs = GIT_NETWORK_JOBS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if jobs.contains_key(id) {
            return Err(busy.into());
        }
        jobs.insert(id.to_owned(), cancel.clone());
        Ok((Self { id: id.to_owned() }, cancel))
    }
}

impl JobGuard {
    /// Called by the worker before it starts. These jobs run for minutes (a slow remote),
    /// so they do not hold the mutation gate, which would make every rename, delete, undo
    /// and copy wait for them. The update installer holds the gate while it checks for
    /// registered jobs: passing it once here means that either the installer saw this job
    /// and refused, or it is replacing the application and the job never starts.
    pub(crate) fn started(&self) {
        drop(mutation_guard());
    }
}

impl Drop for JobGuard {
    fn drop(&mut self) {
        GIT_NETWORK_JOBS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.id);
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn git_network(
    app: AppHandle,
    path: PathBuf,
    id: String,
    remote: String,
    action: gall_core::fs::gitnetwork::NetworkAction,
    expected: String,
    lease: Option<String>,
    branch_name: Option<String>,
) -> R<String> {
    let (registration, cancel) = JobGuard::register(&id, "Remote operation ID is already active")?;
    let job = id.clone();
    let (operation, phase, pipeline) = match action {
        gall_core::fs::gitnetwork::NetworkAction::Fetch => (
            "fetch",
            "Fetching from remote",
            gall_core::fs::gitprogress::Pipeline::Fetch,
        ),
        gall_core::fs::gitnetwork::NetworkAction::Pull
        | gall_core::fs::gitnetwork::NetworkAction::PullMerge
        | gall_core::fs::gitnetwork::NetworkAction::PullRebase => (
            "pull",
            "Pulling from remote",
            gall_core::fs::gitprogress::Pipeline::Pull,
        ),
        gall_core::fs::gitnetwork::NetworkAction::Push
        | gall_core::fs::gitnetwork::NetworkAction::ForcePush
        | gall_core::fs::gitnetwork::NetworkAction::PushTag
        | gall_core::fs::gitnetwork::NetworkAction::DeleteTag
        | gall_core::fs::gitnetwork::NetworkAction::DeleteBranch => (
            "push",
            "Pushing to remote",
            gall_core::fs::gitprogress::Pipeline::Push,
        ),
    };
    tauri::async_runtime::spawn_blocking(move || {
        let registration = registration;
        registration.started();
        run_with_git_progress(&app, Some(id), operation, phase, pipeline, true, || {
            gall_core::fs::gitnetwork::run(
                &path,
                &remote,
                action,
                &expected,
                lease.as_deref(),
                branch_name.as_deref(),
                &cancel,
                |text| {
                    let _ = app.emit(
                        "git-network-progress",
                        gall_core::fs::gitnetwork::Progress {
                            id: job.clone(),
                            text,
                        },
                    );
                },
            )
        })
    })
    .await
    .map_err(e)
    .and_then(|v| v.map_err(e))
}
// Reservations close the gap between requesting a remote tag lookup and registering
// its cancellation token. The client releases every successful reservation on cleanup.
pub(crate) type RemoteTagReservations =
    std::sync::Mutex<std::collections::HashMap<String, (JobGuard, Arc<AtomicBool>)>>;
pub(crate) static REMOTE_TAG_RESERVATIONS: std::sync::LazyLock<RemoteTagReservations> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

#[tauri::command]
pub fn git_remote_tags_register(id: String) -> R<()> {
    let mut reservations = REMOTE_TAG_RESERVATIONS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let job = JobGuard::register(&id, "Remote operation ID is already active")?;
    reservations.insert(id, job);
    Ok(())
}

#[tauri::command]
pub async fn git_remote_tags(
    app: AppHandle,
    path: PathBuf,
    remote: String,
    id: String,
) -> R<Vec<gall_core::fs::gitnetwork::RemoteTag>> {
    let (registration, cancel) = REMOTE_TAG_RESERVATIONS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&id)
        .ok_or_else(|| "Remote tag lookup was cancelled or not registered".to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        let registration = registration;
        registration.started();
        run_with_git_progress(
            &app,
            Some(id),
            "remoteTags",
            "Listing remote tags",
            gall_core::fs::gitprogress::Pipeline::Single,
            true,
            || gall_core::fs::gitnetwork::remote_tags(&path, &remote, &cancel),
        )
    })
    .await
    .map_err(e)?
    .map_err(e)
}

#[tauri::command]
pub fn git_remote_tags_release(id: String) {
    let reservation = REMOTE_TAG_RESERVATIONS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&id);
    if reservation.is_none() {
        git_network_cancel(id);
    }
}

#[tauri::command]
pub fn git_network_cancel(id: String) {
    if let Some(cancel) = GIT_NETWORK_JOBS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&id)
    {
        cancel.store(true, Ordering::Relaxed);
    }
}

/// Background fetch of the Git workspace: looks for new commits on the remotes and downloads
/// them without moving any reference (`gitautofetch`). Cancel with `git_network_cancel(id)`.
#[tauri::command]
pub async fn git_auto_fetch(
    path: PathBuf,
    id: String,
    force: bool,
) -> R<gall_core::fs::gitautofetch::Incoming> {
    let (registration, cancel) = JobGuard::register(&id, "Remote operation ID is already active")?;
    tauri::async_runtime::spawn_blocking(move || {
        let registration = registration;
        registration.started();
        gall_core::fs::gitautofetch::fetch(&path, force, &cancel)
    })
    .await
    .map_err(e)?
    .map_err(e)
}

/// Moves the remote-tracking references downloaded by `git_auto_fetch`, all or none.
#[tauri::command]
pub async fn git_auto_fetch_apply(
    path: PathBuf,
    updates: Vec<gall_core::fs::gitautofetch::RefUpdate>,
) -> R<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let _gate = mutation_guard();
        gall_core::fs::gitautofetch::apply(&path, &updates)
    })
    .await
    .map_err(e)?
    .map_err(e)
}

#[tauri::command]
pub async fn git_advanced(
    path: PathBuf,
    commit: Option<String>,
) -> R<gall_core::fs::gitadvanced::AdvancedSnapshot> {
    tauri::async_runtime::spawn_blocking(move || {
        gall_core::fs::gitadvanced::snapshot(&path, commit.as_deref())
    })
    .await
    .map_err(e)?
    .map_err(e)
}
/// The worktrees of a repository, the most recently used first. Reads files only.
#[tauri::command]
pub async fn git_worktree_places(path: PathBuf) -> R<Vec<gall_core::fs::gitworktrees::Place>> {
    tauri::async_runtime::spawn_blocking(move || gall_core::fs::gitworktrees::places(&path))
        .await
        .map_err(e)?
        .map_err(e)
}
/// The state of one worktree: asked for rows on screen.
#[tauri::command]
pub async fn git_worktree_state(path: PathBuf) -> R<gall_core::fs::gitworktrees::State> {
    tauri::async_runtime::spawn_blocking(move || gall_core::fs::gitworktrees::state(&path))
        .await
        .map_err(e)?
        .map_err(e)
}
/// What one repository of the Submodules tab is at: asked for rows on screen.
#[tauri::command]
pub async fn git_repository_checkout(path: PathBuf) -> R<gall_core::fs::gitworktrees::Checkout> {
    tauri::async_runtime::spawn_blocking(move || gall_core::fs::gitworktrees::checkout(&path))
        .await
        .map_err(e)?
        .map_err(e)
}
/// Worktrees that look finished. Removes nothing.
#[tauri::command]
pub async fn git_worktree_cleanup(path: PathBuf) -> R<Vec<gall_core::fs::gitworktrees::Candidate>> {
    tauri::async_runtime::spawn_blocking(move || gall_core::fs::gitworktrees::cleanup(&path))
        .await
        .map_err(e)?
        .map_err(e)
}
/// Where a new worktree would go: the live preview of a location template.
#[tauri::command]
pub async fn git_custom_run(
    app: AppHandle,
    path: PathBuf,
    id: String,
    argv: Vec<String>,
) -> R<gall_core::fs::gitcustom::Outcome> {
    tauri::async_runtime::spawn_blocking(move || {
        let _gate = mutation_guard();
        run_with_git_progress(
            &app,
            Some(id.clone()),
            "custom",
            "Running command",
            gall_core::fs::gitprogress::Pipeline::Single,
            true,
            || gall_core::fs::gitcustom::run(&path, &id, &argv),
        )
    })
    .await
    .map_err(e)?
    .map_err(e)
}
#[tauri::command]
pub fn git_custom_cancel(id: String) -> bool {
    gall_core::fs::gitcustom::cancel(&id)
}
/// What a pull request of `branch` (the current branch when None) would be (WN-50). Starts only Git.
#[tauri::command]
pub async fn git_pr_draft(path: PathBuf, branch: Option<String>) -> R<gall_core::fs::gitpr::Draft> {
    tauri::async_runtime::spawn_blocking(move || {
        gall_core::fs::gitpr::draft_for(&path, branch.as_deref())
    })
    .await
    .map_err(e)?
    .map_err(e)
}
/// The pull requests of the repository that match `filter`, through `gh` or `glab`.
#[tauri::command]
pub async fn git_pr_requests(
    path: PathBuf,
    filter: gall_core::fs::gitpr::Filter,
    fresh: bool,
) -> R<Vec<gall_core::fs::gitpr::Summary>> {
    tauri::async_runtime::spawn_blocking(move || {
        gall_core::fs::gitpr::requests(&path, filter, fresh)
    })
    .await
    .map_err(e)?
    .map_err(e)
}
/// One pull request with its description, checks and conversation.
#[tauri::command]
pub async fn git_pr_detail(path: PathBuf, number: u64) -> R<gall_core::fs::gitpr::Detail> {
    tauri::async_runtime::spawn_blocking(move || gall_core::fs::gitpr::detail(&path, number))
        .await
        .map_err(e)?
        .map_err(e)
}
/// Merges, closes, reviews or comments on a pull request; `git_custom_cancel` with `id` stops it.
#[tauri::command]
pub async fn git_pr_action(
    app: AppHandle,
    path: PathBuf,
    id: String,
    number: u64,
    action: gall_core::fs::gitpr::Action,
) -> R<String> {
    tauri::async_runtime::spawn_blocking(move || {
        run_with_git_progress(
            &app,
            Some(id.clone()),
            "custom",
            "Updating pull request",
            gall_core::fs::gitprogress::Pipeline::Single,
            true,
            || gall_core::fs::gitpr::act(&path, &id, number, &action),
        )
    })
    .await
    .map_err(e)?
    .map_err(e)
}
/// Fetches a pull request's head into a hidden reference, for reading its changes in Gall.
#[tauri::command]
pub async fn git_pr_fetch(
    path: PathBuf,
    number: u64,
    base: String,
) -> R<gall_core::fs::gitpr::Fetched> {
    tauri::async_runtime::spawn_blocking(move || gall_core::fs::gitpr::fetch(&path, number, &base))
        .await
        .map_err(e)?
        .map_err(e)
}
/// Creates a pull request and returns its web address; `git_custom_cancel` with `id` stops it.
#[tauri::command]
pub async fn git_pr_create(
    app: AppHandle,
    path: PathBuf,
    id: String,
    request: gall_core::fs::gitpr::NewRequest,
) -> R<String> {
    tauri::async_runtime::spawn_blocking(move || {
        run_with_git_progress(
            &app,
            Some(id.clone()),
            "custom",
            "Creating pull request",
            gall_core::fs::gitprogress::Pipeline::Single,
            true,
            || gall_core::fs::gitpr::create(&path, &id, &request),
        )
    })
    .await
    .map_err(e)?
    .map_err(e)
}
#[tauri::command]
pub async fn git_worktree_location(
    path: PathBuf,
    template: String,
    templates: std::collections::BTreeMap<String, String>,
    branch: String,
) -> R<gall_core::fs::gitadvanced::WorktreeLocation> {
    tauri::async_runtime::spawn_blocking(move || {
        gall_core::fs::gitadvanced::worktree_location(&path, &template, &templates, &branch)
    })
    .await
    .map_err(e)?
    .map_err(e)
}
#[tauri::command]
pub async fn git_submodule_tree(path: PathBuf) -> R<gall_core::fs::gitadvanced::SubmoduleTree> {
    tauri::async_runtime::spawn_blocking(move || gall_core::fs::gitadvanced::submodule_tree(&path))
        .await
        .map_err(e)?
        .map_err(e)
}
#[tauri::command]
pub async fn git_advanced_action(
    app: AppHandle,
    path: PathBuf,
    id: String,
    request: gall_core::fs::gitadvanced::Request,
    expected: String,
) -> R<String> {
    let (registration, cancel) = JobGuard::register(&id, "Git operation ID is already active")?;
    let job = id.clone();
    let (operation, phase, pipeline) = advanced_action_meta(&request);
    tauri::async_runtime::spawn_blocking(move || {
        let registration = registration;
        registration.started();
        run_with_git_progress(&app, Some(id), operation, phase, pipeline, true, || {
            gall_core::fs::gitadvanced::execute(&path, request, &expected, &cancel, |text| {
                let _ = app.emit(
                    "git-advanced-progress",
                    gall_core::fs::gitnetwork::Progress {
                        id: job.clone(),
                        text,
                    },
                );
            })
        })
    })
    .await
    .map_err(e)
    .and_then(|v| v.map_err(e))
}
#[tauri::command]
pub fn git_advanced_cancel(id: String) {
    git_network_cancel(id);
}
/// The maintenance state of a repository: Git version, objects, locks, logs. `refresh` looks
/// for the Git program again, so an update installed in a new folder is used without a restart.
#[tauri::command]
pub async fn git_maintenance(
    path: PathBuf,
    refresh: Option<bool>,
) -> R<gall_core::fs::gitmaintenance::Overview> {
    tauri::async_runtime::spawn_blocking(move || {
        if refresh == Some(true) {
            gall_core::fs::gitmaintenance::forget_git_program();
        }
        gall_core::fs::gitmaintenance::overview(&path)
    })
    .await
    .map_err(e)?
    .map_err(e)
}
/// The hooks of a repository and the name its choice has in the settings (`gitHooks`).
#[tauri::command]
pub async fn git_hooks(path: PathBuf) -> R<gall_core::fs::githooks::Hooks> {
    tauri::async_runtime::spawn_blocking(move || gall_core::fs::githooks::list(&path))
        .await
        .map_err(e)?
        .map_err(e)
}
/// The newest released Git; asks the network at most every few hours unless `force`.
#[tauri::command]
pub async fn git_latest_version(
    path: PathBuf,
    force: bool,
) -> R<gall_core::fs::gitmaintenance::Latest> {
    tauri::async_runtime::spawn_blocking(move || {
        let cancel = std::sync::atomic::AtomicBool::new(false);
        gall_core::fs::gitmaintenance::latest(&path, force, &cancel)
    })
    .await
    .map_err(e)?
    .map_err(e)
}
/// Opens a terminal that updates the installed Git; returns the command it runs.
#[tauri::command]
pub async fn git_update(state: State<'_, AppState>, path: PathBuf) -> R<String> {
    let terminal = state.settings.read_locked().terminal.clone();
    tauri::async_runtime::spawn_blocking(move || {
        gall_core::fs::gitmaintenance::run_update(&path, &terminal)
    })
    .await
    .map_err(e)?
    .map_err(e)
}
#[tauri::command]
pub async fn git_rebase_plan(
    path: PathBuf,
    base: String,
) -> R<gall_core::fs::gitrewrite::RewritePlan> {
    tauri::async_runtime::spawn_blocking(move || gall_core::fs::gitrewrite::plan(&path, &base))
        .await
        .map_err(e)?
        .map_err(e)
}
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn git_rebase_conflicts(
    app: AppHandle,
    path: PathBuf,
    entries: Vec<gall_core::fs::gitrewrite::RewriteEntry>,
    base: String,
    window: tauri::WebviewWindow,
    ticket: u64,
    progress_id: Option<String>,
) -> R<Vec<gall_core::fs::gitrewrite::ConflictPrediction>> {
    // A newer check of the window stops this one.
    let label = format!("rebase:{}", window.label());
    git_search_latest(&label, ticket);
    tauri::async_runtime::spawn_blocking(move || {
        run_with_git_progress(
            &app,
            progress_id,
            "rebaseConflicts",
            "Checking rebase conflicts",
            gall_core::fs::gitprogress::Pipeline::Single,
            true,
            || {
                gall_core::fs::gitrewrite::predict_conflicts(&path, &base, &entries, &|| {
                    git_search_latest(&label, 0) != ticket
                })
            },
        )
    })
    .await
    .map_err(e)?
    .map_err(e)
}
/// Stops the conflict check of the window up to `ticket`.
#[tauri::command]
pub fn git_rebase_conflicts_cancel(window: tauri::WebviewWindow, ticket: u64) {
    git_search_latest(&format!("rebase:{}", window.label()), ticket + 1);
}
/// The messages of commits, asked for when an editor needs them.
#[tauri::command]
pub async fn git_commit_messages(
    path: PathBuf,
    ids: Vec<String>,
) -> R<Vec<gall_core::fs::gitrewrite::CommitMessage>> {
    tauri::async_runtime::spawn_blocking(move || gall_core::fs::gitrewrite::messages(&path, &ids))
        .await
        .map_err(e)?
        .map_err(e)
}
#[tauri::command]
pub async fn git_rebase_execute(
    app: AppHandle,
    path: PathBuf,
    entries: Vec<gall_core::fs::gitrewrite::RewriteEntry>,
    base: String,
    expected: String,
    progress_id: Option<String>,
) -> R<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let _gate = mutation_guard();
        let executable =
            std::env::current_exe().map_err(|e| gall_core::CoreError::Other(e.to_string()))?;
        run_with_git_progress(
            &app,
            progress_id,
            "rebase",
            "Rebasing",
            gall_core::fs::gitprogress::Pipeline::Single,
            false,
            || gall_core::fs::gitrewrite::execute(&path, entries, &base, &expected, &executable),
        )
    })
    .await
    .map_err(e)?
    .map_err(e)
}
#[tauri::command]
pub async fn git_reword(
    app: AppHandle,
    path: PathBuf,
    target: String,
    message: String,
    expected: String,
    progress_id: Option<String>,
) -> R<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let _gate = mutation_guard();
        let executable =
            std::env::current_exe().map_err(|e| gall_core::CoreError::Other(e.to_string()))?;
        run_with_git_progress(
            &app,
            progress_id,
            "reword",
            "Rewording commit",
            gall_core::fs::gitprogress::Pipeline::Single,
            false,
            || gall_core::fs::gitrewrite::reword(&path, &target, &message, &expected, &executable),
        )
    })
    .await
    .map_err(e)?
    .map_err(e)
}

#[tauri::command]
pub async fn git_amend_staged(
    app: AppHandle,
    path: PathBuf,
    target: String,
    expected: String,
    progress_id: Option<String>,
) -> R<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let _gate = mutation_guard();
        run_with_git_progress(
            &app,
            progress_id,
            "amend",
            "Amending commit",
            gall_core::fs::gitprogress::Pipeline::Single,
            false,
            || gall_core::fs::gitrewrite::amend_staged(&path, &target, &expected),
        )
    })
    .await
    .map_err(e)?
    .map_err(e)
}

#[tauri::command]
pub async fn git_commit_edit(
    app: AppHandle,
    path: PathBuf,
    target: String,
    action: gall_core::fs::gitrewrite::QuickAction,
    expected: String,
    progress_id: Option<String>,
) -> R<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let _gate = mutation_guard();
        let executable =
            std::env::current_exe().map_err(|e| gall_core::CoreError::Other(e.to_string()))?;
        run_with_git_progress(
            &app,
            progress_id,
            "rewrite",
            "Rewriting history",
            gall_core::fs::gitprogress::Pipeline::Single,
            false,
            || {
                gall_core::fs::gitrewrite::quick_edit(
                    &path,
                    &target,
                    action,
                    &expected,
                    &executable,
                )
            },
        )
    })
    .await
    .map_err(e)?
    .map_err(e)
}
