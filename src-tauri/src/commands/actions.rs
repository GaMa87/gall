//! Commands: extensible actions / zoxide / omarchy.

use super::*;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionTargetInput {
    pub path: PathBuf,
    #[serde(default)]
    pub is_dir: bool,
    #[serde(default)]
    pub ext: String,
    #[serde(default)]
    pub mime: Option<String>,
}

impl From<ActionTargetInput> for gall_core::util::actions::ActionTarget {
    fn from(v: ActionTargetInput) -> Self {
        Self {
            path: v.path,
            is_dir: v.is_dir,
            ext: v.ext,
            mime: v.mime,
        }
    }
}

#[tauri::command]
pub async fn actions_list(app: AppHandle) -> R<Vec<gall_core::util::actions::ActionDef>> {
    off_main(app, |state| {
        Ok(gall_core::util::actions::load_actions(Some(
            &state.dirs.config,
        )))
    })
    .await
}

#[tauri::command]
pub async fn actions_for_selection(
    app: AppHandle,
    targets: Vec<ActionTargetInput>,
) -> R<Vec<gall_core::util::actions::ActionDef>> {
    off_main(app, move |state| {
        let all = gall_core::util::actions::load_actions(Some(&state.dirs.config));
        let converted: Vec<gall_core::util::actions::ActionTarget> =
            targets.into_iter().map(Into::into).collect();
        Ok(gall_core::util::actions::filter_actions(&all, &converted))
    })
    .await
}

#[tauri::command]
pub async fn action_run(
    app: AppHandle,
    action_id: String,
    paths: Vec<PathBuf>,
    dir: PathBuf,
) -> R<()> {
    off_main(app, move |state| {
        let all = gall_core::util::actions::load_actions(Some(&state.dirs.config));
        let action = all
            .into_iter()
            .find(|a| a.id == action_id)
            .ok_or_else(|| format!("action '{action_id}' not found"))?;
        let terminal = state.settings.read_locked().terminal.clone();
        let real_paths = if paths.is_empty() {
            Vec::new()
        } else {
            archive_view::materialize(&paths).map_err(e)?
        };
        gall_core::util::actions::run_action(&action, &real_paths, &dir, &terminal).map_err(e)
    })
    .await
}

#[tauri::command]
pub async fn zoxide_dirs() -> R<Vec<String>> {
    tauri::async_runtime::spawn_blocking(|| {
        gall_core::util::actions::zoxide_dirs()
            .map(|dirs| dirs.into_iter().map(lossy).collect())
            .map_err(e)
    })
    .await
    .map_err(e)?
}

#[tauri::command]
pub async fn omarchy_terminal_cwd() -> R<Option<String>> {
    tauri::async_runtime::spawn_blocking(|| {
        Ok(gall_core::util::actions::omarchy_terminal_cwd().map(lossy))
    })
    .await
    .map_err(e)?
}

#[tauri::command]
pub fn omarchy_state_get(state: State<'_, AppState>) -> crate::omarchy::OmarchyState {
    state.omarchy.current()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileManagerStatus {
    pub(crate) folder_handler: Option<String>,
    pub(crate) reveal_handler: Option<String>,
    pub(crate) reveal_available: bool,
}

#[tauri::command]
pub async fn file_manager_status() -> R<FileManagerStatus> {
    #[cfg(target_os = "linux")]
    {
        use gtk::gio::prelude::AppInfoExt;
        use zbus::fdo::{DBusProxy, Error};

        let folder = tauri::async_runtime::spawn_blocking(|| {
            gtk::gio::AppInfo::default_for_type("inode/directory", false)
                .map(|app| app.display_name().to_string())
        });
        let reveal = async {
            let connection = zbus::Connection::session().await.map_err(e)?;
            let proxy = DBusProxy::new(&connection).await.map_err(e)?;
            let name = "org.freedesktop.FileManager1".try_into().map_err(e)?;
            let owner = match proxy.get_name_owner(name).await {
                Ok(owner) => owner,
                Err(Error::NameHasNoOwner(_)) => return Ok(None),
                Err(err) => return Err(e(err)),
            };
            let pid = proxy
                .get_connection_unix_process_id(owner.as_ref().into())
                .await
                .map_err(e)?;
            let app = if pid == std::process::id() {
                "Gall".into()
            } else {
                std::fs::read_to_string(format!("/proc/{pid}/comm"))
                    .map(|name| name.trim().to_owned())
                    .unwrap_or_else(|_| owner.to_string())
            };
            Ok(Some(app))
        };
        let reveal = reveal.await;
        Ok(FileManagerStatus {
            folder_handler: folder.await.map_err(e)?,
            reveal_available: reveal.is_ok(),
            reveal_handler: reveal.unwrap_or_default(),
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err("File manager status is unavailable on this platform".into())
    }
}

/// Cross-platform default file manager status (Linux, Windows, macOS).
/// Never called at startup: the Welcome setup and *Settings › Open with* call it when opened.
#[tauri::command]
pub async fn default_file_manager_status(
    state: State<'_, AppState>,
) -> R<gall_core::util::default_fm::DefaultFileManagerStatus> {
    let data_dir = state.dirs.data.clone();
    tauri::async_runtime::spawn_blocking(move || gall_core::util::default_fm::status(&data_dir))
        .await
        .map_err(e)
}

/// Sets Gall as the operating system's default file manager for the current user.
#[tauri::command]
pub async fn default_file_manager_set(
    state: State<'_, AppState>,
) -> R<gall_core::util::default_fm::DefaultFileManagerStatus> {
    let data_dir = state.dirs.data.clone();
    tauri::async_runtime::spawn_blocking(move || {
        gall_core::util::default_fm::set_default(&data_dir).map_err(e)
    })
    .await
    .map_err(e)?
}

/// Restores the previous (or built-in system) default file manager for the current user.
#[tauri::command]
pub async fn default_file_manager_restore(
    state: State<'_, AppState>,
) -> R<gall_core::util::default_fm::DefaultFileManagerStatus> {
    let data_dir = state.dirs.data.clone();
    tauri::async_runtime::spawn_blocking(move || {
        gall_core::util::default_fm::restore_default(&data_dir).map_err(e)
    })
    .await
    .map_err(e)?
}
