//! In-window Quick Share with Android phones through Gall's own bundled `gall-quickshare`
//! service, the same program on Windows, macOS and Linux. Nothing has to be installed or
//! configured. AirDrop on macOS and Windows sharing remain the system's own share surfaces.

use super::CommandResult;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
const UNSUPPORTED: &str = "Phone transfers are unavailable on this platform";

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    QuickShare,
}

#[derive(Serialize)]
pub struct PhoneStatus {
    pub(super) alias: String,
    pub(super) protocols: Vec<Protocol>,
}

#[derive(Clone, Serialize)]
pub struct PhoneDevice {
    pub(super) key: String,
    pub(super) name: String,
    pub(super) protocol: Protocol,
    pub(super) model: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct PhoneOffer {
    pub(super) id: String,
    pub(super) protocol: String,
    #[serde(rename = "from")]
    pub(super) sender: String,
    pub(super) pin: Option<String>,
    pub(super) files: Vec<PhoneFile>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct PhoneFile {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) size: Option<u64>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct PhoneJob {
    pub(super) id: String,
    pub(super) state: String,
    pub(super) error: Option<String>,
    pub(super) pin: Option<String>,
    pub(super) progress: Option<PhoneProgress>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) saved_paths: Vec<PathBuf>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct PhoneProgress {
    pub(super) file: String,
    pub(super) done: u64,
    pub(super) size: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneCapabilities {
    quick_share: bool,
}

#[tauri::command]
pub async fn drop_portal_phone_available() -> Option<PhoneCapabilities> {
    #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
    {
        service::available().then_some(PhoneCapabilities { quick_share: true })
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    None
}

#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod service;

#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
pub use service::PhoneSessions;

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
#[derive(Default)]
pub struct PhoneSessions;

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
impl PhoneSessions {
    pub fn shutdown(&self) {}
}

#[tauri::command]
pub async fn drop_portal_phone_start(
    handle: tauri::AppHandle,
    app: tauri::State<'_, crate::state::AppState>,
    sessions: tauri::State<'_, PhoneSessions>,
    protocol: Protocol,
    receiving: bool,
) -> CommandResult<PhoneStatus> {
    let Protocol::QuickShare = protocol;
    #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
    {
        sessions
            .start(Some(&handle), &app.dirs.local_data, receiving)
            .await
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    {
        let _ = (handle, app, sessions, receiving);
        Err(UNSUPPORTED.into())
    }
}

#[tauri::command]
pub async fn drop_portal_phone_visible(
    sessions: tauri::State<'_, PhoneSessions>,
    protocol: Protocol,
    receiving: bool,
) -> CommandResult<()> {
    let Protocol::QuickShare = protocol;
    #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
    {
        sessions.set_visible(receiving)
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    {
        let _ = (sessions, receiving);
        Ok(())
    }
}

#[tauri::command]
pub async fn drop_portal_phone_devices(
    sessions: tauri::State<'_, PhoneSessions>,
    protocol: Protocol,
    refresh: bool,
) -> CommandResult<Vec<PhoneDevice>> {
    let Protocol::QuickShare = protocol;
    #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
    {
        sessions.devices(refresh)
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    {
        let _ = (sessions, refresh);
        Err(UNSUPPORTED.into())
    }
}

#[tauri::command]
pub async fn drop_portal_phone_offers(
    sessions: tauri::State<'_, PhoneSessions>,
    protocol: Protocol,
) -> CommandResult<Vec<PhoneOffer>> {
    let Protocol::QuickShare = protocol;
    #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
    {
        sessions.offers()
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    {
        let _ = sessions;
        Err(UNSUPPORTED.into())
    }
}

#[tauri::command]
pub async fn drop_portal_phone_answer(
    sessions: tauri::State<'_, PhoneSessions>,
    protocol: Protocol,
    offer_id: String,
    accept: bool,
) -> CommandResult<()> {
    let Protocol::QuickShare = protocol;
    #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
    {
        sessions.answer(&offer_id, accept)
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    {
        let _ = (sessions, offer_id, accept);
        Err(UNSUPPORTED.into())
    }
}

#[tauri::command]
pub async fn drop_portal_phone_send(
    sessions: tauri::State<'_, PhoneSessions>,
    protocol: Protocol,
    key: String,
    paths: Vec<PathBuf>,
) -> CommandResult<String> {
    let Protocol::QuickShare = protocol;
    if paths.is_empty() || paths.iter().any(|path| !path.is_absolute()) {
        return Err("Select files or folders with absolute paths".into());
    }
    #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
    {
        sessions.send(&key, paths)
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    {
        let _ = (sessions, key);
        Err(UNSUPPORTED.into())
    }
}

#[tauri::command]
pub async fn drop_portal_phone_job(
    sessions: tauri::State<'_, PhoneSessions>,
    protocol: Protocol,
    job_id: String,
) -> CommandResult<Option<PhoneJob>> {
    let Protocol::QuickShare = protocol;
    #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
    {
        sessions.job(&job_id)
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    {
        let _ = (sessions, job_id);
        Err(UNSUPPORTED.into())
    }
}

#[tauri::command]
pub async fn drop_portal_phone_received(protocol: Option<Protocol>) -> CommandResult<PathBuf> {
    let _ = protocol;
    #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
    {
        PhoneSessions::received()
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    {
        Err(UNSUPPORTED.into())
    }
}
