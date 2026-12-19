//! Commands: session.

use super::*;

/// Another file manager whose places can be imported (see `gall_core::storage::favorites_import`).
#[derive(Serialize)]
pub struct ImportSource {
    pub(crate) id: String,
    pub(crate) label: String,
}

/// A place read from another manager, with whether it is already a favorite.
#[derive(Serialize)]
pub struct ImportPlace {
    #[serde(flatten)]
    pub(crate) place: gall_core::storage::favorites_import::Place,
    pub(crate) duplicate: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportOutcome {
    pub(crate) favorites: Favorites,
    pub(crate) receipt: gall_core::storage::favorites_import::ImportReceipt,
}

/// Which sources exist on this computer. Only asks whether their files exist; nothing is read, and nothing
/// is called at startup: the Welcome step and the Settings dialog ask when they open.
#[tauri::command]
pub async fn favorites_import_detect() -> R<Vec<ImportSource>> {
    tauri::async_runtime::spawn_blocking(|| {
        gall_core::storage::favorites_import::all_sources()
            .iter()
            .filter(|source| source.detect())
            .map(|source| ImportSource {
                id: source.id().to_owned(),
                label: source.label().to_owned(),
            })
            .collect()
    })
    .await
    .map_err(e)
}

/// The places of one detected source, read-only, with the ones that are already favorites marked.
#[tauri::command]
pub async fn favorites_import_read(app: AppHandle, id: String) -> R<Vec<ImportPlace>> {
    off_main(app, move |state| {
        let source = gall_core::storage::favorites_import::all_sources()
            .into_iter()
            .find(|source| source.id() == id)
            .ok_or_else(|| format!("Unknown source {id}"))?;
        let places = source.read().map_err(e)?;
        let favorites = state.favorites.locked();
        Ok(places
            .into_iter()
            .map(|place| ImportPlace {
                duplicate: gall_core::storage::favorites_import::already_in(
                    &favorites,
                    &place.path,
                ),
                place,
            })
            .collect())
    })
    .await
}

/// Adds the ticked places, one new group per source. The receipt takes the whole batch back (`favorites_import_undo`).
#[tauri::command]
pub async fn favorites_import_apply(
    app: AppHandle,
    choices: Vec<gall_core::storage::favorites_import::ImportChoice>,
) -> R<ImportOutcome> {
    off_main(app, move |state| {
        let _gate = store_gate();
        let (favorites, receipt) = {
            let mut f = state.favorites.locked();
            let receipt = gall_core::storage::favorites_import::apply_import(&mut f, &choices);
            (f.clone(), receipt)
        };
        if !receipt.groups.is_empty() {
            state.save_favorites();
        }
        Ok(ImportOutcome { favorites, receipt })
    })
    .await
}

/// Takes back an import: removes exactly the places it added, and the groups that are then empty.
#[tauri::command]
pub async fn favorites_import_undo(
    app: AppHandle,
    receipt: gall_core::storage::favorites_import::ImportReceipt,
) -> R<Favorites> {
    off_main(app, move |state| {
        let _gate = store_gate();
        let favorites = {
            let mut f = state.favorites.locked();
            gall_core::storage::favorites_import::undo_import(&mut f, &receipt);
            f.clone()
        };
        state.save_favorites();
        Ok(favorites)
    })
    .await
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SessionCmd {
    Navigate {
        b: usize,
        path: String,
    },
    Back {
        b: usize,
    },
    Forward {
        b: usize,
    },
    Up {
        b: usize,
    },
    NewTab {
        b: usize,
        path: Option<String>,
        activate: Option<bool>,
    },
    Activate {
        b: usize,
        idx: usize,
    },
    Close {
        b: usize,
        idx: usize,
    },
    CloseOthers {
        b: usize,
        idx: usize,
    },
    CloseStale {
        b: usize,
    },
    Reopen {
        b: usize,
    },
    Reorder {
        b: usize,
        from: usize,
        to: usize,
    },
    Transfer {
        b: usize,
        idx: usize,
        copy: bool,
    },
    Alias {
        b: usize,
        idx: usize,
        alias: Option<String>,
        keep: bool,
    },
    Layout {
        layout: Layout,
    },
    Collapse {
        b: usize,
        collapsed: bool,
    },
    Focus {
        b: usize,
    },
    /// Show or hide the preview & details pane of one browser.
    Details {
        b: usize,
        on: bool,
    },
    /// Show or hide hidden files in one browser (`b = Some`), or sync all browsers (`b = None`).
    Hidden {
        b: Option<usize>,
        on: Option<bool>,
    },
    /// Miller columns (on) or breadcrumbs (off) in one browser, for the current layout.
    Columns {
        b: usize,
        on: bool,
    },
    /// Sort / view of one browser while folders do not remember their own (set fields
    /// replace, unset ones stay).
    View {
        b: usize,
        prefs: FolderPrefs,
    },
    /// Swap the folders (active tabs) of the two browsers; the panes stay put.
    Swap,
    /// Navigate only one browser without triggering Tandem mirroring (e.g. Open parent recovery).
    NavigateSolo {
        b: usize,
        path: String,
    },
    /// Pair a left tab and a right tab with a semantic bridge mode (`linked` / `tandem` / `flow`).
    PairTabs {
        left_idx: usize,
        right_idx: usize,
        mode: gall_core::nav::PairMode,
        flow_dir: Option<gall_core::nav::FlowDirection>,
        flow_op: Option<gall_core::nav::FlowOp>,
    },
    /// Unlink an existing tab pair by ID.
    Unpair {
        pair_id: u64,
    },
    /// Change the bridge mode / Flow direction / Flow operation of an existing pair.
    PairMode {
        pair_id: u64,
        mode: gall_core::nav::PairMode,
        flow_dir: Option<gall_core::nav::FlowDirection>,
        flow_op: Option<gall_core::nav::FlowOp>,
    },
    /// Re-anchor a Tandem pair's roots to the two tabs' current paths.
    PairReanchor {
        pair_id: u64,
    },
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum WorkspaceCmd {
    Switch {
        idx: usize,
    },
    Create {
        name: Option<String>,
        accent: Option<String>,
        clone_current: Option<bool>,
    },
    Duplicate {
        idx: usize,
    },
    Rename {
        idx: usize,
        name: Option<String>,
    },
    Accent {
        idx: usize,
        accent: Option<String>,
    },
    Reorder {
        from: usize,
        to: usize,
    },
    Close {
        idx: usize,
    },
}

#[tauri::command]
pub fn workspaces_get(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    window_id: Option<String>,
) -> gall_core::nav::WorkspaceSnapshot {
    let id = window_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| window.label());
    state.workspace_snapshot_for(id)
}

#[tauri::command]
pub fn workspace_cmd(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    cmd: WorkspaceCmd,
    window_id: Option<String>,
    source_workspace_id: Option<u64>,
    expected_workspace_ids: Option<Vec<u64>>,
) -> R<gall_core::nav::WorkspaceSnapshot> {
    let id = window_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| window.label())
        .to_string();
    let (default_left, default_right) = {
        let settings = state.settings.read_locked();
        let h = crate::state::home();
        let left = settings
            .startup_paths
            .first()
            .map(|p| npath::expand(p))
            .unwrap_or_else(|| h.clone());
        let right = settings
            .startup_paths
            .get(1)
            .map(|p| npath::expand(p))
            .unwrap_or(h);
        (left, right)
    };
    let snapshot = state.with_workspaces_mut(&id, |ws| {
        if let Some(expected_ids) = expected_workspace_ids.as_ref() {
            let actual_ids: Vec<_> = ws.workspaces.iter().map(|workspace| workspace.id).collect();
            if &actual_ids != expected_ids {
                return Err("Workspace list changed before the command was applied".to_string());
            }
        }
        match cmd {
            WorkspaceCmd::Switch { idx } => {
                ws.switch(idx);
            }
            WorkspaceCmd::Create {
                name,
                accent,
                clone_current,
            } => {
                let (left, right) = if clone_current.unwrap_or(false) {
                    let cur = match source_workspace_id {
                        Some(source_id) => ws
                            .workspaces
                            .iter()
                            .find(|workspace| workspace.id == source_id)
                            .ok_or_else(|| "Source workspace no longer exists".to_string())?,
                        None => ws.active_workspace(),
                    };
                    let cur = &cur.session;
                    (
                        cur.active_tab(0).path.clone(),
                        cur.active_tab(1).path.clone(),
                    )
                } else {
                    (default_left.clone(), default_right.clone())
                };
                ws.create(&left, &right, name, accent, true);
            }
            WorkspaceCmd::Duplicate { idx } => {
                ws.duplicate(idx, true);
            }
            WorkspaceCmd::Rename { idx, name } => {
                ws.rename(idx, name);
            }
            WorkspaceCmd::Accent { idx, accent } => {
                ws.set_accent(idx, accent);
            }
            WorkspaceCmd::Reorder { from, to } => {
                ws.reorder(from, to);
            }
            WorkspaceCmd::Close { idx } => {
                ws.close(idx);
            }
        }
        Ok(ws.snapshot())
    });
    let snapshot = snapshot?;
    state.save_session_for(&id);
    Ok(snapshot)
}

#[tauri::command]
pub fn session_get(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    window_id: Option<String>,
) -> Session {
    let id = window_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| window.label());
    state.session_for(id)
}

#[tauri::command]
pub fn session_cmd(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    cmd: SessionCmd,
    window_id: Option<String>,
    workspace_id: Option<u64>,
) -> R<Session> {
    let id = window_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| window.label())
        .to_string();
    let (placement, new_tab_path, history_count) = {
        let s = state.settings.read_locked();
        (s.new_tab_placement, s.new_tab_path.clone(), s.history_count)
    };
    let mut visited: Option<String> = None;
    let mut paired_paths: Option<(String, String)> = None;
    let snapshot = state
        .with_session_for_mut(&id, workspace_id, |s| {
            match cmd {
                SessionCmd::Navigate { b, path } => {
                    s.navigate(b, &path);
                    visited = Some(path);
                }
                SessionCmd::Back { b } => {
                    if s.back(b) {
                        visited = Some(s.active_tab(b).path.clone());
                    }
                }
                SessionCmd::Forward { b } => {
                    if s.forward(b) {
                        visited = Some(s.active_tab(b).path.clone());
                    }
                }
                SessionCmd::Up { b } => {
                    let cur = s.active_tab(b).path.clone();
                    if let Some(p) = Path::new(&cur).parent() {
                        let p = p.to_string_lossy().into_owned();
                        s.navigate(b, &p);
                        visited = Some(p);
                    }
                }
                SessionCmd::NewTab { b, path, activate } => {
                    let configured =
                        (!new_tab_path.trim().is_empty()).then(|| npath::expand(&new_tab_path));
                    let p = path.or(configured);
                    s.new_tab(b, p.as_deref(), placement, activate.unwrap_or(true));
                }
                SessionCmd::Activate { b, idx } => s.activate(b, idx),
                SessionCmd::Close { b, idx } => {
                    s.close_tab(b, idx);
                }
                SessionCmd::CloseOthers { b, idx } => s.close_others(b, idx),
                SessionCmd::CloseStale { b } => {
                    s.close_stale(b, chrono::Utc::now().timestamp_millis());
                }
                SessionCmd::Reopen { b } => {
                    s.reopen_closed(b);
                }
                SessionCmd::Reorder { b, from, to } => s.move_tab_within(b, from, to),
                SessionCmd::Transfer { b, idx, copy } => s.transfer_tab(b, idx, copy),
                SessionCmd::Alias {
                    b,
                    idx,
                    alias,
                    keep,
                } => s.set_alias(b, idx, alias, keep),
                SessionCmd::Layout { layout } => s.layout = layout,
                SessionCmd::Collapse { b, collapsed } => {
                    if let Some(br) = s.browsers.get_mut(b) {
                        br.collapsed = collapsed;
                    }
                    if collapsed && s.active_browser == b {
                        s.active_browser = 1 - b.min(1);
                    }
                }
                SessionCmd::Focus { b } => s.active_browser = b.min(1),
                SessionCmd::Details { b, on } => {
                    if let Some(br) = s.browsers.get_mut(b) {
                        br.details = Some(on);
                    }
                }
                SessionCmd::Hidden { b, on } => match b {
                    Some(idx) => {
                        if let Some(br) = s.browsers.get_mut(idx) {
                            br.show_hidden = on;
                        }
                    }
                    None => {
                        for br in &mut s.browsers {
                            br.show_hidden = on;
                        }
                    }
                },
                SessionCmd::Columns { b, on } => {
                    let layout = s.layout;
                    if let Some(br) = s.browsers.get_mut(b) {
                        br.columns.insert(layout, on);
                    }
                }
                SessionCmd::View { b, prefs } => {
                    if let Some(br) = s.browsers.get_mut(b) {
                        let v = &mut br.view;
                        v.sort_key = prefs.sort_key.or(v.sort_key);
                        v.descending = prefs.descending.or(v.descending);
                        v.group = prefs.group.or(v.group);
                        v.group_order = prefs.group_order.or(v.group_order);
                        v.view = prefs.view.or(v.view.take());
                    }
                }
                SessionCmd::Swap => s.swap_active_tabs(),
                SessionCmd::NavigateSolo { b, path } => {
                    if s.navigate_solo(b, &path) {
                        visited = Some(path);
                    }
                }
                SessionCmd::PairTabs {
                    left_idx,
                    right_idx,
                    mode,
                    flow_dir,
                    flow_op,
                } => {
                    if s.pair_tabs(left_idx, right_idx, mode, flow_dir, flow_op)
                        .is_some()
                    {
                        let lp = s.active_tab(0).path.clone();
                        let rp = s.active_tab(1).path.clone();
                        paired_paths = Some((lp, rp));
                    }
                }
                SessionCmd::Unpair { pair_id } => {
                    s.unpair(pair_id);
                }
                SessionCmd::PairMode {
                    pair_id,
                    mode,
                    flow_dir,
                    flow_op,
                } => {
                    s.set_pair_mode(pair_id, mode, flow_dir, flow_op);
                }
                SessionCmd::PairReanchor { pair_id } => {
                    s.reanchor_pair(pair_id);
                }
            }
            s.clone()
        })
        .ok_or_else(|| "Requested workspace no longer exists".to_string())?;
    if let Some(p) = visited {
        if let Err(err) = state.db.record_visit(&p, history_count) {
            log::warn!("history: {err}");
        }
    }
    if let Some((a, b)) = paired_paths {
        if let Err(err) = state.db.record_gravity(&a, &b, 2.5, true) {
            log::warn!("gravity: {err}");
        }
    }
    state.save_session_for(&id);
    Ok(snapshot)
}

#[tauri::command]
pub async fn gravity_suggest(
    app: AppHandle,
    path: String,
    opposite_paths: Vec<String>,
) -> R<Option<gall_core::storage::GravitySuggestion>> {
    off_main(app, move |state| {
        let now = chrono::Utc::now().timestamp_millis();
        gall_core::storage::gravity::suggest_partner(&state.db, &path, &opposite_paths, now)
            .map_err(e)
    })
    .await
}

#[tauri::command]
pub async fn gravity_record(
    app: AppHandle,
    path_a: String,
    path_b: String,
    weight: f64,
    unsuppress: Option<bool>,
) -> R<()> {
    off_main(app, move |state| {
        let clamped = weight.clamp(0.1, 10.0);
        state
            .db
            .record_gravity(&path_a, &path_b, clamped, unsuppress.unwrap_or(false))
            .map_err(e)
    })
    .await
}

#[tauri::command]
pub async fn gravity_dismiss(app: AppHandle, path_a: String, path_b: String) -> R<()> {
    off_main(app, move |state| {
        state.db.suppress_gravity(&path_a, &path_b).map_err(e)
    })
    .await
}
