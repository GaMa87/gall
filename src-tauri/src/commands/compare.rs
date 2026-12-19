//! Commands: compare.

use super::*;

#[tauri::command]
pub async fn git_commits(path: PathBuf) -> R<Vec<gall_core::fs::diff::GitCommitInfo>> {
    tauri::async_runtime::spawn_blocking(move || gall_core::fs::diff::git_commits(&path))
        .await
        .map_err(e)?
        .map_err(e)
}

#[tauri::command]
pub async fn diff_compare(
    a: gall_core::fs::diff::DiffSource,
    b: gall_core::fs::diff::DiffSource,
    opts: gall_core::fs::diff::DiffOptions,
) -> R<gall_core::fs::diff::DiffResult> {
    tauri::async_runtime::spawn_blocking(move || gall_core::fs::diff::compare(&a, &b, opts))
        .await
        .map_err(e)?
        .map_err(e)
}

#[tauri::command]
pub async fn diff_page_open(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
    id: u64,
    a: gall_core::fs::diff::DiffSource,
    b: gall_core::fs::diff::DiffSource,
    opts: gall_core::fs::diff::DiffOptions,
) -> R<serde_json::Value> {
    use crate::state::CompareJob;
    let label = window.label().to_string();
    let state = app.state::<AppState>();
    let (reply, mut receiver) = tauri::async_runtime::channel(1);
    let (generation, start) = {
        let mut slots = state.compare_slots.locked();
        let generation = state
            .window_generation(&label)
            .ok_or("Comparison window closed")?;
        let start = slots.entry(label.clone()).or_default().submit(CompareJob {
            id,
            left: a,
            right: b,
            options: opts,
            reply,
        });
        (generation, start)
    };
    if start {
        tauri::async_runtime::spawn_blocking(move || {
            let state = app.state::<AppState>();
            loop {
                let next = {
                    let mut slots = state.compare_slots.locked();
                    if state.window_generation(&label) != Some(generation) {
                        return;
                    }
                    slots.get_mut(&label).and_then(|slot| slot.take())
                };
                let Some((job, cancel)) = next else { return };
                let result =
                    gall_core::fs::diff::compare_paged(&job.left, &job.right, job.options, &cancel)
                        .map_err(e);
                let mut slots = state.compare_slots.locked();
                if state.window_generation(&label) != Some(generation) {
                    return;
                }
                let Some(slot) = slots.get_mut(&label) else {
                    return;
                };
                if !slot.accepts(job.id, &cancel) {
                    continue;
                }
                let reply = result.map(|result| {
                    let summary = serde_json::json!({
                        "left": result.left,
                        "right": result.right,
                        "binary": result.binary,
                        "limit": result.limit,
                        "text": result.text.as_ref().map(|text| serde_json::json!({
                            "left": text.left, "right": text.right,
                            "added": text.diff().added, "removed": text.diff().removed,
                            "ratio": text.diff().ratio, "onlyCrlfDiffers": text.only_crlf_differs,
                        })),
                    });
                    slot.result = Some((job.id, result));
                    summary
                });
                let _ = job.reply.try_send(reply);
            }
        });
    }
    receiver
        .recv()
        .await
        .unwrap_or_else(|| Err("Comparison superseded".into()))
}

#[tauri::command]
pub fn diff_page_range(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    id: u64,
    kind: &str,
    start: usize,
    count: usize,
) -> R<serde_json::Value> {
    use gall_core::compare::CompareSide;
    let slots = state.compare_slots.locked();
    let (_, result) = slots
        .get(window.label())
        .and_then(|slot| slot.result.as_ref())
        .filter(|(cached_id, _)| *cached_id == id)
        .ok_or("Comparison superseded")?;
    let text = result.text.as_ref().ok_or("Text comparison unavailable")?;
    if kind == "small" {
        if !text.is_detailed() {
            return Ok(serde_json::Value::Null);
        }
        let encoded = serde_json::to_vec(text.diff()).map_err(e)?;
        if encoded.len() > gall_core::compare::MAX_PAGE_BYTES - 512 {
            return Ok(serde_json::Value::Null);
        }
        return serde_json::from_slice(&encoded).map_err(e);
    }
    match kind {
        "left" => serde_json::to_value(text.line_page(CompareSide::Left, start, count).map_err(e)?),
        "right" => serde_json::to_value(
            text.line_page(CompareSide::Right, start, count)
                .map_err(e)?,
        ),
        "hunks" => serde_json::to_value(text.hunk_page(start, count).map_err(e)?),
        _ => return Err("Invalid comparison range".into()),
    }
    .map_err(e)
}

#[tauri::command]
pub fn diff_page_close(window: tauri::WebviewWindow, state: State<'_, AppState>, through: u64) {
    let mut slots = state.compare_slots.locked();
    if state.window_generation(window.label()).is_some() {
        slots
            .entry(window.label().into())
            .or_default()
            .close(through);
    }
}

/// Syntax colours for the lines of one compare side (None: unknown language).
#[tauri::command]
pub async fn diff_highlight(
    name: String,
    lines: Vec<String>,
) -> R<Option<gall_core::fs::syntax::Highlight>> {
    tauri::async_runtime::spawn_blocking(move || gall_core::fs::syntax::highlight(&name, &lines))
        .await
        .map_err(e)
}

/// What changed on each line of a unified patch when its changed lines are compared by
/// tokens: null (no change, or changed as a whole), an empty list (layout only) or the
/// changed ranges. `name` is the file the patch belongs to, for its language.
#[tauri::command]
pub async fn diff_patch_marks(
    name: String,
    patch: String,
) -> R<Vec<Option<gall_core::fs::diff::Spans>>> {
    tauri::async_runtime::spawn_blocking(move || {
        gall_core::fs::structural::patch_marks(&name, &patch)
    })
    .await
    .map_err(e)
}

/// The patch of `a` → `b` in the chosen format (unified when none is given).
#[tauri::command]
pub async fn diff_patch(
    a: gall_core::fs::diff::DiffSource,
    b: gall_core::fs::diff::DiffSource,
    format: Option<gall_core::fs::patch::Format>,
) -> R<String> {
    let format = format.unwrap_or(gall_core::fs::patch::Format::Unified);
    tauri::async_runtime::spawn_blocking(move || gall_core::fs::diff::export_patch(&a, &b, format))
        .await
        .map_err(e)?
        .map_err(e)
}

/// Writes the patch of `a` → `b` in the chosen format to `dest`.
#[tauri::command]
pub async fn diff_save_patch(
    a: gall_core::fs::diff::DiffSource,
    b: gall_core::fs::diff::DiffSource,
    dest: PathBuf,
    format: Option<gall_core::fs::patch::Format>,
) -> R<()> {
    let format = format.unwrap_or(gall_core::fs::patch::Format::Unified);
    tauri::async_runtime::spawn_blocking(move || -> R<()> {
        let _update_gate = mutation_guard();
        let patch = gall_core::fs::diff::export_patch(&a, &b, format).map_err(e)?;
        std::fs::write(&dest, patch).map_err(e)
    })
    .await
    .map_err(e)?
}

/// What `compare_sessions_load` returns: the saved tabs with what opening each would find.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareSessionsLoaded {
    #[serde(flatten)]
    pub(crate) restored: gall_core::storage::compare_session::Restored,
    /// A file of another version was found: it is left alone until the user saves again.
    pub(crate) foreign_version: bool,
}

/// Reads the saved comparison tabs and checks each of their files (nothing is read from them).
#[tauri::command]
pub fn compare_sessions_load(state: State<'_, AppState>) -> CompareSessionsLoaded {
    let (sessions, foreign_version) =
        gall_core::storage::compare_session::load(state.dirs.compare_sessions());
    CompareSessionsLoaded {
        restored: sessions.restore(),
        foreign_version,
    }
}

/// Saves the comparison tabs. Sides that hold unsaved text arrive as `source: null`.
/// Captures the current file revision for file sides whose revision is unset so a later
/// session can tell whether a file changed on disk since the tab was saved.
#[tauri::command]
pub fn compare_sessions_save(
    state: State<'_, AppState>,
    mut sessions: gall_core::storage::compare_session::CompareSessions,
) -> R<()> {
    for tab in &mut sessions.tabs {
        for side in [&mut tab.left, &mut tab.right] {
            if side.revision.is_none() {
                if let Some(gall_core::fs::diff::DiffSource::File { path }) = &side.source {
                    side.revision = gall_core::fs::ops::file_revision(path);
                }
            }
        }
    }
    gall_core::storage::compare_session::save(state.dirs.compare_sessions(), &sessions).map_err(e)
}

/// Relinks saved comparison tabs from an old folder prefix (`from`) to a new folder (`to`),
/// persists the updated sessions (unless a foreign-version file is present), and returns the
/// refreshed check results.
#[tauri::command]
pub fn compare_sessions_relink(
    state: State<'_, AppState>,
    from: PathBuf,
    to: PathBuf,
    sessions: Option<gall_core::storage::compare_session::CompareSessions>,
) -> R<CompareSessionsLoaded> {
    let (disk, foreign_version) =
        gall_core::storage::compare_session::load(state.dirs.compare_sessions());
    if foreign_version {
        return Err(
            "Saved comparison tabs are from a newer version of Gall and were not modified.".into(),
        );
    }
    let mut target = sessions.unwrap_or(disk);
    let changed = target.relink(&from, &to);
    if changed > 0 {
        gall_core::storage::compare_session::save(state.dirs.compare_sessions(), &target)
            .map_err(e)?;
    }
    Ok(CompareSessionsLoaded {
        restored: target.restore(),
        foreign_version: false,
    })
}

pub(crate) static REPORT_CANCEL: AtomicBool = AtomicBool::new(false);

/// Ends the export started by `compare_report_html` (it writes nothing then).
#[tauri::command]
pub fn compare_report_cancel() {
    REPORT_CANCEL.store(true, Ordering::SeqCst);
}

/// The two formats of a report export.
#[derive(Clone, Copy)]
pub(crate) enum ReportFormat {
    Html,
    Pdf,
}

pub(crate) type ReportPairs = Vec<(
    gall_core::fs::diff::DiffSource,
    gall_core::fs::diff::DiffSource,
)>;

/// Writes a standalone report of the pairs to `dest` in the chosen format, off the UI thread.
pub(crate) async fn export_report(
    format: ReportFormat,
    dest: PathBuf,
    title: String,
    pairs: ReportPairs,
    options: Option<gall_core::fs::diff::DiffOptions>,
) -> R<()> {
    // One export at a time: the cancel flag belongs to it.
    static RUNNING: AtomicBool = AtomicBool::new(false);
    if RUNNING.swap(true, Ordering::SeqCst) {
        return Err("Another report is being exported. Wait for it or cancel it first.".into());
    }
    REPORT_CANCEL.store(false, Ordering::SeqCst);
    let done = tauri::async_runtime::spawn_blocking(move || {
        let _update_gate = mutation_guard();
        // The window compares with line endings ignored unless told otherwise.
        let options = options.unwrap_or(gall_core::fs::diff::DiffOptions {
            ignore_eol: true,
            ..Default::default()
        });
        match format {
            ReportFormat::Html => gall_core::fs::compare_report::export_html(
                &dest,
                &title,
                &pairs,
                &options,
                &REPORT_CANCEL,
            ),
            ReportFormat::Pdf => gall_core::fs::compare_pdf::export_pdf(
                &dest,
                &title,
                &pairs,
                &options,
                &REPORT_CANCEL,
            ),
        }
    })
    .await;
    RUNNING.store(false, Ordering::SeqCst);
    done.map_err(e)?.map_err(e)
}

/// Writes a standalone HTML report of the pairs to `dest`, off the UI thread.
#[tauri::command]
pub async fn compare_report_html(
    dest: PathBuf,
    title: String,
    pairs: ReportPairs,
    options: Option<gall_core::fs::diff::DiffOptions>,
) -> R<()> {
    export_report(ReportFormat::Html, dest, title, pairs, options).await
}

/// Writes a standalone PDF report of the pairs to `dest` (Latin-1 text in built-in fonts, see `compare_pdf`).
#[tauri::command]
pub async fn compare_report_pdf(
    dest: PathBuf,
    title: String,
    pairs: ReportPairs,
    options: Option<gall_core::fs::diff::DiffOptions>,
) -> R<()> {
    export_report(ReportFormat::Pdf, dest, title, pairs, options).await
}

/// The number of the latest syntax-tree comparison; a newer request or a cancel makes an older one stop.
pub(crate) static SEMANTIC_GENERATION: AtomicU64 = AtomicU64::new(0);
/// The same for the outline: it has its own counter, so that reading an outline never cancels a comparison.
pub(crate) static OUTLINE_GENERATION: AtomicU64 = AtomicU64::new(0);

/// Compares two sources of one file by their syntax trees (`name` gives the language). When `left_path` or
/// `right_path` is provided, that side is read verbatim from disk so bytes like CR inside string literals are
/// preserved instead of lost in display-line joining. Runs off the UI thread and stops when a newer request or
/// `semantic_compare_cancel` comes.
#[tauri::command]
pub async fn semantic_compare(
    name: String,
    left: Option<String>,
    right: Option<String>,
    left_path: Option<String>,
    right_path: Option<String>,
) -> R<gall_core::semantic_compare::Verdict> {
    let mine = SEMANTIC_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let left_input = match left_path {
        Some(p) if !p.is_empty() => {
            gall_core::semantic_compare::SourceInput::File(PathBuf::from(p))
        }
        _ => gall_core::semantic_compare::SourceInput::Text(left.unwrap_or_default()),
    };
    let right_input = match right_path {
        Some(p) if !p.is_empty() => {
            gall_core::semantic_compare::SourceInput::File(PathBuf::from(p))
        }
        _ => gall_core::semantic_compare::SourceInput::Text(right.unwrap_or_default()),
    };
    tauri::async_runtime::spawn_blocking(move || {
        gall_core::semantic_compare::compare_sources(
            left_input,
            right_input,
            gall_core::semantic_compare::language_of(&name),
            &|| SEMANTIC_GENERATION.load(Ordering::SeqCst) != mine,
        )
    })
    .await
    .map_err(e)
}

/// Requests of the local explanation that were cancelled, by the id the window gave them. An id is cancelled for good,
/// so the order of a cancel and its request does not matter; the request removes its id when it ends.
pub(crate) static AI_CANCELLED: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashSet<u64>>,
> = std::sync::LazyLock::new(Default::default);
pub(crate) static AI_CACHE: std::sync::OnceLock<gall_core::compare_ai::Cache> =
    std::sync::OnceLock::new();

/// Asks the local model the user has configured (`compare-ai.json`, off by default) to explain the changes between
/// two texts. Only called when the user asks for it: nothing is started otherwise, and without opt-in the answer is
/// `disabled`. Runs off the UI thread; `compare_ai_cancel` with the same `request_id` kills the program and its
/// children.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn compare_ai_explain(
    state: State<'_, AppState>,
    request_id: u64,
    left_label: String,
    right_label: String,
    left: String,
    right: String,
    options: Option<gall_core::fs::diff::DiffOptions>,
    scope: Option<gall_core::compare_ai::ExplainScope>,
) -> R<gall_core::compare_ai::Outcome> {
    let config = gall_core::compare_ai::load_config(&state.dirs.compare_ai());
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        // The texts of both sides must fit a request before they are compared at all.
        if left.len() > gall_core::compare_ai::MAX_REQUEST_CHARS * 4
            || right.len() > gall_core::compare_ai::MAX_REQUEST_CHARS * 4
        {
            return gall_core::compare_ai::Outcome::TooLarge;
        }
        let all_hunks = gall_core::compare_ai::hunks_of_with_options(
            &left,
            &right,
            &left_label,
            &right_label,
            options.unwrap_or_default(),
        );
        let hunks = match scope {
            Some(ref s) => gall_core::compare_ai::scope_hunks(&all_hunks, s),
            None => all_hunks,
        };
        gall_core::compare_ai::explain(
            &config,
            AI_CACHE.get_or_init(Default::default),
            &left_label,
            &right_label,
            &hunks,
            &|| AI_CANCELLED.locked().contains(&request_id),
        )
    })
    .await
    .map_err(e);
    {
        let mut set = AI_CANCELLED.locked();
        set.remove(&request_id);
    }
    outcome
}

/// The settings of the local explanation model (`compare-ai.json`), as the file holds them.
#[tauri::command]
pub fn compare_ai_config_get(state: State<'_, AppState>) -> gall_core::compare_ai::Config {
    gall_core::compare_ai::load_config(&state.dirs.compare_ai())
}

/// Saves the settings of the local explanation model. The program must be an absolute path (or empty while the model
/// is off) and the deadline between 1 second and 10 minutes; nothing is run here.
#[tauri::command]
pub fn compare_ai_config_save(
    state: State<'_, AppState>,
    config: gall_core::compare_ai::Config,
) -> R<()> {
    if !config.program.as_os_str().is_empty() && !config.program.is_absolute() {
        return Err("The program must be an absolute path (no search of PATH, no shell).".into());
    }
    if config.enabled && config.program.as_os_str().is_empty() {
        return Err("Choose the program before turning the model on.".into());
    }
    if !(1..=600).contains(&config.deadline_secs) {
        return Err("The deadline is from 1 second to 600 seconds.".into());
    }
    gall_core::storage::JsonStore::new(state.dirs.compare_ai())
        .save(&config)
        .map_err(e)
}

/// The revision of a conflict's text: a proposal is asked for and accepted only against this exact text.
#[tauri::command]
pub fn merge_ai_revision(conflict: gall_core::compare_ai::ConflictInput) -> String {
    gall_core::compare_ai::conflict_revision(&conflict)
}

/// Asks the local model (opt-in, see `compare_ai_explain`) for lines that replace one merge conflict. Nothing is
/// applied here: the answer is a proposal to preview, and accepting it, saving and staging stay the user's separate
/// actions. `seen_revision` is the revision the user is looking at; another one is `stale` and starts nothing.
#[tauri::command]
pub async fn merge_ai_propose(
    state: State<'_, AppState>,
    request_id: u64,
    conflict: gall_core::compare_ai::ConflictInput,
    seen_revision: String,
    syntax: Option<gall_core::compare_ai::SyntaxCheck>,
) -> R<gall_core::compare_ai::MergeOutcome> {
    let config = gall_core::compare_ai::load_config(&state.dirs.compare_ai());
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        gall_core::compare_ai::propose_merge(
            &config,
            AI_CACHE.get_or_init(Default::default),
            &conflict,
            &seen_revision,
            syntax.as_ref(),
            &|| AI_CANCELLED.locked().contains(&request_id),
        )
    })
    .await
    .map_err(e);
    {
        let mut set = AI_CANCELLED.locked();
        set.remove(&request_id);
    }
    outcome
}

/// Ends the explanation with this id.
#[tauri::command]
pub fn compare_ai_cancel(request_id: u64) {
    {
        let mut set = AI_CANCELLED.locked();
        set.insert(request_id);
    }
}

/// The structural outline (modules, classes, structs, functions) of one source; `name` gives the language. The
/// answer is the nodes, or a verdict of `unknown` (unsupported language, parse error, too large) or `cancelled`.
#[tauri::command]
pub async fn semantic_outline(
    name: String,
    text: String,
    right: Option<bool>,
) -> R<Result<gall_core::semantic_compare::Outline, gall_core::semantic_compare::Verdict>> {
    let mine = OUTLINE_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    tauri::async_runtime::spawn_blocking(move || {
        gall_core::semantic_compare::outline_cut_of(
            &text,
            gall_core::semantic_compare::language_of(&name),
            if right.unwrap_or(false) {
                gall_core::semantic_compare::Side::Right
            } else {
                gall_core::semantic_compare::Side::Left
            },
            &|| OUTLINE_GENERATION.load(Ordering::SeqCst) != mine,
        )
    })
    .await
    .map_err(e)
}

/// Whether a file is generated (lockfile, build output folder, generated header, minified bundle, `.gitattributes`,
/// or a user-configured extra pattern), with the reason. Presentation only: it never changes what is staged,
/// exported, merged or synchronized.
#[tauri::command]
pub fn generated_classify(
    state: State<'_, AppState>,
    path: String,
    text: String,
) -> Option<gall_core::generated_compare::Generated> {
    let extra = state.settings.read_locked().generated_patterns.clone();
    gall_core::generated_compare::classify_in_repo_with_patterns(&path, &text, &extra)
}

/// Stops the running syntax-tree comparison.
#[tauri::command]
pub fn semantic_compare_cancel() {
    SEMANTIC_GENERATION.fetch_add(1, Ordering::SeqCst);
}

/// One file of a patch preview: where it would be written and what would change there.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchPreviewFile {
    pub(crate) path: String,
    pub(crate) name: String,
    pub(crate) hunks: usize,
    /// For each hunk, how many lines it was found away from the line the patch states.
    pub(crate) offsets: Vec<isize>,
}

/// What importing a patch would do. Nothing is written. A non-empty `problems` means that nothing can be applied.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchPreview {
    pub(crate) files: Vec<PatchPreviewFile>,
    pub(crate) problems: Vec<String>,
    /// A fingerprint of what the patch would write (the files and their new text): `patch_apply` refuses to write when
    /// the plan it makes now is another one, so the user applies what was checked.
    pub(crate) fingerprint: String,
}

pub(crate) fn plan_fingerprint(plan: &gall_core::fs::patch::Plan) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for file in &plan.files {
        (&file.path, &file.new_text, file.hunks, &file.offsets).hash(&mut h);
    }
    format!("{:016x}", h.finish())
}

pub(crate) const MAX_PATCH_TEXT: usize = 32 * 1024 * 1024;

pub(crate) fn patch_plan(
    root: &std::path::Path,
    text: &str,
    format: gall_core::fs::patch::Format,
    strip: Option<usize>,
    target: Option<&str>,
) -> R<Result<gall_core::fs::patch::Plan, Vec<String>>> {
    if text.len() > MAX_PATCH_TEXT {
        return Err(format!(
            "The patch is larger than {} MiB",
            MAX_PATCH_TEXT / (1024 * 1024)
        ));
    }
    let mut patches = gall_core::fs::patch::parse(format, text).map_err(e)?;
    // A normal diff carries no file name: the target the user chose, relative to the folder, is the file it is for.
    if let Some(target) = target.map(str::trim).filter(|t| !t.is_empty()) {
        for patch in patches
            .iter_mut()
            .filter(|p| p.old_name.is_none() && p.new_name.is_none())
        {
            patch.old_name = Some(target.to_owned());
        }
    }
    if patches.iter().all(|p| p.hunks.is_empty()) {
        return Err(
            "The patch has no changes in this format; check the format that is selected".into(),
        );
    }
    Ok(gall_core::fs::patch::plan(root, &patches, strip))
}

/// The format a patch text is written in, from its own marks (`---`/`+++` and `@@`, `***` and `---`, or `1c1`), or none.
#[tauri::command]
pub fn patch_sniff(text: String) -> Option<gall_core::fs::patch::Format> {
    gall_core::fs::patch::sniff(&text)
}

/// Checks a patch against the files below `root` and says what it would do; writes nothing.
#[tauri::command]
pub async fn patch_preview(
    root: PathBuf,
    text: String,
    format: gall_core::fs::patch::Format,
    strip: Option<usize>,
    target: Option<String>,
) -> R<PatchPreview> {
    tauri::async_runtime::spawn_blocking(move || -> R<PatchPreview> {
        Ok(
            match patch_plan(&root, &text, format, strip, target.as_deref())? {
                Ok(plan) => PatchPreview {
                    files: plan
                        .files
                        .iter()
                        .map(|f| PatchPreviewFile {
                            path: f.path.to_string_lossy().into_owned(),
                            name: f.name.clone(),
                            hunks: f.hunks,
                            offsets: f.offsets.clone(),
                        })
                        .collect(),
                    problems: Vec::new(),
                    fingerprint: plan_fingerprint(&plan),
                },
                Err(problems) => PatchPreview {
                    files: Vec::new(),
                    problems,
                    fingerprint: String::new(),
                },
            },
        )
    })
    .await
    .map_err(e)?
}

/// Applies a patch below `root`: every file is checked first, each write is atomic, and if one fails the files already
/// written are put back. Returns the files written.
#[tauri::command]
pub async fn patch_apply(
    root: PathBuf,
    text: String,
    format: gall_core::fs::patch::Format,
    strip: Option<usize>,
    target: Option<String>,
    fingerprint: String,
) -> R<Vec<String>> {
    tauri::async_runtime::spawn_blocking(move || -> R<Vec<String>> {
        let _update_gate = mutation_guard();
        let plan = patch_plan(&root, &text, format, strip, target.as_deref())?
            .map_err(|problems| problems.join("\n"))?;
        // The user applies what was checked: another plan now (a file changed since the check) is refused, nothing written.
        if fingerprint != plan_fingerprint(&plan) {
            return Err(
                "The patch or the files changed since it was checked; check it again before applying".into(),
            );
        }
        match gall_core::fs::patch::apply_plan(&plan) {
            Ok(written) => Ok(written
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect()),
            Err(failure) => {
                let mut message = format!("{}: {}", failure.failed.display(), failure.error);
                if !failure.restored.is_empty() {
                    message.push_str(&format!(
                        "\nPut back as they were: {}",
                        failure
                            .restored
                            .iter()
                            .map(|p| p.display().to_string())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                }
                if !failure.not_restored.is_empty() {
                    message.push_str(&format!(
                        "\nCould NOT be put back and hold the patched text: {}",
                        failure
                            .not_restored
                            .iter()
                            .map(|(p, why)| format!("{} ({why})", p.display()))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                }
                Err(message)
            }
        }
    })
    .await
    .map_err(e)?
}

pub(crate) fn new_dircmp_cancel(state: &AppState) -> Arc<AtomicBool> {
    let cancel = Arc::new(AtomicBool::new(false));
    if let Some(prev) = state.dircmp_cancel.locked().replace(cancel.clone()) {
        prev.store(true, Ordering::Relaxed);
    }
    cancel
}

#[tauri::command]
pub async fn dircmp_compare(
    state: State<'_, AppState>,
    left: PathBuf,
    right: PathBuf,
    opts: gall_core::fs::dircmp::DirCmpOptions,
) -> R<gall_core::fs::dircmp::DirCmpResult> {
    let cancel = new_dircmp_cancel(&state);
    tauri::async_runtime::spawn_blocking(move || {
        gall_core::fs::dircmp::compare_dirs(&left, &right, opts, &cancel)
    })
    .await
    .map_err(e)?
    .map_err(e)
}

#[tauri::command]
pub fn dircmp_cancel(state: State<'_, AppState>) {
    if let Some(c) = state.dircmp_cancel.locked().take() {
        c.store(true, Ordering::Relaxed);
    }
}

/// The fingerprints of the folders a plan copies or trashes as a whole, taken when the plan is shown; `sync_apply`
/// refuses a folder that holds other entries by then (see `fs::ops::tree_fingerprint`).
#[tauri::command]
pub async fn sync_tree_fingerprints(paths: Vec<PathBuf>) -> R<Vec<String>> {
    tauri::async_runtime::spawn_blocking(move || {
        paths
            .iter()
            .map(|path| gall_core::fs::ops::tree_fingerprint(path))
            .collect::<Result<Vec<_>, _>>()
    })
    .await
    .map_err(e)?
    .map_err(e)
}

/// The fingerprints (size and time to the nanosecond) of the files a plan reads or replaces, taken when the plan is
/// shown; `sync_apply` refuses a file that changed in between even within the same second.
#[tauri::command]
pub async fn sync_file_fingerprints(paths: Vec<PathBuf>) -> R<Vec<Option<String>>> {
    tauri::async_runtime::spawn_blocking(move || {
        paths
            .iter()
            .map(|path| gall_core::fs::ops::file_fingerprint(path))
            .collect()
    })
    .await
    .map_err(e)
}

/// Applies a folder sync (copies + trash) as one undoable operation.
#[tauri::command]
pub async fn sync_apply(
    state: State<'_, AppState>,
    ops: Vec<gall_core::fs::ops::SyncOp>,
    checks: Option<Vec<gall_core::fs::ops::SyncCheck>>,
) -> R<gall_core::fs::ops::SyncReport> {
    // A plan that carries no checks of its files is not run: the files were never compared against the preview.
    let checks = match checks {
        Some(checks) => checks,
        None if ops.is_empty() => Vec::new(),
        None => {
            return Err(
                "this sync carries no check of its files against the comparison; compare again"
                    .into(),
            )
        }
    };
    let cancel = new_dircmp_cancel(&state);
    let journal = state.journal().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _update_gate = mutation_guard();
        gall_core::fs::ops::apply_sync_checked(&ops, &checks, &journal, &cancel)
    })
    .await
    .map_err(e)?
    .map_err(e)
}

/// Saves text edited in the compare view (previous version to trash, one undo step).
#[tauri::command]
/// Returns whether the save can be undone (false where the old version could not be trashed).
pub async fn save_text(
    state: State<'_, AppState>,
    path: PathBuf,
    text: String,
    expected: Option<String>,
    expect_missing: Option<bool>,
) -> R<bool> {
    save_text_with_undo(state, path, text, expected, expect_missing)
        .await
        .map(|r| r.undoable)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveTextResult {
    pub undoable: bool,
    pub undo_id: Option<u64>,
}

#[tauri::command]
pub async fn save_text_with_undo(
    state: State<'_, AppState>,
    path: PathBuf,
    text: String,
    expected: Option<String>,
    expect_missing: Option<bool>,
) -> R<SaveTextResult> {
    let journal = state.journal().clone();
    let expect_missing = expect_missing.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || {
        let _update_gate = mutation_guard();
        ops::save_text_recorded(&path, &text, expected.as_deref(), expect_missing, &journal)
            .map(|(undoable, undo_id)| SaveTextResult { undoable, undo_id })
    })
    .await
    .map_err(e)?
    .map_err(e)
}

/// Literal, canonical filename and the revision a later save is checked against.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextFileVersion {
    pub(crate) canonical_path: PathBuf,
    /// Size and modification time when the file was read, to check a later save against.
    pub(crate) revision: Option<String>,
}

#[derive(Serialize)]
pub struct TextFile {
    pub(crate) text: String,
    #[serde(flatten)]
    pub(crate) version: TextFileVersion,
}

/// Looks up an existing output without expanding whitespace, variables, or other filename bytes.
/// An absent target is distinct from a target that cannot be inspected.
#[tauri::command]
pub async fn text_file_version(path: PathBuf) -> R<Option<TextFileVersion>> {
    tauri::async_runtime::spawn_blocking(move || -> R<Option<TextFileVersion>> {
        let canonical_path = match npath::canonicalize(&path) {
            Ok(path) => path,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(e(err)),
        };
        let meta = std::fs::metadata(&canonical_path).map_err(e)?;
        if !meta.is_file() {
            return Err(format!("{} is not a regular file", path.display()));
        }
        Ok(Some(TextFileVersion {
            canonical_path,
            revision: ops::file_revision_of(&meta),
        }))
    })
    .await
    .map_err(e)?
}

/// Reads one regular UTF-8 text file up to the size a merge accepts. A pipe, a file with a NUL byte in its first 8 KiB
/// (binary), a file that is not UTF-8 and a too large file are refused with the reason.
#[tauri::command]
pub async fn read_text_file(path: PathBuf) -> R<TextFile> {
    tauri::async_runtime::spawn_blocking(move || -> R<TextFile> {
        use std::io::Read;
        let limit = gall_core::merge::MAX_STAGE_BYTES;
        let canonical_path = npath::canonicalize(&path).map_err(e)?;
        let file = gall_core::fs::open_regular(&canonical_path).map_err(e)?;
        // Capture the revision of this very handle, before reading any text.
        let revision = ops::file_revision_of(&file.metadata().map_err(e)?);
        let mut bytes = Vec::new();
        file.take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(e)?;
        if bytes.len() > limit {
            return Err(format!(
                "{} is larger than {} MiB",
                path.display(),
                limit / (1024 * 1024)
            ));
        }
        if bytes[..bytes.len().min(8192)].contains(&0) {
            return Err(format!("{} is a binary file", path.display()));
        }
        let text = String::from_utf8(bytes)
            .map_err(|_| format!("{} is not UTF-8 text", path.display()))?;
        Ok(TextFile {
            text,
            version: TextFileVersion {
                canonical_path,
                revision,
            },
        })
    })
    .await
    .map_err(e)?
}

/// Pixel comparison of two images; writes a highlight PNG to the temp folder.
#[tauri::command]
pub async fn image_diff(a: PathBuf, b: PathBuf) -> R<gall_core::fs::diff::ImageDiff> {
    tauri::async_runtime::spawn_blocking(move || {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (&a, &b).hash(&mut h);
        let out = std::env::temp_dir().join(format!("gall-imgdiff-{:x}.png", h.finish()));
        gall_core::fs::diff::image_diff(&a, &b, &out)
    })
    .await
    .map_err(e)?
    .map_err(e)
}

/// Pairwise similarity of several files (compare view for 3+ files).
#[tauri::command]
pub async fn similarity_matrix(paths: Vec<PathBuf>) -> R<gall_core::fs::diff::SimilarityMatrix> {
    tauri::async_runtime::spawn_blocking(move || gall_core::fs::diff::similarity_matrix(&paths))
        .await
        .map_err(e)?
        .map_err(e)
}

/// Table comparison (CSV/TSV, xlsx/xls/xlsb/ods).
#[tauri::command]
pub async fn table_compare(
    a: PathBuf,
    b: PathBuf,
    opts: gall_core::fs::table::TableDiffOptions,
) -> R<gall_core::fs::table::TableDiffResult> {
    tauri::async_runtime::spawn_blocking(move || {
        gall_core::fs::table::compare_tables(&a, &b, &opts)
    })
    .await
    .map_err(e)?
    .map_err(e)
}

/// Git work tree root for a path (None outside a repository).
#[tauri::command]
pub async fn git_root(path: PathBuf) -> Option<String> {
    tauri::async_runtime::spawn_blocking(move || {
        gall_core::fs::diff::git_root(&path).map(|p| p.to_string_lossy().into_owned())
    })
    .await
    .ok()
    .flatten()
}

/// One sample for the sidebar system monitor (rates are since the previous call).
#[tauri::command]
pub async fn system_stats(state: State<'_, AppState>) -> R<gall_core::sysmon::SysStats> {
    let m = state.monitor.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut g = m.locked();
        g.get_or_insert_with(gall_core::sysmon::Monitor::new)
            .sample()
    })
    .await
    .map_err(e)
}

/// Unmounts / ejects a drive (runs the system's tool, which can take a while).
#[tauri::command]
pub async fn eject(app: AppHandle, mount: String, power_off: Option<bool>) -> R<()> {
    off_main(app, move |state| {
        // Folders on the drive that are still watched (a column that has not closed yet)
        // would keep it busy: let go of them first, back if the eject fails.
        let released = state.watcher.release_under(Path::new(&mount));
        let res = if power_off.unwrap_or(false) {
            drives::eject_and_power_off(&mount)
        } else {
            drives::eject(&mount)
        }
        .map_err(e);
        state.watcher.resume(&released);
        res
    })
    .await
}

/// Volumes that are not mounted yet (sidebar "Not mounted").
#[tauri::command]
pub async fn other_volumes() -> R<Vec<gall_core::fs::volumes::Volume>> {
    tauri::async_runtime::spawn_blocking(gall_core::fs::volumes::other_volumes)
        .await
        .map_err(e)
}

/// Mounts a volume; returns where. May wait for a system password prompt (polkit).
#[tauri::command]
pub async fn volume_mount(id: String) -> R<String> {
    tauri::async_runtime::spawn_blocking(move || gall_core::fs::volumes::mount_volume(&id))
        .await
        .map_err(e)?
        .map_err(e)
}

/// Powers a removable drive off so it can be unplugged ("Not mounted" → safely remove).
#[tauri::command]
pub async fn volume_power_off(id: String) -> R<()> {
    tauri::async_runtime::spawn_blocking(move || gall_core::fs::volumes::power_off_volume(&id))
        .await
        .map_err(e)?
        .map_err(e)
}

/// Clears the dirty flag of an NTFS volume (polkit prompt) and mounts it; returns where.
#[tauri::command]
pub async fn volume_repair_mount(id: String) -> R<String> {
    tauri::async_runtime::spawn_blocking(move || gall_core::fs::volumes::repair_mount_volume(&id))
        .await
        .map_err(e)?
        .map_err(e)
}

/// Unlocks and mounts an encrypted volume; returns where (None on Windows, which
/// shows its own dialog).
#[tauri::command]
pub async fn volume_unlock(
    id: String,
    passphrase: String,
    remember: Option<bool>,
) -> R<Option<String>> {
    let remember = remember.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || {
        gall_core::fs::volumes::unlock_volume(&id, &passphrase, remember)
    })
    .await
    .map_err(e)?
    .map_err(e)
}

/// Unmounts an unlocked encrypted volume and locks it.
#[tauri::command]
pub async fn drive_lock(mount: String) -> R<()> {
    tauri::async_runtime::spawn_blocking(move || gall_core::fs::volumes::lock_mount(&mount))
        .await
        .map_err(e)?
        .map_err(e)
}

/// Every setting back to its default and the folder views forgotten; favourites,
/// colour tags, history and the open tabs stay. Returns the new settings.
#[tauri::command]
pub async fn reset_settings(app: AppHandle, window: tauri::WebviewWindow) -> R<Settings> {
    let origin = window.label().to_string();
    let notify = app.clone();
    off_main(app, move |state| {
        let _gate = store_gate();
        let settings = Settings::default();
        state.settings_store.save(&settings).map_err(e)?;
        gall_core::fs::githooks::allow(&settings.git_hooks);
        *state.settings.write_locked() = settings.clone();
        state.db.clear_prefs().map_err(e)?;
        let _ = notify.emit(
            "settings-changed",
            SettingsChanged {
                origin,
                settings: settings.clone(),
            },
        );
        Ok(settings)
    })
    .await
}

#[tauri::command]
pub async fn resolve_prefs(app: AppHandle, path: String) -> R<ResolvedPrefs> {
    off_main(app, move |state| {
        // A copy, so a slow database never holds the settings lock.
        let s = state.settings.read_locked().clone();
        if !s.remember_folder_views {
            return Ok(ResolvedPrefs {
                path,
                sort_key: s.default_sort,
                descending: s.default_descending,
                group: s.group,
                group_order: s.group_order,
                view: s.default_view.clone(),
                view_source: None,
                group_source: None,
                collapsed: Vec::new(),
            });
        }
        state
            .db
            .resolve_prefs(
                Path::new(&path),
                s.default_sort,
                s.default_descending,
                s.group,
                s.group_order,
                &s.default_view,
            )
            .map_err(e)
    })
    .await
}

#[tauri::command]
pub fn clear_prefs(state: State<'_, AppState>) -> R<()> {
    state.db.clear_prefs().map_err(e)
}

#[tauri::command]
pub fn set_prefs(state: State<'_, AppState>, path: String, prefs: FolderPrefs) -> R<()> {
    state.db.set_prefs(&path, &prefs).map_err(e)
}
