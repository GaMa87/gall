//! Commands: app / settings.

use super::*;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub(crate) version: String,
    /// For About only: carries commit details unless this is a release build.
    pub(crate) display_version: String,
    pub(crate) platform: String,
    pub(crate) home: String,
    pub(crate) separator: String,
    pub(crate) config_dir: String,
    pub(crate) data_dir: String,
    pub(crate) templates_dir: String,
    pub(crate) trash_dir: Option<String>,
    /// First start (no settings file): show the welcome setup.
    pub(crate) first_run: bool,
    /// URL prefix of the local media server (Linux); `None` means the asset protocol plays media.
    pub(crate) media_base: Option<String>,
    pub(crate) install_dir: String,
    pub(crate) updates_dir: String,
    pub(crate) update_strategy: String,
    pub(crate) install_kind: String,
    pub(crate) base_exe_path: String,
    pub(crate) base_version: String,
    pub(crate) running_overlay: bool,
    pub(crate) tiling_wm: bool,
    /// macOS: whether `~/.Trash` can be listed directly (Full Disk Access granted).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) macos_full_disk_access: Option<bool>,
    /// The running build was made for another processor than the host's (Rosetta 2, emulation).
    pub(crate) build_mismatch: Option<gall_core::updater::build_match::BuildMismatch>,
}

#[tauri::command]
pub fn app_info(state: State<'_, AppState>) -> AppInfo {
    let trash_dir = if cfg!(target_os = "linux") {
        dirs::data_dir().map(|d| d.join("Trash/files").to_string_lossy().into_owned())
    } else {
        None
    };
    #[cfg(target_os = "macos")]
    let macos_full_disk_access = Some(gall_core::fs::mactrash::trash_folder_accessible());
    #[cfg(not(target_os = "macos"))]
    let macos_full_disk_access = None;
    let cap = crate::updates::build_capability(&state.dirs);
    let build_mismatch = gall_core::updater::build_match::build_mismatch(
        std::env::consts::OS,
        std::env::consts::ARCH,
        gall_core::updater::build_match::host_arch(),
        &crate::updates::running_version(),
        cap.install_kind,
        gall_core::updater::build_match::linux_package_family(),
    );
    AppInfo {
        version: crate::updates::running_version(),
        display_version: crate::updates::display_version(),
        platform: std::env::consts::OS.into(),
        home: crate::state::home(),
        separator: std::path::MAIN_SEPARATOR.to_string(),
        config_dir: state.dirs.config.to_string_lossy().into_owned(),
        data_dir: state.dirs.data.to_string_lossy().into_owned(),
        templates_dir: state.dirs.templates().to_string_lossy().into_owned(),
        trash_dir,
        first_run: state.first_run,
        media_base: crate::MEDIA_BASE.get().cloned(),
        install_dir: cap.install_dir.to_string_lossy().into_owned(),
        updates_dir: cap.updates_dir.to_string_lossy().into_owned(),
        update_strategy: cap.strategy.as_str().into(),
        install_kind: cap.install_kind.as_str().into(),
        base_exe_path: cap.base_exe_path.to_string_lossy().into_owned(),
        base_version: cap.base_version,
        running_overlay: cap.running_overlay,
        tiling_wm: crate::omarchy::is_tiling_wm(),
        macos_full_disk_access,
        build_mismatch,
    }
}

/// Shows the named window the first time (windows are created hidden); later calls do nothing.
pub fn reveal_window(app: &tauri::AppHandle, label: &str) {
    let Some(w) = app.get_webview_window(label) else {
        return;
    };
    if let Some(st) = app.try_state::<AppState>() {
        if !st.mark_window_revealed(label) {
            return;
        }
    }
    #[cfg(gall_wayland_presentation)]
    let staged = is_staged_window(&w);
    let _ = w.show();
    let _ = w.set_focus();
    if let Some(st) = app.try_state::<AppState>() {
        st.omarchy.refresh_hyprland_async(app);
    }
    #[cfg(gall_wayland_presentation)]
    if staged {
        // Start the presentation watchdog at map, independent of the bootstrap fallback.
        let window = w.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(5));
            if is_staged_window(&window) {
                log::warn!(
                    "startup: window presentation watchdog expired ('{}')",
                    window.label()
                );
                finish_staged_window(&window);
            }
        });
    }
    log::info!(
        "startup: window shown at {} ms ('{label}')",
        crate::startup_ms()
    );
}

/// The UI has painted its first frame: show the calling window and mark it ready.
#[tauri::command]
pub fn window_ready(window: tauri::WebviewWindow, app: tauri::AppHandle) -> bool {
    let staged = is_staged_window(&window);
    let label = window.label().to_string();
    if let Some(st) = app.try_state::<AppState>() {
        st.mark_window_ready(&label);
        if let Some(wait) = st.compare_wait_window(&label) {
            if let Err(err) = wait.mark_started() {
                log::warn!("could not acknowledge waiting comparison: {err}");
            }
        }
    }
    reveal_window(&app, &label);
    static MARKED_HEALTHY: AtomicBool = AtomicBool::new(false);
    if !MARKED_HEALTHY.swap(true, Ordering::AcqRel) {
        if let Some(st) = app.try_state::<AppState>() {
            let dirs = st.dirs.clone();
            let ver = crate::updates::running_version();
            std::thread::spawn(move || {
                gall_core::updater::bootstrap::mark_overlay_healthy(&dirs, &ver);
            });
        }
    }
    staged
}

pub(crate) fn is_staged_window(window: &tauri::WebviewWindow) -> bool {
    #[cfg(gall_wayland_presentation)]
    return window.title().ok().as_deref() == Some(crate::STARTUP_STAGE_TITLE);
    #[cfg(not(gall_wayland_presentation))]
    {
        let _ = window;
        false
    }
}

#[cfg(gall_wayland_presentation)]
pub(crate) fn finish_staged_window(window: &tauri::WebviewWindow) {
    if is_staged_window(window) {
        let _ = window.set_title("Gall");
    }
}

#[tauri::command]
pub fn window_frame_ready(window: tauri::WebviewWindow) {
    #[cfg(gall_wayland_presentation)]
    crate::window_presentation::prepare_first_frame(window);
    #[cfg(not(gall_wayland_presentation))]
    let _ = window;
}

/// Shows or hides the native traffic lights of the calling window and answers where the last
/// of them ends, in logical pixels from the window's left edge, so the title bar leaves exactly
/// that much room (their size differs between macOS versions). Elsewhere the title bar draws
/// its own buttons, and this does nothing and answers `None`.
#[tauri::command]
pub fn window_set_buttons_visible(window: tauri::WebviewWindow, visible: bool) -> R<Option<f64>> {
    #[cfg(target_os = "macos")]
    {
        let target = window.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        window
            .run_on_main_thread(move || {
                use objc2_app_kit::{NSWindow, NSWindowButton};
                let mut right = None;
                if let Ok(ptr) = target.ns_window().map(|p| p.cast::<NSWindow>()) {
                    if !ptr.is_null() {
                        // SAFETY: `ns_window` is the live NSWindow of this webview window, and
                        // AppKit is used on the main thread only.
                        let ns: &NSWindow = unsafe { &*ptr };
                        for kind in [
                            NSWindowButton::CloseButton,
                            NSWindowButton::MiniaturizeButton,
                            NSWindowButton::ZoomButton,
                        ] {
                            if let Some(button) = ns.standardWindowButton(kind) {
                                button.setHidden(!visible);
                                let f = button.frame();
                                right = Some(f.origin.x + f.size.width);
                            }
                        }
                    }
                }
                let _ = tx.send(right);
            })
            .map_err(e)?;
        Ok(rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .ok()
            .flatten())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (window, visible);
        Ok(None)
    }
}

/// Minimizes the calling window, routing through Omarchy's floating-workspace dock script on
/// Hyprland floating workspaces (where `xdg_toplevel.set_minimized` is ignored).
#[tauri::command]
pub fn window_minimize(window: tauri::WebviewWindow) -> R<()> {
    #[cfg(target_os = "linux")]
    {
        let title = window.title().ok();
        if crate::omarchy::minimize_window_on_omarchy_floating(title.as_deref()) {
            return Ok(());
        }
    }
    window.minimize().map_err(e)
}

/// Reports whether the calling window is currently maximized, using Hyprland's authoritative
/// `fullscreen == 1` state on Omarchy floating workspaces.
#[tauri::command]
pub fn window_is_maximized(window: tauri::WebviewWindow) -> R<bool> {
    #[cfg(target_os = "linux")]
    {
        let title = window.title().ok();
        if let Some(maximized) = crate::omarchy::is_maximized_on_omarchy_floating(title.as_deref())
        {
            return Ok(maximized);
        }
    }
    window.is_maximized().map_err(e)
}

/// Toggles maximized state, matching Omarchy's `hyprbars` fullscreen-maximized dispatch on
/// Hyprland floating workspaces and falling back to Tauri's native toggle elsewhere.
#[tauri::command]
pub fn window_toggle_maximize(window: tauri::WebviewWindow) -> R<bool> {
    #[cfg(target_os = "linux")]
    {
        let title = window.title().ok();
        if let Some(maximized) =
            crate::omarchy::toggle_maximize_on_omarchy_floating(title.as_deref())
        {
            return Ok(maximized);
        }
    }
    let was = window.is_maximized().map_err(e)?;
    if was {
        window.unmaximize().map_err(e)?;
    } else {
        window.maximize().map_err(e)?;
    }
    Ok(!was)
}

/// Syncs the native window and WebView backing surface to the active theme canvas colour so
/// resizing on Linux/GTK (e.g. KDE Plasma Wayland/X11) never exposes WebKitGTK's white default
/// background or an unstyled GTK window strip.
#[tauri::command]
pub fn set_window_background_color(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    r: u8,
    g: u8,
    b: u8,
    a: u8,
) -> R<()> {
    if cfg!(target_os = "linux") && state.window_is_transparent(window.label()) {
        // tao 0.37's transparent Linux draw handler passes raw u8 RGB channels to Cairo without
        // dividing by 255, turning non-zero RGB values into opaque white. Keep the GTK window's
        // background unset (transparent) and update only the WebKitGTK webview.
        let color = if a == 0 {
            tauri::window::Color(0, 0, 0, 0)
        } else {
            tauri::window::Color(r, g, b, a)
        };
        let webview: &tauri::Webview = window.as_ref();
        webview.set_background_color(Some(color)).map_err(e)?;
    } else {
        window
            .set_background_color(Some(tauri::window::Color(r, g, b, 255)))
            .map_err(e)?;
    }
    Ok(())
}

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> Settings {
    state.settings.read_locked().clone()
}

/// One writer at a time per settings file (settings, favourites, marks). These commands
/// run on worker threads, because a save is a sync to disk, a re-read and a backup copy;
/// the gate keeps what is on disk the same as what is in memory when two of them overlap.
pub(crate) static STORE_GATE: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(crate) fn store_gate() -> std::sync::MutexGuard<'static, ()> {
    STORE_GATE.lock().unwrap_or_else(|err| err.into_inner())
}

#[tauri::command]
pub async fn set_settings(
    app: AppHandle,
    window: tauri::WebviewWindow,
    settings: Settings,
) -> R<()> {
    let origin = window.label().to_string();
    let notify = app.clone();
    off_main(app, move |state| {
        let _gate = store_gate();
        state.settings_store.save(&settings).map_err(e)?;
        gall_core::fs::githooks::allow(&settings.git_hooks);
        *state.settings.write_locked() = settings.clone();
        // The other windows hold their own copy: each adopts this one, so that a later change
        // from them does not write the old values back.
        let _ = notify.emit("settings-changed", SettingsChanged { origin, settings });
        Ok(())
    })
    .await
}

#[derive(Serialize, Clone)]
pub(crate) struct SettingsChanged {
    pub(crate) origin: String,
    pub(crate) settings: Settings,
}
