//! Desktop commands for explicitly shared Drop Portal offers.

mod discovery;
pub mod media;
pub mod peers;
pub mod phone;
pub mod system_share;

use std::{
    cell::Cell,
    collections::{hash_map::Entry, HashMap, VecDeque},
    fs, io,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use gall_core::drop_portal::{
    offer::{Offer, OfferedEntry},
    secure::{Identity, PairingCode},
    session::{Download, FilePreview, OfferSession, PreparedPreview, RemoteOffer, TextComparison},
};
use serde::Serialize;
use tauri::{ipc::Channel, Manager, State};

use crate::state::AppState;
use peers::{PeerStore, SavedDevice};

type CommandResult<T> = Result<T, String>;

const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
const LIFETIME: Duration = Duration::from_secs(10 * 60);
/// Small files per request burst. Each needs a few hundred bytes of requests.
const WHOLE_FILE_GROUP: usize = 64;
/// Keeps a group about as large as one batch of reads for a large file.
const WHOLE_FILE_GROUP_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Default)]
pub struct OutgoingOffer(Arc<Mutex<Option<ActiveOffer>>>);

struct ActiveOffer {
    recipient: PairingCode,
    cancelled: Arc<AtomicBool>,
}

#[derive(Clone, Default)]
pub struct IncomingTransfers(Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>);

#[derive(Clone, Serialize)]
pub struct DownloadProgress {
    received: u64,
    pausable: bool,
}

#[derive(Serialize)]
pub struct DownloadOutcome {
    completed: bool,
    address: SocketAddr,
}

struct TransferProgress {
    registry: IncomingTransfers,
    id: Option<String>,
    paused: Arc<AtomicBool>,
    channel: Channel<DownloadProgress>,
}

impl IncomingTransfers {
    fn start(
        &self,
        id: Option<String>,
        channel: Channel<DownloadProgress>,
    ) -> io::Result<TransferProgress> {
        let paused = Arc::new(AtomicBool::new(false));
        if let Some(id) = &id {
            if id.is_empty() || id.len() > 128 {
                return Err(io::Error::other("Invalid Drop Portal transfer identifier"));
            }
            match self.0.lock().unwrap().entry(id.clone()) {
                Entry::Vacant(slot) => {
                    slot.insert(paused.clone());
                }
                Entry::Occupied(_) => {
                    return Err(io::Error::other("Drop Portal transfer already active"))
                }
            }
        }
        Ok(TransferProgress {
            registry: self.clone(),
            id,
            paused,
            channel,
        })
    }

    fn pause(&self, id: &str) {
        if let Some(transfer) = self.0.lock().unwrap().get(id) {
            transfer.store(true, Ordering::Relaxed);
        }
    }
}

impl TransferProgress {
    fn paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    fn send(&self, received: u64, pausable: bool) {
        let _ = self.channel.send(DownloadProgress { received, pausable });
    }
}

impl Drop for TransferProgress {
    fn drop(&mut self) {
        if let Some(id) = &self.id {
            self.registry.0.lock().unwrap().remove(id);
        }
    }
}

#[tauri::command]
pub fn drop_portal_pause(transfers: State<'_, IncomingTransfers>, transfer_id: String) {
    transfers.pause(&transfer_id);
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    // JSON numbers cannot round-trip every u64 through JavaScript.
    offer_id: String,
    entries: Vec<OfferedEntry>,
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> CommandResult<T> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

fn identity(root: PathBuf) -> io::Result<Identity> {
    let directory = root.join("drop-portal");
    fs::create_dir_all(&directory)?;
    Identity::open_or_create(&directory)
}

#[tauri::command]
pub async fn drop_portal_code(app: State<'_, AppState>) -> CommandResult<String> {
    let root = app.dirs.local_data.clone();
    blocking(move || Ok(identity(root)?.pairing_code().to_string())).await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartedOffer {
    port: u16,
    expires_in_ms: u64,
}

#[tauri::command]
pub async fn drop_portal_offer(
    app: State<'_, AppState>,
    outgoing: State<'_, OutgoingOffer>,
    recipient: String,
    paths: Vec<PathBuf>,
) -> CommandResult<StartedOffer> {
    let root = app.dirs.local_data.clone();
    let active = outgoing.0.clone();
    blocking(move || {
        let recipient: PairingCode = recipient.parse()?;
        if paths.iter().any(|path| !path.is_absolute()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Offer requires absolute paths",
            ));
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        {
            let mut slot = active.lock().unwrap();
            if slot.is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "A Drop Portal offer is already active",
                ));
            }
            // Reserve the slot before releasing the lock so `drop_portal_cancel` on the UI
            // thread never blocks on recursive filesystem scanning in `Offer::from_selection`.
            *slot = Some(ActiveOffer {
                recipient,
                cancelled: cancelled.clone(),
            });
        }
        struct SlotGuard(Option<Arc<Mutex<Option<ActiveOffer>>>>);
        impl Drop for SlotGuard {
            fn drop(&mut self) {
                if let Some(active) = self.0.take() {
                    *active.lock().unwrap() = None;
                }
            }
        }
        let mut guard = SlotGuard(Some(active.clone()));

        let identity = identity(root)?;
        let offer = Offer::from_selection(&paths)?;
        if cancelled.load(Ordering::Relaxed) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Drop Portal offer cancelled",
            ));
        }
        let offer_id = offer.id();
        let deadline = Instant::now() + LIFETIME;
        let session = OfferSession::bind_nearby(recipient, deadline, offer)?;
        let port = session.local_addr()?.port();
        let worker_cancel = cancelled.clone();
        let worker_active = active.clone();
        std::thread::Builder::new()
            .name("gall-drop-portal".into())
            .spawn(move || {
                let advertisement = discovery::Discovery::advertise(
                    identity.pairing_code(),
                    recipient,
                    offer_id,
                    port,
                )
                .inspect_err(|error| log::debug!("Drop Portal discovery unavailable: {error}"))
                .ok();
                if let Err(error) = session.serve_concurrent(
                    &identity,
                    || worker_cancel.load(Ordering::Relaxed),
                    |error| log::debug!("Drop Portal connection ended: {error}"),
                ) {
                    log::debug!("Drop Portal listener ended: {error}");
                }
                drop(advertisement);
                drop(session);
                *worker_active.lock().unwrap() = None;
            })?;
        guard.0 = None;
        Ok(StartedOffer {
            port,
            expires_in_ms: deadline
                .saturating_duration_since(Instant::now())
                .as_millis() as u64,
        })
    })
    .await
}

#[tauri::command]
pub fn drop_portal_cancel(outgoing: State<'_, OutgoingOffer>) {
    if let Some(active) = outgoing.0.lock().unwrap().as_ref() {
        active.cancelled.store(true, Ordering::Relaxed);
    }
}

#[tauri::command]
pub async fn drop_portal_devices(
    app: State<'_, AppState>,
    store: tauri::AppHandle,
) -> CommandResult<Vec<SavedDevice>> {
    let directory = app.dirs.local_data.join("drop-portal");
    blocking(move || store.state::<PeerStore>().list(&directory)).await
}

#[tauri::command]
pub async fn drop_portal_remember(
    app: State<'_, AppState>,
    store: tauri::AppHandle,
    name: String,
    code: String,
) -> CommandResult<Vec<SavedDevice>> {
    let directory = app.dirs.local_data.join("drop-portal");
    blocking(move || {
        store
            .state::<PeerStore>()
            .remember(&directory, &name, code.parse()?)
    })
    .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgottenDevice {
    devices: Vec<SavedDevice>,
    cancelled_offer: bool,
}

#[tauri::command]
pub async fn drop_portal_forget(
    app: State<'_, AppState>,
    store: tauri::AppHandle,
    code: String,
) -> CommandResult<ForgottenDevice> {
    let directory = app.dirs.local_data.join("drop-portal");
    blocking(move || {
        let code = code.parse()?;
        let devices = store.state::<PeerStore>().forget(&directory, code)?;
        let outgoing = store.state::<OutgoingOffer>();
        let slot = outgoing.0.lock().unwrap();
        let active = slot.as_ref().filter(|active| active.recipient == code);
        if let Some(active) = active {
            active.cancelled.store(true, Ordering::Relaxed);
        }
        Ok(ForgottenDevice {
            devices,
            cancelled_offer: active.is_some(),
        })
    })
    .await
}

fn parse_address(address: &str) -> io::Result<SocketAddr> {
    parse_address_with_scope(address, |name| {
        if_addrs::get_if_addrs()
            .ok()?
            .into_iter()
            .find_map(|interface| {
                (interface.name == name && interface.ip().is_ipv6())
                    .then_some(interface.index)
                    .flatten()
            })
    })
}

fn parse_address_with_scope(
    address: &str,
    interface_index: impl FnOnce(&str) -> Option<u32>,
) -> io::Result<SocketAddr> {
    let invalid = |message| io::Error::new(io::ErrorKind::InvalidInput, message);
    let address = address.trim();
    let socket = if let Ok(socket) = address.parse() {
        socket
    } else {
        let (host, port) = address
            .strip_prefix('[')
            .and_then(|address| address.rsplit_once("]:"))
            .ok_or_else(|| invalid("Enter an IP address and port"))?;
        let (ip, interface) = host
            .rsplit_once('%')
            .ok_or_else(|| invalid("Enter an IP address and port"))?;
        let ip = ip.parse().map_err(|_| invalid("Invalid IPv6 address"))?;
        let port = port.parse().map_err(|_| invalid("Invalid port"))?;
        let scope =
            interface_index(interface).ok_or_else(|| invalid("Unknown local IPv6 interface"))?;
        SocketAddr::V6(std::net::SocketAddrV6::new(ip, port, 0, scope))
    };
    if let SocketAddr::V6(ipv6) = socket {
        if ipv6.ip().is_unicast_link_local() && ipv6.scope_id() == 0 {
            return Err(invalid(
                "Add the receiver’s local network interface to this IPv6 address",
            ));
        }
    }
    Ok(socket)
}

#[tauri::command]
pub async fn drop_portal_manifest(
    app: State<'_, AppState>,
    address: String,
    sender: String,
) -> CommandResult<Manifest> {
    let root = app.dirs.local_data.clone();
    blocking(move || {
        let offer =
            RemoteOffer::connect(&identity(root)?, parse_address(&address)?, sender.parse()?)?;
        Ok(Manifest {
            offer_id: offer.id().to_string(),
            entries: offer.entries().to_vec(),
        })
    })
    .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NearbyOffer {
    address: String,
    manifest: Manifest,
}

impl NearbyOffer {
    fn from_authenticated(address: SocketAddr, offer: RemoteOffer) -> Self {
        Self {
            address: address.to_string(),
            manifest: Manifest {
                offer_id: offer.id().to_string(),
                entries: offer.entries().to_vec(),
            },
        }
    }
}

#[derive(Serialize)]
pub struct SavedNearbyOffer {
    sender: String,
    #[serde(flatten)]
    offer: NearbyOffer,
}

#[tauri::command]
pub async fn drop_portal_find(
    app: State<'_, AppState>,
    sender: String,
) -> CommandResult<NearbyOffer> {
    let root = app.dirs.local_data.clone();
    blocking(move || {
        let identity = identity(root)?;
        let sender = sender.parse()?;
        let (address, offer) = discovery::Discovery::find(identity, sender)?;
        Ok(NearbyOffer::from_authenticated(address, offer))
    })
    .await
}

#[tauri::command]
pub async fn drop_portal_find_saved(
    app: State<'_, AppState>,
    store: tauri::AppHandle,
    sender: Option<String>,
    dismissed_offers: Vec<String>,
) -> CommandResult<Option<SavedNearbyOffer>> {
    let root = app.dirs.local_data.clone();
    blocking(move || {
        let directory = root.join("drop-portal");
        let store = store.state::<PeerStore>();
        let senders: Vec<PairingCode> = store
            .list(&directory)?
            .into_iter()
            .filter(|device| sender.as_ref().is_none_or(|sender| &device.code == sender))
            .filter_map(|device| device.code.parse().ok())
            .collect();
        if senders.is_empty() {
            return Ok(None);
        }
        let ignored: Vec<u64> = dismissed_offers
            .iter()
            .take(32)
            .filter_map(|id| id.parse().ok())
            .collect();
        let result = discovery::Discovery::find_saved(identity(root)?, &senders, &ignored);
        let (sender, address, offer) = match result {
            Ok(offer) => offer,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let sender = sender.to_string();
        // A device can be forgotten from another window while discovery is running.
        if !store
            .list(&directory)?
            .iter()
            .any(|device| device.code == sender)
        {
            return Ok(None);
        }
        Ok(Some(SavedNearbyOffer {
            sender,
            offer: NearbyOffer::from_authenticated(address, offer),
        }))
    })
    .await
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum PortalPreview {
    File(FilePreview),
    Media(media::MediaPreview),
}

#[derive(Serialize)]
pub struct OfferResponse<T> {
    address: SocketAddr,
    value: T,
}

#[tauri::command]
pub async fn drop_portal_preview(
    app: State<'_, AppState>,
    media: State<'_, media::MediaStore>,
    address: String,
    sender: String,
    offer_id: String,
    entry_id: u64,
) -> CommandResult<OfferResponse<PortalPreview>> {
    let root = app.dirs.local_data.clone();
    let media = media.inner().clone();
    blocking(move || {
        let address = parse_address(&address)?;
        let identity = identity(root)?;
        let (address, offer) = connect_expected(&identity, address, &sender, &offer_id)?;
        let value = match offer.prepare_preview(identity, address, entry_id)? {
            PreparedPreview::File(preview) => PortalPreview::File(preview),
            PreparedPreview::Media(source) => PortalPreview::Media(media.open(source)?),
        };
        Ok(OfferResponse { address, value })
    })
    .await
}

#[tauri::command]
pub fn drop_portal_close_preview(media: State<'_, media::MediaStore>, token: String) {
    media.close(&token);
}

#[tauri::command]
pub async fn drop_portal_compare(
    app: State<'_, AppState>,
    address: String,
    sender: String,
    offer_id: String,
    entry_id: u64,
    local: PathBuf,
) -> CommandResult<OfferResponse<TextComparison>> {
    let root = app.dirs.local_data.clone();
    blocking(move || {
        if !local.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Comparison requires an absolute local path",
            ));
        }
        let identity = identity(root)?;
        let (address, mut offer) =
            connect_expected(&identity, parse_address(&address)?, &sender, &offer_id)?;
        Ok(OfferResponse {
            address,
            value: offer.compare_text(entry_id, &local)?,
        })
    })
    .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn drop_portal_download(
    app: State<'_, AppState>,
    transfers: State<'_, IncomingTransfers>,
    transfer_id: Option<String>,
    address: String,
    sender: String,
    offer_id: String,
    entry_id: u64,
    target: PathBuf,
    progress: Channel<DownloadProgress>,
) -> CommandResult<DownloadOutcome> {
    let root = app.dirs.local_data.clone();
    let progress = transfers
        .start(transfer_id, progress)
        .map_err(|error| error.to_string())?;
    blocking(move || {
        if !target.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Download requires an absolute target path",
            ));
        }
        let identity = identity(root.clone())?;
        let cache = root.join("drop-portal-partials");
        let address = parse_address(&address)?;
        let (address, offer) = connect_expected(&identity, address, &sender, &offer_id)?;
        download_files(
            offer,
            &identity,
            address,
            &cache,
            0,
            [(entry_id, target)],
            progress,
        )
    })
    .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn drop_portal_download_many(
    app: State<'_, AppState>,
    transfers: State<'_, IncomingTransfers>,
    transfer_id: Option<String>,
    address: String,
    sender: String,
    offer_id: String,
    entry_ids: Vec<u64>,
    directory: PathBuf,
    progress: Channel<DownloadProgress>,
) -> CommandResult<DownloadOutcome> {
    let root = app.dirs.local_data.clone();
    let progress = transfers
        .start(transfer_id, progress)
        .map_err(|error| error.to_string())?;
    blocking(move || {
        let identity = identity(root.clone())?;
        let cache = root.join("drop-portal-partials");
        let address = parse_address(&address)?;
        let (address, mut offer) = connect_expected(&identity, address, &sender, &offer_id)?;
        let plan = offer.plan_downloads(&identity, address, &directory, &entry_ids)?;
        let verified = plan.verified_bytes();
        let targets = plan.prepare()?;
        download_files(
            offer, &identity, address, &cache, verified, targets, progress,
        )
    })
    .await
}

fn connect_expected(
    identity: &Identity,
    address: SocketAddr,
    sender: &str,
    offer_id: &str,
) -> io::Result<(SocketAddr, RemoteOffer)> {
    let offer_id = offer_id
        .parse()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    let sender = sender.parse()?;
    connect_known_offer(identity, address, sender, offer_id, || {
        discovery::Discovery::find_replacement(identity, sender, offer_id, address)
    })
}

fn connect_known_offer(
    identity: &Identity,
    address: SocketAddr,
    sender: PairingCode,
    offer_id: u64,
    locate: impl FnOnce() -> io::Result<(SocketAddr, RemoteOffer)>,
) -> io::Result<(SocketAddr, RemoteOffer)> {
    let failure = match RemoteOffer::connect(identity, address, sender)
        .and_then(|offer| verify_offer_id(offer, offer_id))
    {
        Ok(offer) => return Ok((address, offer)),
        Err(error) if error.kind() == io::ErrorKind::Interrupted => return Err(error),
        Err(error) => error,
    };
    match locate() {
        Ok((address, offer)) if offer.matches(sender, offer_id) => Ok((address, offer)),
        Ok(_) => Err(failure),
        Err(error) => {
            log::debug!("Drop Portal replacement address unavailable: {error}");
            Err(failure)
        }
    }
}

fn verify_offer_id(offer: RemoteOffer, offer_id: u64) -> io::Result<RemoteOffer> {
    if offer.id() != offer_id {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Drop Portal offer changed",
        ));
    }
    Ok(offer)
}

/// A file still to download: a planned target, or a small file whose group
/// download stopped and that continues on its own.
enum Pending {
    Target(u64, PathBuf),
    Selected(Box<Download>),
}

fn download_files(
    mut offer: RemoteOffer,
    identity: &Identity,
    mut address: SocketAddr,
    cache: &Path,
    verified: u64,
    targets: impl IntoIterator<Item = (u64, PathBuf)>,
    progress: TransferProgress,
) -> io::Result<DownloadOutcome> {
    let checkpoints = gall_core::drop_portal::receive::prepare_checkpoints(cache)
        .inspect_err(|error| log::debug!("Drop Portal checkpoints unavailable: {error}"))
        .is_ok();
    progress.send(verified, false);
    let mut last_update = None::<Instant>;
    let mut completed = verified;
    let mut saved = 0;
    let mut queue: VecDeque<_> = targets
        .into_iter()
        .map(|(entry_id, target)| Pending::Target(entry_id, target))
        .collect();
    let stopped = |saved: usize, error: io::Error| {
        if saved == 0 {
            error
        } else {
            io::Error::new(
                error.kind(),
                format!("Saved {saved} file(s) before the transfer stopped: {error}"),
            )
        }
    };
    loop {
        if progress.paused() {
            return Ok(DownloadOutcome {
                completed: false,
                address,
            });
        }

        // Consecutive small files share one request burst instead of waiting
        // a round trip each. They are too small to need checkpoints.
        let mut bytes = 0;
        let group = queue
            .iter()
            .take(WHOLE_FILE_GROUP)
            .map_while(|pending| match pending {
                Pending::Target(entry_id, _) => offer.whole_file_size(*entry_id),
                _ => None,
            })
            .take_while(|size| {
                bytes += size;
                bytes <= WHOLE_FILE_GROUP_BYTES
            })
            .count();
        if group > 1 {
            let downloads = queue
                .drain(..group)
                .map(|pending| match pending {
                    Pending::Target(entry_id, target) => offer.select(entry_id, target),
                    Pending::Selected(_) => unreachable!("groups hold only planned targets"),
                })
                .collect::<io::Result<Vec<_>>>()
                .map_err(|error| stopped(saved, error))?;
            let unfinished = offer
                .copy_whole_files(downloads, |size| {
                    saved += 1;
                    completed = completed.saturating_add(size);
                    if last_update.is_none_or(|last| last.elapsed() >= PROGRESS_INTERVAL) {
                        progress.send(completed, false);
                        last_update = Some(Instant::now());
                    }
                })
                .map_err(|error| stopped(saved, error))?;
            for download in unfinished.into_iter().rev() {
                queue.push_front(Pending::Selected(Box::new(download)));
            }
            continue;
        }

        let Some(pending) = queue.pop_front() else {
            break;
        };
        let endpoint = Cell::new(address);
        let result = (|| {
            let (download, resumable) = match pending {
                Pending::Selected(download) => (*download, false),
                Pending::Target(entry_id, target) if checkpoints => {
                    match offer.select_resumable(entry_id, target.clone(), cache) {
                        Err(error)
                            if matches!(
                                error.kind(),
                                io::ErrorKind::Unsupported
                                    | io::ErrorKind::PermissionDenied
                                    | io::ErrorKind::StorageFull
                            ) =>
                        {
                            log::debug!("Drop Portal checkpoint unavailable: {error}");
                            (offer.select(entry_id, target)?, false)
                        }
                        result => (result?, true),
                    }
                }
                Pending::Target(entry_id, target) => (offer.select(entry_id, target)?, false),
            };
            if progress.paused() {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Drop Portal transfer paused",
                ));
            }
            progress.send(completed, resumable);
            offer.copy_following_offer(
                identity,
                address,
                download,
                || resumable && progress.paused(),
                |received| {
                    if last_update.is_none_or(|last| last.elapsed() >= PROGRESS_INTERVAL) {
                        progress.send(completed.saturating_add(received), resumable);
                        last_update = Some(Instant::now());
                    }
                },
                |sender, offer_id, previous| {
                    discovery::Discovery::find_replacement(identity, sender, offer_id, previous)
                        .inspect(|(address, _)| endpoint.set(*address))
                        .inspect_err(|error| {
                            log::debug!("Drop Portal replacement address unavailable: {error}")
                        })
                        .ok()
                },
            )
        })();
        if result
            .as_ref()
            .is_err_and(|error| error.kind() == io::ErrorKind::Interrupted)
            && progress.paused()
        {
            return Ok(DownloadOutcome {
                completed: false,
                address: endpoint.get(),
            });
        }
        let (connected, endpoint, size) = result.map_err(|error| stopped(saved, error))?;
        offer = connected;
        address = endpoint;
        completed = completed.saturating_add(size);
        saved += 1;
    }
    progress.send(completed, false);
    Ok(DownloadOutcome {
        completed: true,
        address,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn drop_portal_manual_address_resolves_receiver_local_ipv6_zones() {
        let local = |name: &str| (name == "Wi-Fi").then_some(12);
        assert_eq!(
            parse_address_with_scope(" [fe80::1234%Wi-Fi]:49152 ", local).unwrap(),
            "[fe80::1234%12]:49152".parse().unwrap(),
        );
        assert_eq!(
            parse_address_with_scope("[fe80::1234%12]:49152", |_| None).unwrap(),
            "[fe80::1234%12]:49152".parse().unwrap(),
        );
        for input in [
            "[fe80::1234]:49152",
            "[fe80::1234%0]:49152",
            "[fe80::1234%en0]:49152",
        ] {
            assert!(parse_address_with_scope(input, local).is_err(), "{input}");
        }
        for input in ["192.168.1.10:49152", "[fd00::42]:49152"] {
            assert_eq!(
                parse_address_with_scope(input, local).unwrap(),
                input.parse().unwrap()
            );
        }
    }

    #[test]
    fn connects_to_the_expected_offer_at_a_replacement_address() -> io::Result<()> {
        use std::net::TcpListener;

        let directory = tempfile::tempdir()?;
        let source = directory.path().join("source");
        fs::write(&source, b"nearby")?;
        let sender = Identity::from_key(Identity::generate_key()?)?;
        let receiver = Identity::from_key(Identity::generate_key()?)?;
        let server = OfferSession::bind(
            "127.0.0.1:0".parse().unwrap(),
            receiver.pairing_code(),
            Instant::now() + Duration::from_secs(8),
            Offer::new(1, &[source])?,
        )?;
        let endpoint = server.local_addr()?;
        let stale_listener = TcpListener::bind("127.0.0.1:0")?;
        let stale = stale_listener.local_addr()?;
        drop(stale_listener);
        let cancelled = AtomicBool::new(false);
        thread::scope(|scope| {
            let worker = scope.spawn(|| {
                server.serve_concurrent(&sender, || cancelled.load(Ordering::Relaxed), |_| {})
            });
            let result = (|| {
                let locate = || {
                    RemoteOffer::connect(&receiver, endpoint, sender.pairing_code())
                        .map(|offer| (endpoint, offer))
                };
                assert!(
                    connect_known_offer(&receiver, stale, sender.pairing_code(), 2, locate)
                        .is_err()
                );
                let (address, offer) =
                    connect_known_offer(&receiver, stale, sender.pairing_code(), 1, locate)?;
                assert_eq!(address, endpoint);
                assert_eq!(offer.entries()[0].name, "source");
                Ok(())
            })();
            cancelled.store(true, Ordering::Relaxed);
            worker.join().expect("offer server panicked")?;
            result
        })
    }

    #[test]
    fn pause_request_retains_checkpoint_and_is_scoped_to_its_transfer() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let source = directory.path().join("source");
        let target = directory.path().join("target");
        let cache = directory.path().join("cache");
        fs::write(&source, b"nearby")?;
        let sender = Identity::from_key(Identity::generate_key()?)?;
        let receiver = Identity::from_key(Identity::generate_key()?)?;
        let server = OfferSession::bind(
            "127.0.0.1:0".parse().unwrap(),
            receiver.pairing_code(),
            Instant::now() + Duration::from_secs(8),
            Offer::new(1, &[source])?,
        )?;
        let address = server.local_addr()?;
        let cancelled = AtomicBool::new(false);
        thread::scope(|scope| {
            let worker = scope.spawn(|| {
                server.serve_concurrent(&sender, || cancelled.load(Ordering::Relaxed), |_| {})
            });
            let result = (|| {
                let transfers = IncomingTransfers::default();
                let unrelated =
                    transfers.start(Some("other-transfer".into()), Channel::new(|_| Ok(())))?;
                let pausing = transfers.clone();
                let channel = Channel::new(move |message| {
                    let event: serde_json::Value = message.deserialize()?;
                    if event["pausable"] == true && event["received"].as_u64().unwrap_or(0) > 0 {
                        pausing.pause("test-transfer");
                    }
                    Ok(())
                });
                let progress = transfers.start(Some("test-transfer".into()), channel)?;
                let offer = RemoteOffer::connect(&receiver, address, sender.pairing_code())?;
                let entry_id = offer.entries()[0].entry_id;
                assert!(
                    !download_files(
                        offer,
                        &receiver,
                        address,
                        &cache,
                        0,
                        [(entry_id, target.clone())],
                        progress
                    )?
                    .completed
                );
                assert!(!target.exists());
                assert!(!unrelated.paused());

                let progress =
                    transfers.start(Some("test-transfer".into()), Channel::new(|_| Ok(())))?;
                let offer = RemoteOffer::connect(&receiver, address, sender.pairing_code())?;
                assert!(
                    download_files(
                        offer,
                        &receiver,
                        address,
                        &cache,
                        0,
                        [(entry_id, target.clone())],
                        progress
                    )?
                    .completed
                );
                assert_eq!(fs::read(&target)?, b"nearby");
                Ok(())
            })();
            cancelled.store(true, Ordering::Relaxed);
            worker.join().expect("offer server panicked")?;
            result
        })
    }
}
