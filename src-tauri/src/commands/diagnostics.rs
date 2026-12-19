//! Commands: diagnostics.

use super::*;

/// A picker window (`gall --pick`) answers: writes the result file the caller waits for and
/// closes the window. A second answer (or one from a window that is no picker) is ignored.
#[tauri::command]
pub fn pick_finish(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    paths: Vec<String>,
    filter: Option<usize>,
    choices: Option<Vec<(String, String)>>,
) -> R<()> {
    answer_pick(
        &window,
        &state,
        0,
        &paths,
        filter,
        &choices.unwrap_or_default(),
    )
}

/// The user gave up (Cancel, Escape): the caller gets "cancelled".
#[tauri::command]
pub fn pick_cancel(window: tauri::WebviewWindow, state: State<'_, AppState>) -> R<()> {
    answer_pick(&window, &state, 1, &[], None, &[])
}

pub(crate) fn answer_pick(
    window: &tauri::WebviewWindow,
    state: &AppState,
    status: u32,
    paths: &[String],
    filter: Option<usize>,
    choices: &[(String, String)],
) -> R<()> {
    let label = window.label().to_string();
    let Some(pick) = state.window_pick(&label) else {
        return Err("this window is not a picker".into());
    };
    if state.mark_pick_done(&label) {
        // A cancel carries no choices; an answer carries exactly those the caller asked for.
        let choices = if status == 0 {
            crate::pick::sanitize_choices(&pick.choices, choices)
        } else {
            Vec::new()
        };
        if let Err(err) = crate::pick::write_result(
            &pick.result,
            &crate::pick::PickResult {
                status,
                paths,
                filter,
                choices: &choices,
            },
        ) {
            // Let the user try again instead of closing the window without any answer.
            state.pick_done.locked().remove(&label);
            return Err(e(err));
        }
    }
    window.close().map_err(e)
}

/// Reports the end of a waiting diff or merge. The native window owns the output
/// and result paths. The webview supplies content only when accepting a merge.
#[tauri::command]
pub async fn compare_wait_finish(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    outcome: String,
    content: Option<String>,
    message: Option<String>,
) -> R<()> {
    let wait = state
        .compare_wait_window(window.label())
        .ok_or("this window is not a waiting comparison")?;
    let requested = match outcome.as_str() {
        "accepted" if wait.output.is_some() == content.is_some() => Outcome::Accepted,
        "cancelled" if content.is_none() => Outcome::Cancelled,
        "error" if content.is_none() => Outcome::Error {
            message: message.unwrap_or_else(|| "The comparison could not be completed".into()),
        },
        _ => return Err("invalid waiting comparison outcome or content".into()),
    };
    let published = tauri::async_runtime::spawn_blocking(move || {
        wait.finish(|| {
            if let (Some(output), Some(content)) = (&wait.output, content) {
                let _install_guard = mutation_guard();
                if let Err(err) = handoff::save_output(output, content.as_bytes()) {
                    return Outcome::Error {
                        message: format!("Could not save {}: {err}", output.display()),
                    };
                }
            }
            requested
        })
    })
    .await
    .map_err(e)?
    .map_err(e)?;
    if published {
        window.destroy().map_err(e)?;
    }
    Ok(())
}

/// The UI reports the active window's folder and selection, so `gall selection` can print it
/// (see `headless.rs`). Newer windows overwrite older ones; the file goes away on exit.
#[tauri::command]
pub fn selection_publish(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    folder: String,
    selection: Vec<String>,
    focused: Option<String>,
) -> R<()> {
    if state.compare_wait_window(window.label()).is_some() {
        return Ok(());
    }
    let key = crate::state::PublishedSelection {
        window: window.label().to_string(),
        folder: folder.clone(),
        selection: selection.clone(),
        focused: focused.clone(),
    };
    {
        let last = state.last_selection.locked();
        if last.as_ref() == Some(&key) {
            return Ok(());
        }
    }
    let snap = crate::headless::SelectionSnapshot {
        pid: std::process::id(),
        window: key.window.clone(),
        folder,
        selection,
        focused,
        updated_at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0),
    };
    crate::headless::write_selection(&state.dirs, &snap).map_err(e)?;
    *state.last_selection.locked() = Some(key);
    Ok(())
}

/// Debug builds with a self-test: raw payloads of the file targets on the clipboard
/// (`[[target, payload], …]`, lossy UTF-8), to verify the wire formats.
#[tauri::command]
pub async fn selftest_clip_dump(app: AppHandle) -> R<Vec<(String, String)>> {
    if selftest_dir().is_none() {
        return Err("self-test not enabled".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        #[cfg(target_os = "linux")]
        {
            Ok(crate::linux_clipboard::dump(&app)
                .unwrap_or_default()
                .into_iter()
                .map(|(t, b)| (t, String::from_utf8_lossy(&b).into_owned()))
                .collect())
        }
        #[cfg(target_os = "macos")]
        {
            let _ = &app;
            Ok(crate::macos_clipboard::dump())
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            let _ = &app;
            Ok(Vec::new())
        }
    })
    .await
    .map_err(e)?
}

/// Writes a UI message into the application log (errors, DnD diagnostics).
#[tauri::command]
pub fn ui_log(level: String, msg: String) {
    if matches!(level.as_str(), "error" | "warn") {
        crate::bug_report::record(&level, &msg);
    }
    match level.as_str() {
        "error" => log::error!(target: "ui", "{msg}"),
        "warn" => log::warn!(target: "ui", "{msg}"),
        _ => log::info!(target: "ui", "{msg}"),
    }
}

/// Backend warnings and errors logged before the UI started listening for "backend-log".
#[tauri::command]
pub fn log_backlog() -> Vec<crate::UiLogLine> {
    crate::take_log_backlog()
}
