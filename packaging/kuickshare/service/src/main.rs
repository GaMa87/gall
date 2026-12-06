//! Quick Share service for Gall on Windows, macOS and Linux: one program, so all three
//! platforms exchange files with Android phones the same way, with nothing to install.
//!
//! Gall starts this program on demand and talks to it over stdin and stdout, one JSON object
//! per line. It owns the protocol (mDNS advertisement and discovery, UKEY2, payload
//! transfer) through KuickShare's `rqs_lib` and nothing else: it opens no window and keeps
//! no settings of its own. It ends when Gall closes its stdin.
//!
//! Commands (Gall to service): `configure`, `visible`, `scan`, `send`, `answer`, `cancel`.
//! Events (service to Gall): `ready`, `device`, `lost`, `transfer`, `error`.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use rqs_lib::{
    DeviceType, EndpointInfo, OutboundPayload, RQS, SendInfo, TransferState, Visibility,
    WifiCredentials, WifiLink,
    channel::{ChannelMessage, Message, TransferAction, TransferKind},
    hdl::info::TransferPayload,
};
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::{broadcast, mpsc},
};

#[cfg(target_os = "linux")]
mod wifi_linux;
#[cfg(target_os = "macos")]
mod wifi_macos;
#[cfg(windows)]
mod wifi_windows;

// KuickShare's NetworkManager client reports through `crate::requirements`.
#[cfg(target_os = "linux")]
pub(crate) use wifi_linux::requirements;

/// Minimum interval between repeated progress-only transfer events for the same transfer.
const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(60);

/// Every platform joins the network the phone brings up (`wifi_windows`, `wifi_linux`,
/// `wifi_macos`); other systems keep the data on the channel it started on.
#[cfg_attr(any(windows, target_os = "linux", target_os = "macos"), allow(dead_code))]
struct NoAccessPoint;

fn wifi_link() -> Arc<dyn WifiLink> {
    #[cfg(windows)]
    return Arc::new(wifi_windows::NativeWifiLink::new());
    #[cfg(target_os = "linux")]
    return Arc::new(wifi_linux::NetworkManagerLink::new());
    #[cfg(target_os = "macos")]
    return Arc::new(wifi_macos::NetworkSetupLink::new());
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    return Arc::new(NoAccessPoint);
}

#[cfg_attr(any(windows, target_os = "linux", target_os = "macos"), allow(dead_code))]
type Pending<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

impl WifiLink for NoAccessPoint {
    fn host(&self, _: u16, _: Option<bool>) -> Pending<'_, std::io::Result<WifiCredentials>> {
        Box::pin(async { Err(std::io::Error::other("no access point on this platform")) })
    }

    fn join<'a>(&'a self, _: &'a WifiCredentials) -> Pending<'a, std::io::Result<std::net::Ipv4Addr>> {
        Box::pin(async { Err(std::io::Error::other("cannot join a network on this platform")) })
    }

    fn release(&self) -> Pending<'_, ()> {
        Box::pin(async {})
    }
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(tag = "cmd", rename_all = "lowercase")]
enum Command {
    Configure {
        name: String,
        download_dir: Option<PathBuf>,
        port: Option<u32>,
    },
    Visible {
        on: bool,
    },
    Scan {
        #[serde(default = "default_true")]
        mdns: bool,
        #[serde(default = "default_true")]
        ble: bool,
    },
    Send {
        id: String,
        files: Vec<PathBuf>,
    },
    Answer {
        id: String,
        accept: bool,
    },
    Cancel {
        id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "ev", rename_all = "lowercase")]
enum Event {
    Ready {
        name: String,
        port: u32,
    },
    Device {
        id: String,
        name: String,
        ip: String,
        port: String,
        transport: &'static str,
        device_type: &'static str,
    },
    Lost {
        id: String,
    },
    Transfer {
        id: String,
        kind: &'static str,
        state: String,
        device: String,
        pin: String,
        files: Vec<String>,
        total_bytes: u64,
        ack_bytes: u64,
        saved_paths: Vec<String>,
    },
    Error {
        message: String,
    },
}

fn emit(out: &mpsc::UnboundedSender<Event>, event: Event) {
    let _ = out.send(event);
}

/// Ends a send that never reached the library, so Gall does not wait for it.
fn send_failed(out: &mpsc::UnboundedSender<Event>, id: String) {
    emit(
        out,
        Event::Transfer {
            id,
            kind: "outbound",
            state: "Failed".into(),
            device: String::new(),
            pin: String::new(),
            files: Vec::new(),
            total_bytes: 0,
            ack_bytes: 0,
            saved_paths: Vec::new(),
        },
    );
}

fn device_type(kind: &Option<DeviceType>) -> &'static str {
    match kind {
        Some(DeviceType::Phone) => "phone",
        Some(DeviceType::Tablet) => "tablet",
        Some(DeviceType::Laptop) => "laptop",
        _ => "unknown",
    }
}

fn endpoint_key(endpoint_id: [u8; 4]) -> String {
    if endpoint_id.iter().all(u8::is_ascii_graphic) {
        let text: String = endpoint_id.iter().map(|b| char::from(*b)).collect();
        format!("ep:{text}")
    } else {
        let mut hex = String::with_capacity(11);
        hex.push_str("ep:");
        for b in endpoint_id {
            use std::fmt::Write as _;
            let _ = write!(&mut hex, "{b:02x}");
        }
        hex
    }
}

#[derive(Clone)]
struct DeviceEntry {
    key: String,
    lan: Option<EndpointInfo>,
    ble: Option<EndpointInfo>,
    name: Option<String>,
    device_type: Option<DeviceType>,
}

impl DeviceEntry {
    fn display_name(&self) -> Option<String> {
        if let Some(name) = &self.name
            && !name.is_empty()
        {
            return Some(name.clone());
        }
        if self.ble.is_some() {
            return Some(match self.device_type {
                Some(DeviceType::Tablet) => "Android tablet".to_owned(),
                Some(DeviceType::Laptop) => "Nearby computer".to_owned(),
                _ => "Android phone".to_owned(),
            });
        }
        None
    }

    fn to_event(&self) -> Option<Event> {
        let name = self.display_name()?;
        let (ip, port, transport) = if let Some(lan) = &self.lan {
            (
                lan.ip.clone().unwrap_or_default(),
                lan.port.clone().unwrap_or_default(),
                "lan",
            )
        } else if self.ble.is_some() {
            (String::new(), String::new(), "ble")
        } else {
            return None;
        };
        Some(Event::Device {
            id: self.key.clone(),
            name,
            ip,
            port,
            transport,
            device_type: device_type(&self.device_type),
        })
    }

    fn send_target(&self) -> Option<(String, String, String)> {
        let name = self.name.clone().unwrap_or_default();
        if let Some(lan) = &self.lan
            && let (Some(ip), Some(port)) = (&lan.ip, &lan.port)
        {
            return Some((lan.id.clone(), format!("{ip}:{port}"), name));
        }
        if let Some(ble) = &self.ble {
            return Some((ble.id.clone(), ":".to_owned(), name));
        }
        None
    }
}

/// Merges mDNS (LAN) and BLE sightings of the same phone by shared 4-byte `endpoint_id` (and by
/// non-empty display name when an advertisement lacks an endpoint id, such as DCT), always
/// preserving the best known display name and preferring the fast LAN route over BLE.
#[derive(Default)]
struct DeviceRegistry {
    entries: HashMap<String, DeviceEntry>,
}

impl DeviceRegistry {
    fn apply(&mut self, endpoint: EndpointInfo) -> Vec<Event> {
        if endpoint.present == Some(false) {
            return self.remove(&endpoint);
        }
        let is_lan = endpoint.ip.is_some() && endpoint.port.is_some();
        let is_ble = endpoint.ble.is_some();
        if !is_lan && !is_ble {
            return Vec::new();
        }
        let incoming_name = endpoint
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let canonical = endpoint
            .endpoint_id
            .map(endpoint_key)
            .unwrap_or_else(|| endpoint.id.clone());

        let mut events = Vec::new();
        // Merge with an existing entry carrying the same non-empty display name (for example a
        // DCT BLE entry whose synthetic id differs from the real mDNS endpoint id).
        let target_key = if self.entries.contains_key(&canonical) {
            canonical.clone()
        } else if let Some(ref name) = incoming_name
            && let Some(existing_key) = self
                .entries
                .iter()
                .find(|(_, e)| e.name.as_deref() == Some(name.as_str()))
                .map(|(k, _)| k.clone())
        {
            if is_lan && endpoint.endpoint_id.is_some() && existing_key != canonical {
                // Promote to the real endpoint_id key so future BLE sightings merge by id.
                if let Some(mut old) = self.entries.remove(&existing_key) {
                    events.push(Event::Lost { id: existing_key });
                    old.key = canonical.clone();
                    self.entries.insert(canonical.clone(), old);
                }
                canonical.clone()
            } else {
                existing_key
            }
        } else {
            canonical.clone()
        };

        let entry = self.entries.entry(target_key.clone()).or_insert_with(|| DeviceEntry {
            key: target_key,
            lan: None,
            ble: None,
            name: None,
            device_type: None,
        });
        if is_lan {
            entry.lan = Some(endpoint.clone());
        } else {
            entry.ble = Some(endpoint.clone());
        }
        if let Some(name) = incoming_name {
            entry.name = Some(name);
        }
        if let Some(dt) = endpoint.rtype
            && (dt != DeviceType::Unknown || entry.device_type.is_none())
        {
            entry.device_type = Some(dt);
        }
        if let Some(ev) = entry.to_event() {
            events.push(ev);
        }
        events
    }

    fn remove(&mut self, endpoint: &EndpointInfo) -> Vec<Event> {
        let key = endpoint
            .endpoint_id
            .map(endpoint_key)
            .filter(|k| self.entries.contains_key(k))
            .or_else(|| {
                self.entries
                    .iter()
                    .find(|(_, e)| {
                        e.lan.as_ref().is_some_and(|l| l.id == endpoint.id)
                            || e.ble.as_ref().is_some_and(|b| b.id == endpoint.id)
                    })
                    .map(|(k, _)| k.clone())
            });
        let Some(key) = key else {
            return Vec::new();
        };
        let is_ble = endpoint.ble.is_some() || endpoint.id.starts_with("ble:");
        let mut remove_entry = false;
        let mut updated = None;
        if let Some(entry) = self.entries.get_mut(&key) {
            if is_ble {
                if entry.ble.as_ref().is_some_and(|b| b.id == endpoint.id)
                    || endpoint.endpoint_id.is_some()
                {
                    entry.ble = None;
                }
            } else if entry.lan.as_ref().is_some_and(|l| l.id == endpoint.id)
                || endpoint.endpoint_id.is_some()
            {
                entry.lan = None;
            }
            if entry.lan.is_none() && entry.ble.is_none() {
                remove_entry = true;
            } else {
                updated = entry.to_event();
            }
        }
        if remove_entry {
            self.entries.remove(&key);
            vec![Event::Lost { id: key }]
        } else {
            updated.into_iter().collect()
        }
    }

    fn resolve_send(&self, id: &str) -> Option<(String, String, String)> {
        self.entries
            .get(id)
            .or_else(|| {
                self.entries.values().find(|e| {
                    e.lan.as_ref().is_some_and(|l| l.id == id)
                        || e.ble.as_ref().is_some_and(|b| b.id == id)
                })
            })
            .and_then(DeviceEntry::send_target)
    }
}

/// Maps internal library transfer ids (e.g. `192.168.1.5:43210` or `ble:DJOP`) back to the stable
/// device id exposed to Gall (e.g. `ep:DJOP`) and vice versa for cancellations.
#[derive(Default)]
struct RouteMap {
    internal_to_public: HashMap<String, String>,
    public_to_internal: HashMap<String, String>,
}

impl RouteMap {
    fn register(&mut self, public_id: String, internal_id: String) {
        if let Some(old_internal) = self
            .public_to_internal
            .insert(public_id.clone(), internal_id.clone())
        {
            self.internal_to_public.remove(&old_internal);
        }
        self.internal_to_public.insert(internal_id, public_id);
    }

    fn public_for(&self, internal_id: &str) -> String {
        self.internal_to_public
            .get(internal_id)
            .cloned()
            .unwrap_or_else(|| internal_id.to_owned())
    }

    fn internal_for(&self, public_id: &str) -> String {
        self.public_to_internal
            .get(public_id)
            .cloned()
            .unwrap_or_else(|| public_id.to_owned())
    }

    fn finish(&mut self, internal_id: &str) {
        if let Some(public_id) = self.internal_to_public.remove(internal_id)
            && self
                .public_to_internal
                .get(&public_id)
                .is_some_and(|id| id == internal_id)
        {
            self.public_to_internal.remove(&public_id);
        }
    }
}

struct LastTransfer {
    state: String,
    pin: String,
    emitted_at: Instant,
}

#[derive(Default)]
struct TransferThrottle {
    seen: HashMap<String, LastTransfer>,
}

impl TransferThrottle {
    /// Returns `(emit, include_files)`: state transitions, PIN updates and completion always pass
    /// immediately; intermediate byte progress updates are throttled and omit static filenames.
    fn check(
        &mut self,
        id: &str,
        state: &str,
        pin: &str,
        total_bytes: u64,
        ack_bytes: u64,
        now: Instant,
    ) -> (bool, bool) {
        let terminal = matches!(
            state,
            "Finished" | "Rejected" | "Cancelled" | "Disconnected" | "Failed"
        );
        if terminal {
            self.seen.remove(id);
            return (true, true);
        }
        let progress_only = matches!(state, "SendingFiles" | "ReceivingFiles");
        let completed_bytes = total_bytes > 0 && ack_bytes >= total_bytes;
        if let Some(prev) = self.seen.get_mut(id) {
            let changed = prev.state != state || prev.pin != pin;
            if !changed && progress_only && !completed_bytes {
                if now.saturating_duration_since(prev.emitted_at) < PROGRESS_EMIT_INTERVAL {
                    return (false, false);
                }
                prev.emitted_at = now;
                return (true, false);
            }
            prev.state = state.to_owned();
            prev.pin = pin.to_owned();
            prev.emitted_at = now;
            return (true, true);
        }
        self.seen.insert(
            id.to_owned(),
            LastTransfer {
                state: state.to_owned(),
                pin: pin.to_owned(),
                emitted_at: now,
            },
        );
        (true, true)
    }
}

fn forward_transfer(
    out: &mpsc::UnboundedSender<Event>,
    routes: &Mutex<RouteMap>,
    throttle: &mut TransferThrottle,
    message: ChannelMessage,
) {
    let Message::Client(client) = message.msg else {
        return;
    };
    let Some(state) = client.state else {
        return;
    };
    let state_name = format!("{state:?}");
    let terminal = matches!(
        state,
        TransferState::Finished
            | TransferState::Rejected
            | TransferState::Cancelled
            | TransferState::Disconnected
    );
    let public_id = {
        let mut map = routes.lock().unwrap();
        let id = match client.kind {
            TransferKind::Outbound => map.public_for(&message.id),
            TransferKind::Inbound => message.id.clone(),
        };
        if terminal && matches!(client.kind, TransferKind::Outbound) {
            map.finish(&message.id);
        }
        id
    };
    let metadata = client.metadata;
    let pin = metadata
        .as_ref()
        .and_then(|m| m.pin_code.clone())
        .unwrap_or_default();
    let total_bytes = metadata.as_ref().map_or(0, |m| m.total_bytes);
    let ack_bytes = metadata.as_ref().map_or(0, |m| m.ack_bytes);
    let (should_emit, include_files) = throttle.check(
        &public_id,
        &state_name,
        &pin,
        total_bytes,
        ack_bytes,
        Instant::now(),
    );
    if !should_emit {
        return;
    }
    let files = if include_files {
        match metadata.as_ref().and_then(|m| m.payload.as_ref()) {
            Some(TransferPayload::Files(names)) => names.clone(),
            _ => Vec::new(),
        }
    } else {
        Vec::new()
    };
    emit(
        out,
        Event::Transfer {
            id: public_id,
            kind: match client.kind {
                TransferKind::Inbound => "inbound",
                TransferKind::Outbound => "outbound",
            },
            state: state_name,
            device: metadata
                .as_ref()
                .and_then(|m| m.source.as_ref())
                .map(|source| source.name.clone())
                .unwrap_or_default(),
            pin,
            files,
            total_bytes,
            ack_bytes,
            saved_paths: metadata.map(|m| m.saved_paths).unwrap_or_default(),
        },
    );
}

#[tokio::main]
async fn main() -> Result<(), anyhow::Error> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "warn".into()),
        )
        .init();

    let (out, mut events) = mpsc::unbounded_channel::<Event>();
    tokio::spawn(async move {
        let mut stdout = tokio::io::stdout();
        let mut buf = Vec::with_capacity(4096);
        while let Some(first) = events.recv().await {
            buf.clear();
            if serde_json::to_writer(&mut buf, &first).is_ok() {
                buf.push(b'\n');
            }
            // Drain any immediately queued events before flushing once.
            while let Ok(next) = events.try_recv() {
                if serde_json::to_writer(&mut buf, &next).is_ok() {
                    buf.push(b'\n');
                }
                if buf.len() >= 64 * 1024 {
                    break;
                }
            }
            if !buf.is_empty()
                && (stdout.write_all(&buf).await.is_err() || stdout.flush().await.is_err())
            {
                break;
            }
        }
    });

    // Not visible until Gall asks: a phone sees this computer only while the user is in the
    // receive view.
    let mut rqs = RQS::new(Visibility::Invisible, None, None, None);
    let mut pending = Some(());
    let (devices, _) = broadcast::channel::<EndpointInfo>(128);
    let mut send_queue: Option<mpsc::Sender<SendInfo>> = None;
    let registry: Arc<Mutex<DeviceRegistry>> = Arc::default();
    let routes: Arc<Mutex<RouteMap>> = Arc::default();
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let link = wifi_link();

    while let Ok(Some(line)) = lines.next_line().await {
        let command = match serde_json::from_str::<Command>(&line) {
            Ok(command) => command,
            Err(error) => {
                emit(
                    &out,
                    Event::Error {
                        message: format!("unknown command: {error}"),
                    },
                );
                continue;
            }
        };
        match command {
            Command::Configure {
                name,
                download_dir,
                port,
            } => {
                if pending.take().is_none() {
                    emit(
                        &out,
                        Event::Error {
                            message: "already configured".into(),
                        },
                    );
                    continue;
                }
                rqs = RQS::new(Visibility::Invisible, port, download_dir, Some(name.clone()));
                match rqs.run().await {
                    Ok((queue, _)) => {
                        send_queue = Some(queue);
                        rqs.set_wifi_link(Some(link.clone()));
                    }
                    Err(error) => {
                        emit(
                            &out,
                            Event::Error {
                                message: format!("could not start Quick Share: {error}"),
                            },
                        );
                        eprintln!("could not start Quick Share: {error}");
                        // Let the writer task deliver the event first.
                        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                        std::process::exit(2);
                    }
                }
                if let Err(error) = rqs.discovery(devices.clone()) {
                    emit(
                        &out,
                        Event::Error {
                            message: format!("could not start discovery: {error}"),
                        },
                    );
                }
                let mut found = devices.subscribe();
                let (found_out, reg) = (out.clone(), registry.clone());
                tokio::spawn(async move {
                    loop {
                        match found.recv().await {
                            Ok(endpoint) => {
                                let updates = reg.lock().unwrap().apply(endpoint);
                                for ev in updates {
                                    emit(&found_out, ev);
                                }
                            }
                            Err(broadcast::error::RecvError::Lagged(_)) => {}
                            Err(broadcast::error::RecvError::Closed) => break,
                        }
                    }
                });
                let mut messages = rqs.message_sender.subscribe();
                let (transfer_out, transfer_routes) = (out.clone(), routes.clone());
                tokio::spawn(async move {
                    let mut throttle = TransferThrottle::default();
                    loop {
                        match messages.recv().await {
                            Ok(message) => {
                                forward_transfer(&transfer_out, &transfer_routes, &mut throttle, message)
                            }
                            Err(broadcast::error::RecvError::Lagged(_)) => {}
                            Err(broadcast::error::RecvError::Closed) => break,
                        }
                    }
                });
                emit(
                    &out,
                    Event::Ready {
                        name,
                        port: rqs.port_number.unwrap_or_default(),
                    },
                );
            }
            Command::Visible { on } => {
                rqs.change_visibility(if on {
                    Visibility::Visible
                } else {
                    Visibility::Invisible
                });
            }
            Command::Scan { mdns, ble } => {
                if pending.is_none() {
                    if mdns && let Err(error) = rqs.restart_mdns_discovery(devices.clone()) {
                        emit(
                            &out,
                            Event::Error {
                                message: format!("could not search again: {error}"),
                            },
                        );
                    }
                    if ble {
                        let _ = rqs.scan_ble(devices.clone());
                    }
                }
            }
            Command::Send { id, files } => {
                let target = registry.lock().unwrap().resolve_send(&id);
                let (Some(queue), Some((internal_id, addr, name))) = (&send_queue, target) else {
                    send_failed(&out, id);
                    continue;
                };
                routes
                    .lock()
                    .unwrap()
                    .register(id.clone(), internal_id.clone());
                let files = files
                    .into_iter()
                    .filter_map(|path| path.into_os_string().into_string().ok())
                    .collect();
                let info = SendInfo {
                    id: internal_id.clone(),
                    name,
                    addr,
                    ob: OutboundPayload::Files(files),
                };
                if queue.send(info).await.is_err() {
                    routes.lock().unwrap().finish(&internal_id);
                    send_failed(&out, id);
                }
            }
            Command::Answer { id, accept } => {
                let action = if accept {
                    TransferAction::ConsentAccept
                } else {
                    TransferAction::ConsentDecline
                };
                let _ = rqs.message_sender.send(ChannelMessage {
                    id,
                    msg: Message::Lib { action },
                });
            }
            Command::Cancel { id } => {
                let internal_id = routes.lock().unwrap().internal_for(&id);
                let _ = rqs.message_sender.send(ChannelMessage {
                    id: internal_id,
                    msg: Message::Lib {
                        action: TransferAction::TransferCancel,
                    },
                });
            }
        }
    }
    // Gall closed its end: stop advertising so the phone stops listing this computer.
    rqs.stop().await;
    // A transfer cut short by the stop may still be on the phone's hotspot.
    link.release().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rqs_lib::BleTarget;

    fn ble_ep(eid: [u8; 4], name: &str) -> EndpointInfo {
        let target = BleTarget { endpoint_id: eid };
        let id = target.id();
        EndpointInfo {
            fullname: format!("{id}._ble"),
            id,
            endpoint_id: Some(eid),
            name: Some(name.to_owned()),
            ip: None,
            port: None,
            rtype: Some(DeviceType::Phone),
            present: Some(true),
            ble: Some(target),
        }
    }

    fn lan_ep(eid: [u8; 4], ip: &str, port: &str, name: &str) -> EndpointInfo {
        EndpointInfo {
            fullname: format!("{ip}:{port}._tcp.local."),
            id: format!("{ip}:{port}"),
            endpoint_id: Some(eid),
            name: Some(name.to_owned()),
            ip: Some(ip.to_owned()),
            port: Some(port.to_owned()),
            rtype: Some(DeviceType::Phone),
            present: Some(true),
            ble: None,
        }
    }

    #[test]
    fn merges_ble_and_lan_by_endpoint_id_preferring_lan_and_real_name() {
        let mut reg = DeviceRegistry::default();
        // BLE hidden name arrives first -> shown as Android phone over BLE.
        let evs = reg.apply(ble_ep(*b"DJOP", ""));
        assert_eq!(evs.len(), 1);
        assert!(matches!(
            &evs[0],
            Event::Device { id, name, transport, .. }
            if id == "ep:DJOP" && name == "Android phone" && *transport == "ble"
        ));

        // mDNS resolves the same endpoint_id -> upgrades name AND route in-place!
        let evs = reg.apply(lan_ep(*b"DJOP", "192.168.1.5", "4000", "Matej S24"));
        assert_eq!(evs.len(), 1);
        assert!(matches!(
            &evs[0],
            Event::Device { id, name, transport, ip, port, .. }
            if id == "ep:DJOP" && name == "Matej S24" && *transport == "lan" && ip == "192.168.1.5" && port == "4000"
        ));

        // Subsequent hidden BLE sighting must NOT overwrite the real name or LAN route.
        let evs = reg.apply(ble_ep(*b"DJOP", ""));
        assert!(matches!(
            &evs[0],
            Event::Device { id, name, transport, .. }
            if id == "ep:DJOP" && name == "Matej S24" && *transport == "lan"
        ));

        // Send chooses the LAN address, not BLE.
        assert_eq!(
            reg.resolve_send("ep:DJOP"),
            Some(("192.168.1.5:4000".into(), "192.168.1.5:4000".into(), "Matej S24".into()))
        );

        // BLE disappears -> device stays available over LAN.
        let mut lost_ble = ble_ep(*b"DJOP", "");
        lost_ble.present = Some(false);
        let evs = reg.apply(lost_ble);
        assert!(matches!(
            &evs[0],
            Event::Device { id, name, transport, .. }
            if id == "ep:DJOP" && name == "Matej S24" && *transport == "lan"
        ));

        // LAN disappears -> now emits Lost.
        let mut lost_lan = lan_ep(*b"DJOP", "192.168.1.5", "4000", "Matej S24");
        lost_lan.present = Some(false);
        assert_eq!(reg.apply(lost_lan), vec![Event::Lost { id: "ep:DJOP".into() }]);
    }

    #[test]
    fn throttles_intermediate_progress_but_delivers_transitions_and_completion() {
        let mut throttle = TransferThrottle::default();
        let t0 = Instant::now();
        assert_eq!(throttle.check("a", "SendingFiles", "", 1000, 100, t0), (true, true));
        // 10 ms later: suppressed.
        assert_eq!(
            throttle.check("a", "SendingFiles", "", 1000, 200, t0 + Duration::from_millis(10)),
            (false, false)
        );
        // 70 ms later: emitted without redundant filenames.
        assert_eq!(
            throttle.check("a", "SendingFiles", "", 1000, 300, t0 + Duration::from_millis(70)),
            (true, false)
        );
        // 100% bytes always passes immediately.
        assert_eq!(
            throttle.check("a", "SendingFiles", "", 1000, 1000, t0 + Duration::from_millis(80)),
            (true, true)
        );
        // Terminal state always passes immediately.
        assert_eq!(
            throttle.check("a", "Finished", "", 1000, 1000, t0 + Duration::from_millis(81)),
            (true, true)
        );
    }
}
