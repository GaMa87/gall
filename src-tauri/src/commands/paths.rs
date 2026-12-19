//! Commands: paths.

use super::*;

#[tauri::command]
pub async fn path_complete(typed: String) -> Vec<String> {
    tauri::async_runtime::spawn_blocking(move || npath::complete(&typed, 30))
        .await
        .unwrap_or_default()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedPath {
    pub(crate) path: String,
    pub(crate) is_dir: bool,
    pub(crate) exists: bool,
}

/// Resolves a user-typed path or checks a literal path supplied by Gall.
#[tauri::command]
pub async fn path_resolve(
    input: String,
    base: Option<String>,
    literal: Option<bool>,
) -> ResolvedPath {
    let fallback = input.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if literal.unwrap_or(false) {
            describe_path(PathBuf::from(input))
        } else {
            resolve_path(input, base)
        }
    })
    .await
    .unwrap_or(ResolvedPath {
        path: fallback,
        is_dir: false,
        exists: false,
    })
}

pub(crate) fn resolve_path(input: String, base: Option<String>) -> ResolvedPath {
    // file:// URIs decoded (%20) and native (C:\ on Windows).
    let expanded = npath::file_uri_or_raw(&npath::expand(&input));
    // Windows: a Linux path (/home/u) is that folder in the open (or default) WSL distribution.
    let expanded = if cfg!(windows) {
        use gall_core::fs::wsl;
        let default = wsl::default_distro();
        wsl::resolve_typed(
            &expanded,
            base.as_deref(),
            default.as_ref().map(|(d, h)| (d.as_str(), *h)),
        )
        .unwrap_or(expanded)
    } else {
        expanded
    };
    let mut p = PathBuf::from(&expanded);
    if p.is_relative() {
        if let Some(b) = base {
            p = Path::new(&b).join(p);
        }
    }
    describe_path(p)
}

pub(crate) fn describe_path(p: PathBuf) -> ResolvedPath {
    let p = npath::canonicalize(&p).unwrap_or(p);
    ResolvedPath {
        exists: p.exists(),
        is_dir: p.is_dir(),
        path: p.to_string_lossy().into_owned(),
    }
}

#[tauri::command]
pub fn path_format(path: String, format: Option<PathFormat>, state: State<'_, AppState>) -> String {
    let f = format.unwrap_or(state.settings.read_locked().path_copy_format);
    npath::format_path(&path, f)
}
