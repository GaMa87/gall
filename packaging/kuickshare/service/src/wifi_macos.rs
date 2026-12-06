//! Joins the Wi-Fi network an Android phone hosts for a Quick Share transfer, with macOS's own
//! `networksetup` tool, and returns to the previous network afterwards: the same principle as
//! Windows (`wifi_windows`) and Linux (`wifi_linux`).
//!
//! This computer never hosts an access point: the library asks the phone to host
//! (UPGRADE_PATH_REQUEST) and calls `join` with the phone's credentials. `networksetup` joins
//! by name, so no Wi-Fi scan and no Location access are needed, and changing the network needs
//! no administrator rights unless the user turned that requirement on. macOS remembers a
//! network it joined this way; `release` forgets the phone's network again where it may and
//! goes back to the network the adapter was on.

use std::io;
use std::net::{Ipv4Addr, UdpSocket};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use rqs_lib::{WifiCredentials, WifiLink};

type Pending<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

const NETWORKSETUP: &str = "/usr/sbin/networksetup";
/// Association plus DHCP; the library bounds the whole join at 30 s.
const ADDRESS_TIMEOUT: Duration = Duration::from_secs(20);
const POLL: Duration = Duration::from_millis(100);
static WIFI_DEVICE: OnceLock<String> = OnceLock::new();

/// What a join changed, so `release` can undo it.
struct Joined {
    device: String,
    ssid: String,
    /// The phone's address, which tells whether we are still on its network when macOS
    /// withholds network names (macOS 14.4 and later without Location access).
    gateway: Ipv4Addr,
    /// The network the adapter was on, when macOS tells (it may withhold the name).
    previous: Option<String>,
}

pub struct NetworkSetupLink {
    joined: Mutex<Option<Joined>>,
}

impl NetworkSetupLink {
    pub fn new() -> Self {
        Self {
            joined: Mutex::new(None),
        }
    }
}

impl WifiLink for NetworkSetupLink {
    fn can_host(&self) -> bool {
        false
    }

    fn host(&self, _: u16, _: Option<bool>) -> Pending<'_, io::Result<WifiCredentials>> {
        Box::pin(async { Err(io::Error::other("this computer hosts no access point")) })
    }

    fn join<'a>(&'a self, creds: &'a WifiCredentials) -> Pending<'a, io::Result<Ipv4Addr>> {
        Box::pin(async move {
            if self.joined.lock().unwrap().is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "another transfer uses the Wi-Fi",
                ));
            }
            let creds = creds.clone();
            let (result, joined) = tokio::task::spawn_blocking(move || join_blocking(&creds))
                .await
                .map_err(io::Error::other)?;
            // Recorded even on failure: the attempt may have left the previous network.
            if joined.is_some() {
                *self.joined.lock().unwrap() = joined;
            }
            result
        })
    }

    fn release(&self) -> Pending<'_, ()> {
        Box::pin(async move {
            let Some(joined) = self.joined.lock().unwrap().take() else {
                return;
            };
            match tokio::task::spawn_blocking(move || restore_blocking(&joined)).await {
                Ok(Ok(())) => eprintln!("wifi: back on the previous network"),
                Ok(Err(e)) => eprintln!("wifi: could not restore the previous network: {e}"),
                Err(e) => eprintln!("wifi: restore task failed: {e}"),
            }
        })
    }
}

fn networksetup(args: &[&str]) -> io::Result<String> {
    let out = Command::new(NETWORKSETUP).args(args).output()?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    if !out.status.success() {
        return Err(io::Error::other(format!(
            "networksetup {} failed: {}",
            args.first().copied().unwrap_or_default(),
            text.trim()
        )));
    }
    Ok(text)
}

/// `networksetup` reports a failed join on its output with exit status 0.
fn reports_failure(output: &str) -> bool {
    ["Could not", "Failed", "Error", "error"]
        .iter()
        .any(|word| output.contains(word))
}

/// The BSD name of the Wi-Fi interface (`en0` on most Macs), cached after the first lookup.
fn wifi_device() -> io::Result<String> {
    if let Some(cached) = WIFI_DEVICE.get() {
        return Ok(cached.clone());
    }
    let found = parse_wifi_device(&networksetup(&["-listallhardwareports"])?)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no Wi-Fi interface"))?;
    let _ = WIFI_DEVICE.set(found.clone());
    Ok(found)
}

fn parse_wifi_device(listing: &str) -> Option<String> {
    let mut lines = listing.lines();
    while let Some(line) = lines.next() {
        let Some(port) = line.trim().strip_prefix("Hardware Port:") else {
            continue;
        };
        if matches!(port.trim(), "Wi-Fi" | "AirPort") {
            return lines
                .next()
                .and_then(|l| l.trim().strip_prefix("Device:"))
                .map(|d| d.trim().to_owned())
                .filter(|d| !d.is_empty());
        }
    }
    None
}

/// The network `device` is on, if macOS names it.
fn current_network(device: &str) -> Option<String> {
    parse_current_network(&networksetup(&["-getairportnetwork", device]).ok()?)
}

fn parse_current_network(output: &str) -> Option<String> {
    output
        .lines()
        .find_map(|l| l.trim().strip_prefix("Current Wi-Fi Network:"))
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
}

/// Our address on the phone's network, once DHCP gave one in the gateway's /24.
fn local_address(gateway: Ipv4Addr) -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((gateway, 9)).ok()?;
    match socket.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(local) if local.octets()[..3] == gateway.octets()[..3] => Some(local),
        _ => None,
    }
}

fn join_blocking(creds: &WifiCredentials) -> (io::Result<Ipv4Addr>, Option<Joined>) {
    let device = match wifi_device() {
        Ok(device) => device,
        Err(e) => return (Err(e), None),
    };
    let joined = Joined {
        previous: current_network(&device),
        device,
        ssid: creds.ssid.clone(),
        gateway: creds.gateway,
    };
    let output = networksetup(&[
        "-setairportnetwork",
        &joined.device,
        &creds.ssid,
        &creds.password,
    ]);
    match output {
        Ok(text) if reports_failure(&text) => {
            return (
                Err(io::Error::other(format!("joining the phone's network failed: {}", text.trim()))),
                Some(joined),
            );
        }
        Err(e) => return (Err(e), Some(joined)),
        Ok(_) => {}
    }
    let deadline = Instant::now() + ADDRESS_TIMEOUT;
    while Instant::now() < deadline {
        if let Some(address) = local_address(creds.gateway) {
            return (Ok(address), Some(joined));
        }
        std::thread::sleep(POLL);
    }
    (
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "no address on the phone's network in time",
        )),
        Some(joined),
    )
}

/// Whether the adapter is still on the phone's network: by name when macOS tells it,
/// otherwise by an address in the phone's subnet.
fn still_on_phone(
    current: Option<&str>,
    ssid: &str,
    on_phone_subnet: impl FnOnce() -> bool,
) -> bool {
    match current {
        Some(name) => name == ssid,
        None => on_phone_subnet(),
    }
}

fn restore_blocking(joined: &Joined) -> io::Result<()> {
    // Forgetting a network may need administrator rights; it is gone with the phone's group
    // anyway, so a refusal changes nothing. Forgotten first, so macOS never rejoins it.
    let _ = networksetup(&[
        "-removepreferredwirelessnetwork",
        &joined.device,
        &joined.ssid,
    ]);
    // Leave the phone's network only if it is still the current one. A network the user
    // picked meanwhile stays, and so does the one macOS went back to when the phone ended
    // its group: turning Wi-Fi off and on would drop that connection for seconds.
    let current = current_network(&joined.device);
    if !still_on_phone(current.as_deref(), &joined.ssid, || {
        local_address(joined.gateway).is_some()
    }) {
        return Ok(());
    }
    if let Some(previous) = &joined.previous {
        // The saved password comes from the keychain.
        if let Ok(text) = networksetup(&["-setairportnetwork", &joined.device, previous]) {
            if !reports_failure(&text) {
                return Ok(());
            }
        }
    }
    // Without the name, Wi-Fi off and on makes macOS join its preferred network again.
    networksetup(&["-setairportpower", &joined.device, "off"])?;
    networksetup(&["-setairportpower", &joined.device, "on"])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_wifi_device() {
        let listing = "\nHardware Port: Ethernet\nDevice: en1\nEthernet Address: aa\n\nHardware Port: Wi-Fi\nDevice: en0\nEthernet Address: bb\n";
        assert_eq!(parse_wifi_device(listing).as_deref(), Some("en0"));
        assert_eq!(parse_wifi_device("Hardware Port: Ethernet\nDevice: en1\n"), None);
    }

    #[test]
    fn reads_the_current_network() {
        assert_eq!(
            parse_current_network("Current Wi-Fi Network: Home 5G\n").as_deref(),
            Some("Home 5G")
        );
        assert_eq!(
            parse_current_network("You are not associated with an AirPort network.\n"),
            None
        );
    }

    #[test]
    fn tells_whether_we_are_still_on_the_phone() {
        assert!(still_on_phone(Some("DIRECT-ab"), "DIRECT-ab", || false));
        assert!(!still_on_phone(Some("Home"), "DIRECT-ab", || true));
        // macOS withholds the name: the phone's subnet decides.
        assert!(still_on_phone(None, "DIRECT-ab", || true));
        assert!(!still_on_phone(None, "DIRECT-ab", || false));
    }

    #[test]
    fn spots_a_failed_join() {
        assert!(reports_failure("Could not find network DIRECT-ab.\n"));
        assert!(reports_failure("Failed to join network DIRECT-ab.\nError: -3900\n"));
        assert!(!reports_failure(""));
    }
}
