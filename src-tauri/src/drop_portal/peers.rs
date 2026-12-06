//! Locally confirmed Drop Portal devices. The stored codes pin public keys.

use std::{
    fs::File,
    io::{self, Read, Write},
    path::Path,
    sync::Mutex,
};

use gall_core::drop_portal::secure::PairingCode;
use serde::{Deserialize, Serialize};

const MAX_DEVICES: usize = 128;
const MAX_STORE_BYTES: u64 = 128 * 1024;
const FILE_NAME: &str = "devices.json";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SavedDevice {
    pub name: String,
    pub code: String,
}

#[derive(Default)]
pub struct PeerStore(Mutex<()>);

impl PeerStore {
    pub(super) fn list(&self, directory: &Path) -> io::Result<Vec<SavedDevice>> {
        let _guard = self.guard()?;
        load(directory)
    }

    pub(super) fn remember(
        &self,
        directory: &Path,
        name: &str,
        code: PairingCode,
    ) -> io::Result<Vec<SavedDevice>> {
        let _guard = self.guard()?;
        let name = name.trim();
        if name.is_empty() || name.len() > 80 || name.chars().any(char::is_control) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid Drop Portal device name",
            ));
        }
        let code = code.to_string();
        let mut devices = load(directory)?;
        if let Some(device) = devices.iter_mut().find(|device| device.code == code) {
            device.name = name.to_owned();
        } else {
            if devices.len() >= MAX_DEVICES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Too many saved Drop Portal devices",
                ));
            }
            devices.push(SavedDevice {
                name: name.to_owned(),
                code,
            });
        }
        devices.sort_by(|left, right| (&left.name, &left.code).cmp(&(&right.name, &right.code)));
        store(directory, &devices)?;
        Ok(devices)
    }

    pub(super) fn forget(
        &self,
        directory: &Path,
        code: PairingCode,
    ) -> io::Result<Vec<SavedDevice>> {
        let _guard = self.guard()?;
        let mut devices = load(directory)?;
        let before = devices.len();
        let code = code.to_string();
        devices.retain(|device| device.code != code);
        if devices.len() != before {
            store(directory, &devices)?;
        }
        Ok(devices)
    }

    fn guard(&self) -> io::Result<std::sync::MutexGuard<'_, ()>> {
        self.0
            .lock()
            .map_err(|_| io::Error::other("Drop Portal device store is unavailable"))
    }
}

fn load(directory: &Path) -> io::Result<Vec<SavedDevice>> {
    let file = match File::open(directory.join(FILE_NAME)) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(MAX_STORE_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_STORE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Drop Portal device store is too large",
        ));
    }
    let devices: Vec<SavedDevice> = serde_json::from_slice(&bytes)?;
    if devices.len() > MAX_DEVICES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Too many saved Drop Portal devices",
        ));
    }
    Ok(devices)
}

fn store(directory: &Path, devices: &[SavedDevice]) -> io::Result<()> {
    std::fs::create_dir_all(directory)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(&serde_json::to_vec(devices)?)?;
    file.as_file().sync_all()?;
    file.persist(directory.join(FILE_NAME))
        .map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gall_core::drop_portal::secure::Identity;

    #[test]
    fn remembers_renames_and_forgets_the_same_device() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let code = Identity::from_key(Identity::generate_key()?)?.pairing_code();
        let store = PeerStore::default();
        assert!(store.list(directory.path())?.is_empty());
        store.remember(directory.path(), "Laptop", code)?;

        let restarted = PeerStore::default();
        let devices = restarted.remember(directory.path(), "MacBook", code)?;
        assert_eq!(
            devices,
            [SavedDevice {
                name: "MacBook".into(),
                code: code.to_string()
            }]
        );
        assert!(restarted.forget(directory.path(), code)?.is_empty());
        assert!(store.list(directory.path())?.is_empty());
        Ok(())
    }

    #[test]
    fn preserves_an_unreadable_store() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join(FILE_NAME);
        std::fs::write(&path, "broken")?;
        let code = Identity::from_key(Identity::generate_key()?)?.pairing_code();
        assert!(PeerStore::default()
            .remember(directory.path(), "Laptop", code)
            .is_err());
        assert_eq!(std::fs::read_to_string(path)?, "broken");
        Ok(())
    }
}
