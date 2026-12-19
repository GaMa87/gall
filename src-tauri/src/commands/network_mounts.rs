//! Commands: GVFS / KIO-Fuse network mounts.

use super::*;

#[cfg(target_os = "linux")]
pub(crate) enum KioMountError {
    Unavailable,
    UnsupportedProtocol(String),
    Failed(String),
}

#[cfg(target_os = "linux")]
impl KioMountError {
    pub(crate) fn detail(&self) -> Option<&str> {
        match self {
            Self::Unavailable => None,
            Self::UnsupportedProtocol(msg) | Self::Failed(msg) => Some(msg.as_str()),
        }
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn classify_kio_dbus_error(err: &zbus::Error) -> KioMountError {
    match err {
        zbus::Error::MethodError(name, msg, _) => {
            let err_name = name.as_str();
            let detail = msg
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(err_name)
                .to_string();
            if matches!(
                err_name,
                "org.freedesktop.DBus.Error.ServiceUnknown"
                    | "org.freedesktop.DBus.Error.NameHasNoOwner"
                    | "org.freedesktop.DBus.Error.AccessDenied"
                    | "org.freedesktop.DBus.Error.Spawn.ExecFailed"
                    | "org.freedesktop.DBus.Error.Spawn.FileInvalid"
                    | "org.freedesktop.DBus.Error.Spawn.ChildExited"
                    | "org.freedesktop.DBus.Error.Spawn.ChildSignaled"
            ) {
                return KioMountError::Unavailable;
            }
            if matches!(
                err_name,
                "org.freedesktop.DBus.Error.NoReply" | "org.freedesktop.DBus.Error.Timeout"
            ) {
                return KioMountError::Failed("kio-fuse did not answer within 60 s".into());
            }
            let lower = detail.to_ascii_lowercase();
            if err_name.ends_with("UnsupportedProtocol")
                || lower.contains("unsupported protocol")
                || lower.contains("unknown protocol")
                || lower.contains("cannot create io-slave")
                || lower.contains("protocol not supported")
            {
                return KioMountError::UnsupportedProtocol(detail);
            }
            KioMountError::Failed(detail)
        }
        zbus::Error::InputOutput(io) if io.kind() == std::io::ErrorKind::TimedOut => {
            KioMountError::Failed("kio-fuse did not answer within 60 s".into())
        }
        zbus::Error::InputOutput(_) | zbus::Error::Address(_) | zbus::Error::Handshake(_) => {
            KioMountError::Unavailable
        }
        other => KioMountError::Failed(other.to_string()),
    }
}

#[cfg(target_os = "linux")]
pub(crate) async fn mount_via_kio_fuse(uri: &str) -> std::result::Result<String, KioMountError> {
    let kio_uri = gall_core::fs::gvfs::kio_fuse_uri_for(uri);
    let connection = zbus::connection::Builder::session()
        .method_timeout(std::time::Duration::from_secs(60))
        .build()
        .await
        .map_err(|_| KioMountError::Unavailable)?;
    let proxy = zbus::Proxy::new(
        &connection,
        "org.kde.KIOFuse",
        "/org/kde/KIOFuse",
        "org.kde.KIOFuse.VFS",
    )
    .await
    .map_err(|_| KioMountError::Unavailable)?;
    match proxy.call::<_, _, String>("mountUrl", &(kio_uri,)).await {
        Ok(local_path) => {
            let trimmed = local_path.trim();
            let normalized = if trimmed.len() > 1 {
                trimmed.trim_end_matches('/')
            } else {
                trimmed
            };
            if normalized.is_empty() || !Path::new(normalized).is_absolute() {
                Err(KioMountError::Failed(
                    "kio-fuse returned an invalid mount path".into(),
                ))
            } else {
                Ok(normalized.to_string())
            }
        }
        Err(err) => Err(classify_kio_dbus_error(&err)),
    }
}

#[tauri::command]
pub async fn gvfs_network_mounts() -> R<Vec<gall_core::fs::gvfs::NetworkMount>> {
    tauri::async_runtime::spawn_blocking(gall_core::fs::gvfs::list_network_mounts)
        .await
        .map_err(e)
}

#[tauri::command]
pub async fn connect_server(uri: String) -> R<Option<String>> {
    let valid = gall_core::fs::gvfs::validate_connect_uri(&uri).map_err(e)?;
    #[cfg(target_os = "linux")]
    {
        use gall_core::fs::gvfs::{
            connect_server_gvfs, format_connect_error, is_kde_desktop, preferred_connect_backend,
            register_kio_fuse_mount, ConnectBackend, GioConnectError,
        };
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        let is_kde = is_kde_desktop(&desktop);
        match preferred_connect_backend(&desktop) {
            ConnectBackend::KioFuse => match mount_via_kio_fuse(&valid).await {
                Ok(local_path) => {
                    register_kio_fuse_mount(&valid, &local_path);
                    Ok(Some(local_path))
                }
                Err(
                    kio_err @ (KioMountError::Unavailable | KioMountError::UnsupportedProtocol(_)),
                ) => {
                    let uri_for_gvfs = valid.clone();
                    let gio_res = tauri::async_runtime::spawn_blocking(move || {
                        connect_server_gvfs(&uri_for_gvfs)
                    })
                    .await
                    .map_err(e)?;
                    match gio_res {
                        Ok(mount_path) => Ok(mount_path),
                        Err(gio_err) => Err(format_connect_error(
                            &valid,
                            Some(&gio_err),
                            kio_err.detail(),
                            is_kde,
                        )),
                    }
                }
                Err(kio_err @ KioMountError::Failed(_)) => {
                    Err(format_connect_error(&valid, None, kio_err.detail(), is_kde))
                }
            },
            ConnectBackend::Gvfs => {
                let uri_for_gvfs = valid.clone();
                let gio_res = tauri::async_runtime::spawn_blocking(move || {
                    connect_server_gvfs(&uri_for_gvfs)
                })
                .await
                .map_err(e)?;
                match gio_res {
                    Ok(mount_path) => Ok(mount_path),
                    Err(
                        gio_err @ (GioConnectError::Unavailable(_)
                        | GioConnectError::SchemeUnsupported(_)
                        | GioConnectError::NfsMissingExport(_)),
                    ) => match mount_via_kio_fuse(&valid).await {
                        Ok(local_path) => {
                            register_kio_fuse_mount(&valid, &local_path);
                            Ok(Some(local_path))
                        }
                        Err(kio_err) => Err(format_connect_error(
                            &valid,
                            Some(&gio_err),
                            kio_err.detail(),
                            is_kde,
                        )),
                    },
                    Err(gio_err) => Err(format_connect_error(&valid, Some(&gio_err), None, is_kde)),
                }
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = valid;
        Err("Network server mounts are only supported on Linux".into())
    }
}

#[tauri::command]
pub async fn gvfs_unmount(app: AppHandle, target: String) -> R<()> {
    off_main(app, move |state| {
        let p = Path::new(&target);
        let released = if p.is_absolute() {
            state.watcher.release_under(p)
        } else {
            Vec::new()
        };
        let res = gall_core::fs::gvfs::disconnect_mount(&target).map_err(e);
        if !released.is_empty() {
            state.watcher.resume(&released);
        }
        res
    })
    .await
}
