//! Quick Share for Android on Windows, macOS and Linux through the bundled `gall-quickshare`
//! service.
//!
//! The service is a separate GPL program (see `scripts/build-quickshare.ps1` and
//! `scripts/build-quickshare.sh`) built on KuickShare's protocol library. Gall embeds it,
//! starts it on demand and exchanges one JSON object per line over its stdin and stdout.
//! Nothing has to be installed or enabled: the service advertises this computer over mDNS
//! while the receive view is open and finds phones the same way.

#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use crossbeam_channel as chan;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::{async_runtime, Emitter};

use super::{
    CommandResult, PhoneDevice, PhoneFile, PhoneJob, PhoneOffer, PhoneProgress, PhoneStatus,
    Protocol,
};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(windows)]
const EXECUTABLE_NAME: &str = "gall-quickshare.exe";
#[cfg(not(windows))]
const EXECUTABLE_NAME: &str = "gall-quickshare";
const START_TIMEOUT: Duration = Duration::from_secs(10);
// The service searches continuously over mDNS (every 20 s) and runs bounded BLE windows (15-20 s).
// Space out manual refreshes so we do not churn mDNS or poke BLE while a window is still active.
const MDNS_SCAN_INTERVAL: Duration = Duration::from_secs(20);
const BLE_SCAN_INTERVAL: Duration = Duration::from_secs(16);
const DEFAULT_SERVICE_LOG: &str = "warn,rqs_lib::hdl::outbound=info,rqs_lib::hdl::inbound=info,rqs_lib::upgrade=info,rqs_lib::hdl::ble_scan=info,rqs_lib::hdl::ble_send=info,rqs_lib::manager=info";
pub(super) const PREFIX: &str = "quickshare:";
pub(super) const PHONE_EVENT_NAME: &str = "drop-portal-phone";

#[cfg(gall_bundled_quickshare)]
const EXECUTABLE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/gall-quickshare.bin"));
#[cfg(not(gall_bundled_quickshare))]
const EXECUTABLE: &[u8] = &[];

#[cfg(gall_bundled_quickshare)]
const NOTICES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/quickshare-licenses.txt"));
#[cfg(not(gall_bundled_quickshare))]
const NOTICES: &[u8] = &[];

#[cfg(gall_bundled_quickshare)]
const STAMP: &str = env!("GALL_QUICKSHARE_STAMP");
#[cfg(not(gall_bundled_quickshare))]
const STAMP: &str = "";

pub(super) fn available() -> bool {
    !EXECUTABLE.is_empty()
}

type EventSink = Arc<dyn Fn(PhoneEvent) + Send + Sync>;

#[derive(Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(super) enum PhoneEvent {
    Devices {
        protocol: Protocol,
        devices: Vec<PhoneDevice>,
    },
    Offers {
        protocol: Protocol,
        offers: Vec<PhoneOffer>,
    },
    Job {
        protocol: Protocol,
        job: PhoneJob,
    },
    Error {
        protocol: Protocol,
        message: String,
    },
}

#[derive(Deserialize)]
#[serde(tag = "ev", rename_all = "lowercase")]
enum Event {
    Ready {
        name: String,
    },
    Device {
        id: String,
        name: String,
        #[serde(default)]
        transport: String,
    },
    Lost {
        id: String,
    },
    Transfer {
        id: String,
        kind: String,
        state: String,
        #[serde(default)]
        device: String,
        #[serde(default)]
        pin: String,
        #[serde(default)]
        files: Vec<String>,
        #[serde(default)]
        total_bytes: u64,
        #[serde(default)]
        ack_bytes: u64,
        #[serde(default)]
        saved_paths: Vec<PathBuf>,
    },
    Error {
        message: String,
    },
}

#[derive(Default)]
struct Cache {
    alias: Option<String>,
    failure: Option<String>,
    devices: HashMap<String, PhoneDevice>,
    device_lan: HashMap<String, bool>,
    offers: HashMap<String, PhoneOffer>,
    jobs: HashMap<String, PhoneJob>,
    receipts: HashMap<String, PhoneJob>,
    last_mdns_scan: Option<Instant>,
    last_ble_scan: Option<Instant>,
}

struct Running {
    child: Child,
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    cache: Arc<Mutex<Cache>>,
}

impl Running {
    fn alive(&mut self) -> bool {
        self.child.try_wait().is_ok_and(|status| status.is_none())
    }

    fn stop(mut self) {
        // The service ends by itself when its stdin closes; kill it if it is stuck.
        drop(self.stdin.lock().map(|mut stdin| stdin.take()));
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if !self.child.try_wait().is_ok_and(|status| status.is_none()) {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Default)]
pub struct PhoneSessions {
    state: Mutex<State>,
    startup: async_runtime::Mutex<()>,
}

#[derive(Default)]
struct State {
    closing: bool,
    running: Option<Running>,
}

fn write_command(stdin: &Mutex<Option<ChildStdin>>, value: serde_json::Value) -> CommandResult<()> {
    let mut stdin = stdin.lock().map_err(|error| error.to_string())?;
    let stdin = stdin
        .as_mut()
        .ok_or_else(|| "Quick Share stopped. Try again".to_owned())?;
    writeln!(stdin, "{value}")
        .and_then(|()| stdin.flush())
        .map_err(|_| "Quick Share stopped. Try again".to_owned())
}

#[cfg(windows)]
fn host_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_default()
}

/// The name shown in Sharing settings, as AirDrop shows it.
#[cfg(target_os = "macos")]
fn host_name() -> String {
    std::process::Command::new("/usr/sbin/scutil")
        .args(["--get", "ComputerName"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
        .unwrap_or_default()
}

#[cfg(target_os = "linux")]
fn host_name() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default()
}

/// `Gall-<computer>`, the same on every platform.
fn computer_name() -> String {
    let host = host_name();
    let host = host.trim();
    let name = if host.is_empty() {
        "Gall".to_owned()
    } else {
        format!("Gall-{host}")
    };
    // Quick Share advertises up to 64 bytes.
    name[..name.floor_char_boundary(64)].trim_end().to_owned()
}

fn text_of(files: &[String]) -> Vec<PhoneFile> {
    files
        .iter()
        .enumerate()
        .map(|(index, name)| PhoneFile {
            id: index.to_string(),
            name: name.clone(),
            size: None,
        })
        .collect()
}

fn running_job(id: &str) -> PhoneJob {
    PhoneJob {
        id: id.into(),
        state: "running".into(),
        error: None,
        pin: None,
        progress: None,
        saved_paths: Vec::new(),
    }
}

fn update_job(
    job: &mut PhoneJob,
    state: &str,
    pin: &str,
    total: u64,
    acked: u64,
    saved: &[PathBuf],
) -> bool {
    if job.state != "running" {
        return false;
    }
    if !pin.is_empty() {
        job.pin = Some(pin.into());
    }
    match state {
        "Finished" => {
            job.saved_paths = saved
                .iter()
                .filter(|path| path.is_absolute())
                .cloned()
                .collect();
            job.state = "done".into();
            true
        }
        "Rejected" | "Cancelled" | "Disconnected" | "Failed" => {
            job.state = "failed".into();
            job.error = Some(state.into());
            true
        }
        "SendingFiles" | "ReceivingFiles" if total > 0 => {
            job.progress = Some(PhoneProgress {
                file: String::new(),
                done: acked.min(total),
                size: total,
            });
            true
        }
        _ => !pin.is_empty(),
    }
}

fn is_generic_name(name: &str) -> bool {
    matches!(name, "Android phone" | "Android tablet" | "Nearby computer")
}

fn apply(cache: &mut Cache, event: Event) -> Option<PhoneEvent> {
    match event {
        Event::Ready { name } => {
            cache.alias = Some(name);
            None
        }
        Event::Error { message } => {
            cache.failure = Some(message.clone());
            Some(PhoneEvent::Error {
                protocol: Protocol::QuickShare,
                message,
            })
        }
        Event::Device {
            id,
            name,
            transport,
        } => {
            let incoming_lan =
                transport == "lan" || (!id.starts_with("ble:") && transport != "ble");
            // Never let a slower BLE sighting overwrite an existing LAN entry of the same name.
            if !incoming_lan
                && !is_generic_name(&name)
                && cache.devices.iter().any(|(existing_id, device)| {
                    existing_id != &id
                        && device.name == name
                        && cache.device_lan.get(existing_id).copied().unwrap_or(false)
                })
            {
                return None;
            }
            // Keep one entry per non-generic name when a phone announces a new port/id.
            let mut removed_ids = Vec::new();
            if !is_generic_name(&name) {
                for (existing_id, device) in &cache.devices {
                    if existing_id != &id && device.name == name {
                        removed_ids.push(existing_id.clone());
                    }
                }
                for removed in removed_ids {
                    cache.devices.remove(&removed);
                    cache.device_lan.remove(&removed);
                }
            }
            let display_name = if is_generic_name(&name) {
                cache
                    .devices
                    .get(&id)
                    .map(|d| d.name.clone())
                    .filter(|existing| !is_generic_name(existing))
                    .unwrap_or(name)
            } else {
                name
            };
            cache.devices.insert(
                id.clone(),
                PhoneDevice {
                    key: format!("{PREFIX}{id}"),
                    name: display_name,
                    protocol: Protocol::QuickShare,
                    model: None,
                },
            );
            cache.device_lan.insert(id, incoming_lan);
            Some(PhoneEvent::Devices {
                protocol: Protocol::QuickShare,
                devices: cache.devices.values().cloned().collect(),
            })
        }
        Event::Lost { id } => {
            cache.device_lan.remove(&id);
            cache.devices.remove(&id).map(|_| PhoneEvent::Devices {
                protocol: Protocol::QuickShare,
                devices: cache.devices.values().cloned().collect(),
            })
        }
        Event::Transfer {
            id,
            kind,
            state,
            device,
            pin,
            files,
            total_bytes,
            ack_bytes,
            saved_paths,
        } => match kind.as_str() {
            "inbound" => {
                if state == "WaitingForUserConsent" {
                    if !files.is_empty() {
                        cache.offers.insert(
                            id.clone(),
                            PhoneOffer {
                                id: format!("{PREFIX}{id}"),
                                protocol: "quickshare".into(),
                                sender: device,
                                pin: (!pin.is_empty()).then_some(pin),
                                files: text_of(&files),
                            },
                        );
                        return Some(PhoneEvent::Offers {
                            protocol: Protocol::QuickShare,
                            offers: cache.offers.values().cloned().collect(),
                        });
                    }
                    return None;
                }
                let offer_removed = cache.offers.remove(&id).is_some();
                if let Some(job) = cache.receipts.get_mut(&id) {
                    if update_job(job, &state, "", total_bytes, ack_bytes, &saved_paths) {
                        return Some(PhoneEvent::Job {
                            protocol: Protocol::QuickShare,
                            job: job.clone(),
                        });
                    }
                }
                offer_removed.then(|| PhoneEvent::Offers {
                    protocol: Protocol::QuickShare,
                    offers: cache.offers.values().cloned().collect(),
                })
            }
            "outbound" => {
                if let Some(job) = cache.jobs.get_mut(&id) {
                    if update_job(job, &state, &pin, total_bytes, ack_bytes, &[]) {
                        return Some(PhoneEvent::Job {
                            protocol: Protocol::QuickShare,
                            job: job.clone(),
                        });
                    }
                }
                None
            }
            _ => None,
        },
    }
}

/// Writes the service next to Gall's data once, so the firewall prompt (Windows allows a
/// program by path, macOS by its signature) appears only the first time, not at every start.
/// Uses the build-time fingerprint stamp to skip reading the whole multi-MB executable on launch.
fn install_service(directory: &Path) -> std::io::Result<PathBuf> {
    install_service_with(directory, EXECUTABLE, NOTICES, STAMP)
}

fn install_service_with(
    directory: &Path,
    executable_bytes: &[u8],
    notices_bytes: &[u8],
    stamp: &str,
) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(directory)?;
    let executable = directory.join(EXECUTABLE_NAME);
    let licenses = directory.join("LICENSES.txt");
    let stamp_path = directory.join("stamp");
    let up_to_date = !stamp.is_empty()
        && std::fs::read_to_string(&stamp_path).ok().as_deref() == Some(stamp)
        && executable
            .metadata()
            .is_ok_and(|meta| meta.is_file() && meta.len() == executable_bytes.len() as u64)
        && licenses.is_file();
    if up_to_date {
        return Ok(executable);
    }
    let mut installed = true;
    if std::fs::read(&executable).ok().as_deref() != Some(executable_bytes) {
        let staged = directory.join(format!("{EXECUTABLE_NAME}.new"));
        std::fs::write(&staged, executable_bytes)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o700))?;
        }
        if let Err(error) = std::fs::rename(&staged, &executable) {
            // Windows refuses to replace a program that is still running.
            let _ = std::fs::remove_file(&staged);
            if !executable.exists() {
                return Err(error);
            }
            installed = false;
            log::warn!("Keeping the running Quick Share service: {error}");
        }
    }
    std::fs::write(&licenses, notices_bytes)?;
    if installed && !stamp.is_empty() {
        let _ = std::fs::write(&stamp_path, stamp);
    }
    Ok(executable)
}

fn launch(
    local_data: &Path,
    sink: Option<EventSink>,
) -> CommandResult<(Running, chan::Receiver<Result<(), String>>)> {
    if !available() {
        return Err("The bundled Quick Share service is unavailable".into());
    }
    let directory = local_data.join("quick-share");
    let executable = install_service(&directory).map_err(|error| error.to_string())?;
    let log = std::fs::File::create(directory.join("service.log")).map_err(|e| e.to_string())?;
    let mut command = Command::new(executable);
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    let service_log = std::env::var("GALL_QUICKSHARE_LOG")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_SERVICE_LOG.to_owned());
    let mut child = command
        .env("RUST_LOG", service_log)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::from(log))
        .spawn()
        .map_err(|error| format!("Quick Share could not start: {error}"))?;
    let stdout = child.stdout.take().ok_or("Quick Share could not start")?;
    let stdin = child.stdin.take().ok_or("Quick Share could not start")?;
    let cache = Arc::new(Mutex::new(Cache::default()));
    let reader_cache = cache.clone();
    let (ready_tx, ready_rx) = chan::bounded::<Result<(), String>>(1);
    std::thread::Builder::new()
        .name("gall-quickshare-events".into())
        .spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                match serde_json::from_str::<Event>(&line) {
                    Ok(event) => {
                        let ready_signal = match &event {
                            Event::Ready { .. } => Some(Ok(())),
                            Event::Error { message } => Some(Err(message.clone())),
                            _ => None,
                        };
                        let emitted = reader_cache
                            .lock()
                            .ok()
                            .and_then(|mut cache| apply(&mut cache, event));
                        if let Some(signal) = ready_signal {
                            let _ = ready_tx.try_send(signal);
                        }
                        if let (Some(payload), Some(emit)) = (emitted, sink.as_ref()) {
                            emit(payload);
                        }
                    }
                    Err(error) => log::debug!("Unreadable Quick Share event: {error}"),
                }
            }
            let _ =
                ready_tx.try_send(Err("Quick Share stopped before it finished starting".into()));
        })
        .map_err(|error| error.to_string())?;
    let running = Running {
        child,
        stdin: Arc::new(Mutex::new(Some(stdin))),
        cache,
    };
    write_command(
        &running.stdin,
        json!({
            "cmd": "configure",
            "name": computer_name(),
            "download_dir": dirs::download_dir().or_else(dirs::home_dir),
        }),
    )?;
    Ok((running, ready_rx))
}

impl PhoneSessions {
    pub fn shutdown(&self) {
        let running = {
            let mut state = self.state.lock().unwrap();
            state.closing = true;
            state.running.take()
        };
        if let Some(running) = running {
            running.stop();
        }
    }

    /// The cache of the running service, starting it if needed.
    async fn session(
        &self,
        local_data: &Path,
        sink: Option<EventSink>,
    ) -> CommandResult<Arc<Mutex<Cache>>> {
        let _startup = self.startup.lock().await;
        {
            let mut state = self.state.lock().unwrap();
            if state.closing {
                return Err("Gall is closing".into());
            }
            if let Some(running) = state.running.as_mut() {
                if running.alive() {
                    return Ok(running.cache.clone());
                }
            }
            if let Some(dead) = state.running.take() {
                dead.stop();
            }
        }
        let data = local_data.to_owned();
        let (running, ready_rx) = async_runtime::spawn_blocking(move || launch(&data, sink))
            .await
            .map_err(|error| error.to_string())??;
        let cache = running.cache.clone();
        {
            let mut state = self.state.lock().unwrap();
            if state.closing {
                drop(state);
                running.stop();
                return Err("Gall is closing".into());
            }
            state.running = Some(running);
        }
        let ready = async_runtime::spawn_blocking(move || ready_rx.recv_timeout(START_TIMEOUT))
            .await
            .map_err(|error| error.to_string())?;
        let outcome = match ready {
            Ok(Ok(())) => Ok(cache),
            Ok(Err(failure)) => Err(failure),
            Err(_) => {
                let guard = cache.lock().map_err(|error| error.to_string())?;
                if guard.alias.is_some() {
                    drop(guard);
                    Ok(cache)
                } else if let Some(failure) = &guard.failure {
                    Err(failure.clone())
                } else {
                    Err("Quick Share did not finish starting".into())
                }
            }
        };
        if outcome.is_err() {
            // Never leave an unready or failed child cached as healthy: subsequent starts
            // must spawn a clean process instead of reusing the broken one.
            let failed = self.state.lock().unwrap().running.take();
            if let Some(failed) = failed {
                failed.stop();
            }
        }
        outcome
    }

    fn send_command(&self, value: serde_json::Value) -> CommandResult<()> {
        // Write outside the state lock: a stuck service must not block every command.
        let stdin = self
            .state
            .lock()
            .unwrap()
            .running
            .as_ref()
            .map(|running| running.stdin.clone())
            .ok_or_else(|| "Quick Share is not running".to_owned())?;
        write_command(&stdin, value)
    }

    pub(super) async fn start(
        &self,
        handle: Option<&tauri::AppHandle>,
        local_data: &Path,
        receiving: bool,
    ) -> CommandResult<PhoneStatus> {
        let sink = handle.cloned().map(|app| -> EventSink {
            Arc::new(move |payload| {
                let _ = app.emit(PHONE_EVENT_NAME, &payload);
            })
        });
        let cache = self.session(local_data, sink).await?;
        // Only the receive view makes this computer visible to phones.
        self.send_command(json!({ "cmd": "visible", "on": receiving }))?;
        let alias = cache
            .lock()
            .map_err(|error| error.to_string())?
            .alias
            .clone()
            .unwrap_or_else(computer_name);
        Ok(PhoneStatus {
            alias,
            protocols: vec![Protocol::QuickShare],
        })
    }

    /// Updates visibility only when the service is already running, so closing a view never
    /// launches the background service just to turn visibility off.
    pub(super) fn set_visible(&self, receiving: bool) -> CommandResult<()> {
        let stdin = {
            let mut state = self.state.lock().unwrap();
            state
                .running
                .as_mut()
                .and_then(|running| running.alive().then(|| running.stdin.clone()))
        };
        if let Some(stdin) = stdin {
            let _ = write_command(&stdin, json!({ "cmd": "visible", "on": receiving }));
        }
        Ok(())
    }

    fn cache(&self) -> CommandResult<Arc<Mutex<Cache>>> {
        cache_handle_checked(&self.state)
    }

    pub(super) fn devices(&self, refresh: bool) -> CommandResult<Vec<PhoneDevice>> {
        let cache = self.cache()?;
        let (mdns, ble) = {
            let mut cache = cache.lock().map_err(|error| error.to_string())?;
            let now = Instant::now();
            let mdns = refresh
                && cache
                    .last_mdns_scan
                    .is_none_or(|last| now.saturating_duration_since(last) >= MDNS_SCAN_INTERVAL);
            let ble = refresh
                && cache
                    .last_ble_scan
                    .is_none_or(|last| now.saturating_duration_since(last) >= BLE_SCAN_INTERVAL);
            if mdns {
                cache.last_mdns_scan = Some(now);
            }
            if ble {
                cache.last_ble_scan = Some(now);
            }
            (mdns, ble)
        };
        if mdns || ble {
            self.send_command(json!({ "cmd": "scan", "mdns": mdns, "ble": ble }))?;
        }
        let cache = cache.lock().map_err(|error| error.to_string())?;
        Ok(cache.devices.values().cloned().collect())
    }

    pub(super) fn offers(&self) -> CommandResult<Vec<PhoneOffer>> {
        let cache = self.cache()?;
        let cache = cache.lock().map_err(|error| error.to_string())?;
        Ok(cache.offers.values().cloned().collect())
    }

    pub(super) fn answer(&self, offer_id: &str, accept: bool) -> CommandResult<()> {
        let cache = self.cache()?;
        let id = offer_id
            .strip_prefix(PREFIX)
            .ok_or("Unknown incoming Quick Share offer")?;
        {
            let mut cache = cache.lock().map_err(|error| error.to_string())?;
            if !cache.offers.contains_key(id) {
                return Err("The Quick Share offer has expired".into());
            }
            if accept {
                cache.receipts.insert(id.into(), running_job(offer_id));
            }
            cache.offers.remove(id);
        }
        self.send_command(json!({ "cmd": "answer", "id": id, "accept": accept }))
    }

    pub(super) fn send(&self, key: &str, paths: Vec<PathBuf>) -> CommandResult<String> {
        let id = key
            .strip_prefix(PREFIX)
            .ok_or("Unknown Quick Share device")?;
        if paths
            .iter()
            .any(|path| !path.is_absolute() || !path.is_file())
        {
            return Err("Quick Share accepts files. Archive folders before sending.".into());
        }
        let cache = self.cache()?;
        {
            let mut cache = cache.lock().map_err(|error| error.to_string())?;
            if cache.jobs.get(id).is_some_and(|job| job.state == "running") {
                return Err("A Quick Share transfer to this device is already running".into());
            }
            cache.jobs.insert(id.into(), running_job(key));
        }
        if let Err(error) = self.send_command(json!({ "cmd": "send", "id": id, "files": paths })) {
            cache.lock().map_err(|e| e.to_string())?.jobs.remove(id);
            return Err(error);
        }
        Ok(key.into())
    }

    pub(super) fn job(&self, job_id: &str) -> CommandResult<Option<PhoneJob>> {
        let id = job_id
            .strip_prefix(PREFIX)
            .ok_or("Unknown Quick Share transfer")?;
        let cache = self.cache()?;
        let cache = cache.lock().map_err(|error| error.to_string())?;
        Ok(cache
            .jobs
            .get(id)
            .or_else(|| cache.receipts.get(id).filter(|job| job.id == job_id))
            .cloned())
    }

    pub(super) fn received() -> CommandResult<PathBuf> {
        dirs::download_dir()
            .or_else(dirs::home_dir)
            .ok_or_else(|| "The downloads folder is unavailable".into())
    }
}

fn cache_handle_checked(state: &Mutex<State>) -> CommandResult<Arc<Mutex<Cache>>> {
    state
        .lock()
        .unwrap()
        .running
        .as_ref()
        .map(|running| running.cache.clone())
        .ok_or_else(|| "Start Quick Share first".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(line: &str) -> Event {
        serde_json::from_str(line).unwrap()
    }

    #[test]
    fn drop_portal_service_devices_keep_one_entry_per_name() {
        let mut cache = Cache::default();
        apply(
            &mut cache,
            event(r#"{"ev":"device","id":"a","name":"Pixel","transport":"lan"}"#),
        );
        apply(
            &mut cache,
            event(r#"{"ev":"device","id":"b","name":"Pixel","transport":"lan"}"#),
        );
        apply(
            &mut cache,
            event(r#"{"ev":"device","id":"c","name":"Galaxy","transport":"lan"}"#),
        );
        assert_eq!(cache.devices.len(), 2);
        assert_eq!(cache.devices["b"].key, "quickshare:b");
        apply(&mut cache, event(r#"{"ev":"lost","id":"b"}"#));
        assert_eq!(cache.devices.len(), 1);
    }

    #[test]
    fn drop_portal_service_ble_does_not_overwrite_lan_entry_or_real_name() {
        let mut cache = Cache::default();
        apply(
            &mut cache,
            event(r#"{"ev":"device","id":"192.168.1.5:4000","name":"Pixel","transport":"lan"}"#),
        );
        // Later BLE sighting for the same named phone must NOT replace the fast LAN entry.
        assert!(apply(
            &mut cache,
            event(r#"{"ev":"device","id":"ble:ABCD","name":"Pixel","transport":"ble"}"#),
        )
        .is_none());
        assert!(cache.devices.contains_key("192.168.1.5:4000"));
        assert!(!cache.devices.contains_key("ble:ABCD"));

        // Generic placeholder must NOT replace a real name on the same id.
        apply(
            &mut cache,
            event(r#"{"ev":"device","id":"ep:DJOP","name":"Matej S24","transport":"ble"}"#),
        );
        apply(
            &mut cache,
            event(r#"{"ev":"device","id":"ep:DJOP","name":"Android phone","transport":"ble"}"#),
        );
        assert_eq!(cache.devices["ep:DJOP"].name, "Matej S24");
    }

    #[test]
    fn drop_portal_service_install_uses_stamp_to_skip_reread() {
        let dir =
            std::env::temp_dir().join(format!("gall-quickshare-stamp-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let exe = install_service_with(&dir, b"binary-v1", b"license-v1", "stamp-1").unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"binary-v1");
        assert_eq!(
            std::fs::read_to_string(dir.join("stamp")).unwrap(),
            "stamp-1"
        );
        // Same stamp + same size skips rewriting.
        let exe2 = install_service_with(&dir, b"binary-v1", b"license-v1", "stamp-1").unwrap();
        assert_eq!(exe, exe2);
        // New stamp updates both files.
        install_service_with(&dir, b"binary-v2-longer", b"license-v2", "stamp-2").unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"binary-v2-longer");
        assert_eq!(
            std::fs::read_to_string(dir.join("LICENSES.txt")).unwrap(),
            "license-v2"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn drop_portal_service_offer_then_receipt_reports_saved_files() {
        let mut cache = Cache::default();
        apply(
            &mut cache,
            event(
                r#"{"ev":"transfer","id":"t1","kind":"inbound","state":"WaitingForUserConsent",
                "device":"Pixel","pin":"4381","files":["photo.jpg"]}"#,
            ),
        );
        assert_eq!(cache.offers["t1"].id, "quickshare:t1");
        assert_eq!(cache.offers["t1"].pin.as_deref(), Some("4381"));
        cache
            .receipts
            .insert("t1".into(), running_job("quickshare:t1"));
        apply(
            &mut cache,
            event(
                r#"{"ev":"transfer","id":"t1","kind":"inbound","state":"ReceivingFiles",
                "total_bytes":40,"ack_bytes":20}"#,
            ),
        );
        assert!(cache.offers.is_empty());
        assert_eq!(cache.receipts["t1"].progress.as_ref().unwrap().done, 20);
        // An absolute path on this platform, and a relative one that must be dropped.
        let saved = std::env::temp_dir().join("photo.jpg");
        let finished = serde_json::json!({
            "ev": "transfer", "id": "t1", "kind": "inbound", "state": "Finished",
            "saved_paths": [saved, "relative/photo.jpg"],
        });
        apply(&mut cache, serde_json::from_value(finished).unwrap());
        assert_eq!(cache.receipts["t1"].state, "done");
        assert_eq!(cache.receipts["t1"].saved_paths, vec![saved]);
    }

    /// Starts the real embedded service, as the Device transfers dialog does.
    #[cfg(gall_bundled_quickshare)]
    #[test]
    fn drop_portal_service_embedded_program_starts_and_stops() {
        let data =
            std::env::temp_dir().join(format!("gall-quickshare-test-{}", std::process::id()));
        let sessions = PhoneSessions::default();
        let status = async_runtime::block_on(sessions.start(None, &data, true)).unwrap();
        assert!(status.alias.starts_with("Gall"));
        assert!(data.join("quick-share").join(EXECUTABLE_NAME).is_file());
        assert!(sessions.devices(true).is_ok());
        assert!(sessions.offers().unwrap().is_empty());
        assert!(sessions.set_visible(false).is_ok());
        // The send has no such device: the service reports it as failed, not stuck.
        let file = data.join("note.txt");
        std::fs::write(&file, "x").unwrap();
        let job = sessions.send("quickshare:nobody", vec![file]).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while sessions
            .job(&job)
            .unwrap()
            .is_some_and(|job| job.state == "running")
        {
            assert!(Instant::now() < deadline, "the send never ended");
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(sessions.job(&job).unwrap().unwrap().state, "failed");
        sessions.shutdown();
        assert!(sessions.state.lock().unwrap().running.is_none());
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn drop_portal_service_outbound_job_fails_when_declined() {
        let mut cache = Cache::default();
        cache.jobs.insert("x".into(), running_job("quickshare:x"));
        apply(
            &mut cache,
            event(r#"{"ev":"transfer","id":"x","kind":"outbound","state":"Rejected"}"#),
        );
        assert_eq!(cache.jobs["x"].state, "failed");
    }
}
