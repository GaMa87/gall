//! Phones that KDE Connect mounts over sshfs (`kdeconnect@<ip>:/` at
//! `/run/user/<uid>/<device id>`). The phone shows its whole file tree there, three
//! folders above its storage, so the drive takes the phone's name and opens at the
//! folders the phone announces, as Dolphin does.

/// A mounted phone: its paired name and the folders to open, the internal storage first.
#[cfg(target_os = "linux")]
#[derive(Debug, Default, PartialEq)]
pub(super) struct Phone {
    pub name: String,
    /// `(path, name)` below the mount; the name is the phone's ("SD card"), or empty.
    pub folders: Vec<(String, String)>,
}

/// The phone behind a FUSE mount of `dev` at `mount`, `None` for any other mount.
/// The running KDE Connect daemon answers first (name and announced folders); without it
/// the name comes from its `trusted_devices` and the folder is the usual internal storage.
#[cfg(target_os = "linux")]
pub(super) fn phone(dev: &str, mount: &str) -> Option<Phone> {
    if !dev.starts_with("kdeconnect@") {
        return None;
    }
    let id = mount.rsplit('/').next().unwrap_or(mount);
    let (name, folders) = bus::query(id);
    let name = name
        .or_else(|| config_name(id))
        .unwrap_or_else(|| id.to_string());
    let mut folders = folders_below(mount, folders);
    if folders.is_empty() {
        let storage = format!("{mount}/storage/emulated/0");
        if std::path::Path::new(&storage).is_dir() {
            folders.push((storage, String::new()));
        }
    }
    Some(Phone { name, folders })
}

/// The announced folders that lie below `mount`, the internal storage first and the
/// rest by path (the daemon's map has no order).
#[cfg(any(target_os = "linux", test))]
fn folders_below(mount: &str, folders: Vec<(String, String)>) -> Vec<(String, String)> {
    let prefix = format!("{}/", mount.trim_end_matches('/'));
    let mut out: Vec<(String, String)> = folders
        .into_iter()
        .map(|(path, name)| (path.trim_end_matches('/').to_string(), name))
        .filter(|(path, _)| path.starts_with(&prefix))
        .collect();
    out.sort_by(|a, b| {
        let internal = |p: &str| !p.ends_with("/storage/emulated/0");
        (internal(&a.0), &a.0).cmp(&(internal(&b.0), &b.0))
    });
    out.dedup_by(|a, b| a.0 == b.0);
    out
}

/// The paired name in KDE Connect's `trusted_devices`, native or Flatpak.
#[cfg(target_os = "linux")]
fn config_name(id: &str) -> Option<String> {
    let native = dirs::config_dir().map(|c| c.join("kdeconnect/trusted_devices"));
    let flatpak = dirs::home_dir()
        .map(|h| h.join(".var/app/org.kde.kdeconnect/config/kdeconnect/trusted_devices"));
    [native, flatpak]
        .into_iter()
        .flatten()
        .filter_map(|p| std::fs::read_to_string(p).ok())
        .find_map(|text| device_name(&text, id))
}

/// The `name=` of the `[id]` group in KDE Connect's `trusted_devices` (INI).
#[cfg(any(target_os = "linux", test))]
fn device_name(text: &str, id: &str) -> Option<String> {
    let mut in_group = false;
    for line in text.lines().map(str::trim) {
        if let Some(group) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            in_group = group == id;
        } else if in_group {
            if let Some(name) = line.strip_prefix("name=") {
                let name = name.trim();
                return (!name.is_empty()).then(|| name.to_string());
            }
        }
    }
    None
}

/// The KDE Connect daemon on the session bus (`org.kde.kdeconnect`). Asked only while a
/// phone is mounted, on the drive-listing worker thread.
#[cfg(target_os = "linux")]
mod bus {
    use std::collections::HashMap;
    use std::time::Duration;
    use zbus::{connection, fdo::DBusProxy, proxy, Connection, OwnedVariant, Proxy, Variant};

    const SERVICE: &str = "org.kde.kdeconnect";

    async fn proxy(
        c: &Connection,
        path: String,
        interface: &'static str,
    ) -> Option<Proxy<'static>> {
        proxy::Builder::new(c)
            .destination(SERVICE)
            .path(path)
            .interface(interface)
            .cache_properties(proxy::CacheProperties::No)
            .build()
            .await
            .ok()
    }

    /// The device's name and its announced `(path, name)` folders; nothing when the daemon
    /// does not run. It is never started for this: a call would activate it over D-Bus.
    pub(super) fn query(id: &str) -> (Option<String>, Vec<(String, String)>) {
        zbus::block_on(ask(id)).unwrap_or_default()
    }

    async fn ask(id: &str) -> Option<(Option<String>, Vec<(String, String)>)> {
        // A short timeout: a busy daemon must not hold up the drive list.
        let c = connection::Builder::session()
            .method_timeout(Duration::from_secs(2))
            .build()
            .await
            .ok()?;
        let bus = DBusProxy::new(&c).await.ok()?;
        if !bus.name_has_owner(SERVICE.try_into().ok()?).await.ok()? {
            return None;
        }
        let path = format!("/modules/kdeconnect/devices/{id}");
        let name = match proxy(&c, path.clone(), "org.kde.kdeconnect.device").await {
            Some(p) => p.get_property::<String>("name").await.ok(),
            None => None,
        }
        .filter(|n| !n.trim().is_empty());
        let folders =
            match proxy(&c, format!("{path}/sftp"), "org.kde.kdeconnect.device.sftp").await {
                Some(p) => p
                    .call::<_, _, HashMap<String, OwnedVariant>>("getDirectories", &())
                    .await
                    .unwrap_or_default(),
                None => HashMap::new(),
            };
        let folders = folders
            .into_iter()
            .filter_map(|(path, name)| match &*name {
                Variant::Str(s) => Some((path, s.to_string())),
                _ => None,
            })
            .collect();
        Some((name, folders))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_paired_name() {
        let text = "[a1b2]\nname=Tablet\ntype=tablet\n\n[373de2e713ad4d6b8734a274b2dbe288]\n\
                    certificate=-----BEGIN\nname=Pixel 7 Pro\ntype=phone\n";
        assert_eq!(
            device_name(text, "373de2e713ad4d6b8734a274b2dbe288").as_deref(),
            Some("Pixel 7 Pro")
        );
        assert_eq!(device_name(text, "a1b2").as_deref(), Some("Tablet"));
        assert_eq!(device_name(text, "missing"), None);
        assert_eq!(device_name("[x]\nname=\n", "x"), None);
    }

    #[test]
    fn internal_storage_comes_first_and_foreign_paths_are_dropped() {
        let m = "/run/user/1000/abc";
        let got = folders_below(
            m,
            vec![
                (format!("{m}/storage/1234-ABCD"), "SD card".into()),
                (
                    format!("{m}/storage/emulated/0/"),
                    "Internal shared storage".into(),
                ),
                ("/somewhere/else".into(), "Other".into()),
                (m.into(), "Root".into()),
                (format!("{m}/storage/emulated/0"), "Duplicate".into()),
            ],
        );
        assert_eq!(
            got,
            vec![
                (
                    format!("{m}/storage/emulated/0"),
                    "Internal shared storage".to_string()
                ),
                (format!("{m}/storage/1234-ABCD"), "SD card".to_string()),
            ]
        );
    }
}
