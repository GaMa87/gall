//! Commands: startup args & multi-window.

use super::*;

#[tauri::command]
pub fn startup_args(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    args: State<'_, crate::cli::CliArgs>,
) -> crate::cli::CliArgs {
    state
        .get_window_initial_cli(window.label())
        .unwrap_or_else(|| args.inner().clone())
}

#[tauri::command]
pub fn cli_initial_args(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    args: State<'_, crate::cli::CliArgs>,
) -> crate::cli::CliArgs {
    startup_args(window, state, args)
}

#[tauri::command]
pub fn cli_take_pending(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
) -> Vec<crate::cli::CliArgs> {
    state.take_pending_cli(window.label())
}

#[tauri::command]
pub fn filemanager_take_pending(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
) -> Vec<crate::filemanager_dbus::FileManagerAction> {
    state.take_pending_fm(window.label())
}

#[tauri::command]
pub async fn new_window(
    app: AppHandle,
    paths: Option<Vec<String>>,
    path: Option<String>,
    select_paths: Option<Vec<String>>,
    select_path: Option<String>,
    compare: Option<(String, String)>,
    git_repo: Option<String>,
) -> R<String> {
    let mut resolved_paths: Vec<String> = Vec::new();
    for raw in path.into_iter().chain(paths.into_iter().flatten()) {
        let p = npath::expand(&npath::file_uri_or_raw(&raw));
        if !p.is_empty() && !resolved_paths.contains(&p) {
            resolved_paths.push(p);
        }
    }
    let mut resolved_select: Vec<String> = Vec::new();
    for raw in select_path
        .into_iter()
        .chain(select_paths.into_iter().flatten())
    {
        let p = npath::expand(&npath::file_uri_or_raw(&raw));
        if !p.is_empty() && !resolved_select.contains(&p) {
            resolved_select.push(p);
        }
    }
    let resolved_git = git_repo
        .map(|g| npath::expand(&npath::file_uri_or_raw(&g)))
        .filter(|g| !g.is_empty());
    let resolved_compare = compare.map(|(a, b)| {
        (
            npath::expand(&npath::file_uri_or_raw(&a)),
            npath::expand(&npath::file_uri_or_raw(&b)),
        )
    });
    if resolved_paths.is_empty() {
        if let Some(ref g) = resolved_git {
            resolved_paths.push(g.clone());
        }
    }
    let cli_args = crate::cli::CliArgs {
        path1: resolved_paths.first().cloned(),
        paths: resolved_paths,
        select_paths: resolved_select,
        new_window: true,
        compare: resolved_compare,
        git_repo: resolved_git,
        ..Default::default()
    };
    crate::open_window(&app, None, cli_args)
}
