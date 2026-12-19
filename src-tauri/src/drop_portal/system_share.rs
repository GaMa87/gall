//! Native share surfaces owned by macOS and Windows.

use std::path::PathBuf;

use serde::Serialize;

use super::CommandResult;

#[tauri::command]
pub async fn drop_portal_system_share(
    window: tauri::WebviewWindow,
    paths: Vec<PathBuf>,
) -> CommandResult<()> {
    #[cfg(any(target_os = "macos", windows))]
    {
        if paths.is_empty() || paths.iter().any(|path| !path.is_absolute()) {
            return Err("Select files or folders with absolute paths".into());
        }
        let items = tauri::async_runtime::spawn_blocking(move || platform::prepare(paths))
            .await
            .map_err(|error| error.to_string())??;
        let (reply, mut result) = tauri::async_runtime::channel(1);
        let target = window.clone();
        window
            .run_on_main_thread(move || {
                let _ = reply.try_send(platform::show(&target, items));
            })
            .map_err(|error| error.to_string())?;
        result.recv().await.ok_or("The sharing window was closed")?
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (window, paths);
        Err("System sharing is unavailable on this platform".into())
    }
}

#[tauri::command]
pub fn drop_portal_system_received() -> CommandResult<PathBuf> {
    #[cfg(target_os = "macos")]
    return dirs::download_dir().ok_or_else(|| "The Downloads folder is unavailable".into());

    #[cfg(not(target_os = "macos"))]
    Err("The system manages the location of received files".into())
}

/// Who may send to this Mac with AirDrop: `everyone`, `contacts` or `off`. Android phones
/// with Quick Share for AirDrop reach the Mac only while it accepts everyone. `name` is how
/// phones list the Mac, AirDrop and Quick Share alike: the computer name.
#[derive(Serialize)]
pub struct AirDropStatus {
    discoverable: &'static str,
    name: Option<String>,
}

#[tauri::command]
pub async fn drop_portal_airdrop_status() -> CommandResult<AirDropStatus> {
    #[cfg(target_os = "macos")]
    {
        tauri::async_runtime::spawn_blocking(|| {
            let output = std::process::Command::new("/usr/bin/defaults")
                .args(["read", "com.apple.sharingd", "DiscoverableMode"])
                .output()
                .map_err(|error| error.to_string())?;
            // An unset key means the default, contacts only.
            let mode = String::from_utf8_lossy(&output.stdout);
            Ok(AirDropStatus {
                discoverable: discoverable_mode(output.status.success().then_some(mode.trim())),
                name: platform::computer_name_cached(),
            })
        })
        .await
        .map_err(|error| error.to_string())?
    }
    #[cfg(not(target_os = "macos"))]
    Err("AirDrop is only available on macOS".into())
}

/// Files AirDrop saved to Downloads since `since_ms` (milliseconds since the Unix epoch),
/// newest first. AirDrop marks what it receives with a quarantine record from `sharingd`.
#[tauri::command]
pub async fn drop_portal_airdrop_received(since_ms: u64) -> CommandResult<Vec<PathBuf>> {
    #[cfg(target_os = "macos")]
    {
        let folder =
            dirs::download_dir().ok_or_else(|| "The Downloads folder is unavailable".to_owned())?;
        tauri::async_runtime::spawn_blocking(move || platform::airdrop_received(&folder, since_ms))
            .await
            .map_err(|error| error.to_string())?
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = since_ms;
        Err("AirDrop is only available on macOS".into())
    }
}

/// Opens Finder's AirDrop window, where the user lets everyone send to this Mac.
#[tauri::command]
pub fn drop_portal_open_airdrop() -> CommandResult<()> {
    #[cfg(target_os = "macos")]
    {
        gall_core::util::cmdline::spawn(
            &[
                "/usr/bin/open".to_owned(),
                "/System/Library/CoreServices/Finder.app/Contents/Applications/AirDrop.app"
                    .to_owned(),
            ],
            None,
        )
        .map_err(|error| error.to_string())
    }
    #[cfg(not(target_os = "macos"))]
    Err("AirDrop is only available on macOS".into())
}

#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn discoverable_mode(value: Option<&str>) -> &'static str {
    match value {
        Some("Everyone") => "everyone",
        Some("Off") => "off",
        _ => "contacts",
    }
}

/// Whether a `com.apple.quarantine` value (`flags;time;agent;id`) was written by AirDrop.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn received_by_airdrop(quarantine: &[u8]) -> bool {
    quarantine.split(|&byte| byte == b';').nth(2) == Some(b"sharingd")
}

#[cfg(target_os = "macos")]
mod platform {
    use std::{
        ffi::CString,
        os::unix::ffi::OsStrExt,
        path::PathBuf,
        ptr::NonNull,
        sync::Mutex,
        time::{Duration, Instant, SystemTime},
    };

    use objc2_app_kit::{NSSharingService, NSSharingServiceNameSendViaAirDrop};
    use objc2_foundation::{NSArray, NSURL};

    use super::CommandResult;
    use gall_core::util::sync::LockExt;

    const COMPUTER_NAME_TTL: Duration = Duration::from_secs(60);

    static COMPUTER_NAME_CACHE: Mutex<Option<(Instant, Option<String>)>> = Mutex::new(None);
    static RECEIVED_CACHE: Mutex<Option<(PathBuf, u64, SystemTime, Vec<PathBuf>)>> =
        Mutex::new(None);

    /// Reads the Mac's computer name via `scutil`, cached for 60 s so the AirDrop poll does not
    /// fork a subprocess on every tick.
    pub(super) fn computer_name_cached() -> Option<String> {
        {
            let guard = COMPUTER_NAME_CACHE.locked();
            if let Some((at, ref name)) = *guard {
                if at.elapsed() < COMPUTER_NAME_TTL {
                    return name.clone();
                }
            }
        }
        let name = std::process::Command::new("/usr/sbin/scutil")
            .args(["--get", "ComputerName"])
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
            .filter(|name| !name.is_empty());
        {
            let mut guard = COMPUTER_NAME_CACHE.locked();
            *guard = Some((Instant::now(), name.clone()));
        }
        name
    }

    pub(super) fn airdrop_received(
        folder: &std::path::Path,
        since_ms: u64,
    ) -> CommandResult<Vec<PathBuf>> {
        let dir_mtime = std::fs::metadata(folder)
            .ok()
            .and_then(|meta| meta.modified().ok());
        if let Some(mtime) = dir_mtime {
            {
                let guard = RECEIVED_CACHE.locked();
                if let Some((ref cached_folder, cached_since, cached_mtime, ref files)) = *guard {
                    if cached_folder == folder && cached_since == since_ms && cached_mtime == mtime
                    {
                        return Ok(files.clone());
                    }
                }
            }
        }
        let since = std::time::UNIX_EPOCH + std::time::Duration::from_millis(since_ms);
        let mut found = Vec::new();
        for entry in std::fs::read_dir(folder).map_err(|error| error.to_string())? {
            let Ok(entry) = entry else { continue };
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            let Ok(created) = metadata.created().or_else(|_| metadata.modified()) else {
                continue;
            };
            if created < since {
                continue;
            }
            let path = entry.path();
            if quarantine(&path).is_some_and(|value| super::received_by_airdrop(&value)) {
                found.push((created, path));
            }
        }
        found.sort_by_key(|(created, _)| std::cmp::Reverse(*created));
        let result: Vec<PathBuf> = found.into_iter().take(64).map(|(_, path)| path).collect();
        if let Some(mtime) = dir_mtime {
            {
                let mut guard = RECEIVED_CACHE.locked();
                *guard = Some((folder.to_path_buf(), since_ms, mtime, result.clone()));
            }
        }
        Ok(result)
    }

    fn quarantine(path: &std::path::Path) -> Option<Vec<u8>> {
        let path = CString::new(path.as_os_str().as_bytes()).ok()?;
        let mut value = vec![0u8; 256];
        // SAFETY: both strings are NUL terminated and the buffer holds `value.len()` bytes.
        let read = unsafe {
            libc::getxattr(
                path.as_ptr(),
                c"com.apple.quarantine".as_ptr(),
                value.as_mut_ptr().cast(),
                value.len(),
                0,
                libc::XATTR_NOFOLLOW,
            )
        };
        let read = usize::try_from(read).ok()?;
        value.truncate(read);
        Some(value)
    }

    pub(super) fn prepare(paths: Vec<PathBuf>) -> CommandResult<Vec<(CString, bool)>> {
        paths
            .into_iter()
            .map(|path| {
                let metadata = path.metadata().map_err(|error| error.to_string())?;
                if !metadata.is_file() && !metadata.is_dir() {
                    return Err("AirDrop requires regular files or folders".into());
                }
                let native_path =
                    CString::new(path.as_os_str().as_bytes()).map_err(|error| error.to_string())?;
                Ok((native_path, metadata.is_dir()))
            })
            .collect()
    }

    pub(super) fn show(
        _window: &tauri::WebviewWindow,
        items: Vec<(CString, bool)>,
    ) -> CommandResult<()> {
        // AppKit runs on the main thread. Each filesystem representation is NUL terminated
        // and NSURL copies it before returning.
        let urls: Vec<_> = items
            .iter()
            // SAFETY: see above: main thread, NUL-terminated paths that outlive the call.
            .map(|(path, is_dir)| unsafe {
                NSURL::fileURLWithFileSystemRepresentation_isDirectory_relativeToURL(
                    NonNull::new(path.as_ptr().cast_mut()).expect("CString has a pointer"),
                    *is_dir,
                    None,
                )
            })
            .collect();
        let array = NSArray::from_retained_slice(&urls);
        // NSURL conforms to NSPasteboardWriting, as required by NSSharingService.
        // SAFETY: AppKit on the main thread with retained objects (see above).
        unsafe {
            let service = NSSharingService::sharingServiceNamed(NSSharingServiceNameSendViaAirDrop)
                .ok_or("AirDrop is unavailable")?;
            let items = array.cast_unchecked();
            if !service.canPerformWithItems(Some(items)) {
                return Err("AirDrop cannot share these items".into());
            }
            service.performWithItems(items);
        }
        Ok(())
    }
}

#[cfg(windows)]
mod platform {
    use std::{
        cell::RefCell,
        collections::HashMap,
        os::windows::ffi::OsStrExt,
        path::PathBuf,
        sync::{Arc, OnceLock},
    };

    use windows::{
        core::{factory, AgileReference, Interface, HSTRING},
        ApplicationModel::DataTransfer::{DataRequestedEventArgs, DataTransferManager},
        Foundation::TypedEventHandler,
        Storage::{IStorageItem, StorageFile, StorageFolder},
        Win32::{
            System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
            UI::Shell::IDataTransferManagerInterop,
        },
    };
    use windows_collections::IIterable;

    use super::CommandResult;

    struct ShareRequest {
        manager: DataTransferManager,
        token: i64,
    }

    impl Drop for ShareRequest {
        fn drop(&mut self) {
            let _ = self.manager.RemoveDataRequested(self.token);
        }
    }

    thread_local! {
        static PENDING: RefCell<HashMap<isize, Option<ShareRequest>>> = RefCell::new(HashMap::new());
    }

    pub(super) fn prepare(paths: Vec<PathBuf>) -> CommandResult<Vec<AgileReference<IStorageItem>>> {
        struct Apartment;
        impl Drop for Apartment {
            fn drop(&mut self) {
                // Balances successful WinRT initialization on this worker thread.
                // SAFETY: balances the successful RoInitialize below on the same thread.
                unsafe { RoUninitialize() };
            }
        }

        // Storage items are resolved off the UI thread and can be sent between apartments.
        // SAFETY: WinRT setup for this worker thread, balanced by `Apartment`.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|error| error.to_string())?;
        let _apartment = Apartment;
        paths
            .into_iter()
            .map(|path| {
                let path =
                    gall_core::nav::path::canonicalize(&path).map_err(|error| error.to_string())?;
                let metadata = path.metadata().map_err(|error| error.to_string())?;
                let path = HSTRING::from_wide(&path.as_os_str().encode_wide().collect::<Vec<_>>());
                let item = if metadata.is_file() {
                    StorageFile::GetFileFromPathAsync(&path)
                        .and_then(|op| op.join())
                        .and_then(|file| file.cast())
                } else if metadata.is_dir() {
                    StorageFolder::GetFolderFromPathAsync(&path)
                        .and_then(|op| op.join())
                        .and_then(|folder| folder.cast())
                } else {
                    return Err("Windows sharing requires regular files or folders".into());
                };
                item.and_then(|item| AgileReference::new(&item))
                    .map_err(|error| error.to_string())
            })
            .collect()
    }

    pub(super) fn show(
        window: &tauri::WebviewWindow,
        items: Vec<AgileReference<IStorageItem>>,
    ) -> CommandResult<()> {
        let hwnd = window.hwnd().map_err(|error| error.to_string())?;
        let interop = factory::<DataTransferManager, IDataTransferManagerInterop>()
            .map_err(|error| error.to_string())?;
        // Use the window's manager, not GetForCurrentView, which requires a UWP CoreWindow.
        // SAFETY: `hwnd` is the live top-level window of this webview.
        let manager: DataTransferManager =
            unsafe { interop.GetForWindow(hwnd) }.map_err(|error| error.to_string())?;
        let id = hwnd.0 as isize;
        let previous = PENDING.with_borrow_mut(|pending| pending.insert(id, None));
        if previous.is_none() {
            window.on_window_event(move |event| {
                if matches!(event, tauri::WindowEvent::Destroyed) {
                    let request = PENDING.with_borrow_mut(|pending| pending.remove(&id));
                    drop(request);
                }
            });
        }
        drop(previous);
        let registration = Arc::new(OnceLock::new());
        let callback_registration = registration.clone();
        let handler = TypedEventHandler::<DataTransferManager, DataRequestedEventArgs>::new(
            move |sender, args| {
                if let (Some(manager), Some(&token)) =
                    (sender.as_ref(), callback_registration.get())
                {
                    let _ = manager.RemoveDataRequested(token);
                }
                let request = args.ok()?.Request()?;
                let data = request.Data()?;
                data.Properties()?.SetTitle(&HSTRING::from("Gall"))?;
                let storage = items
                    .iter()
                    .map(|item| item.resolve().map(Some))
                    .collect::<windows::core::Result<Vec<_>>>()
                    .map(IIterable::<IStorageItem>::from);
                if let Err(error) = storage.and_then(|storage| data.SetStorageItems(&storage, true))
                {
                    request.FailWithDisplayText(&HSTRING::from(error.to_string()))?;
                }
                Ok(())
            },
        );
        let token = manager
            .DataRequested(&handler)
            .map_err(|error| error.to_string())?;
        let _ = registration.set(token);
        // The system can request the items asynchronously after this call returns.
        let request = ShareRequest { manager, token };
        // SAFETY: `hwnd` is the live window that `manager` was obtained for.
        unsafe { interop.ShowShareUIForWindow(hwnd) }.map_err(|error| error.to_string())?;
        PENDING.with_borrow_mut(|pending| pending.insert(id, Some(request)));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{discoverable_mode, received_by_airdrop};

    #[test]
    fn airdrop_receipts_carry_a_sharingd_quarantine() {
        assert!(received_by_airdrop(
            b"0081;6b15429f;sharingd;081B8F55-4FF8-46F0-A9F9-92E8CAD96E25"
        ));
        assert!(!received_by_airdrop(b"0083;6b15429f;Safari;1A2B"));
        assert!(!received_by_airdrop(b"0081;6b15429f"));
    }

    #[test]
    fn airdrop_discoverability_reads_the_sharingd_setting() {
        assert_eq!(discoverable_mode(Some("Everyone")), "everyone");
        assert_eq!(discoverable_mode(Some("Contacts Only")), "contacts");
        assert_eq!(discoverable_mode(Some("Off")), "off");
        assert_eq!(discoverable_mode(None), "contacts");
    }
}
