//! Joins the Wi-Fi hotspot an Android phone hosts for a Quick Share transfer, through the
//! Native Wi-Fi API, and returns to the previous network afterwards.
//!
//! Windows cannot host an access point without admin rights, so this computer is always the
//! client: the library asks the phone to host (UPGRADE_PATH_REQUEST) and calls `join` with the
//! phone's credentials. The join uses an in-memory temporary profile (`WlanConnect` with
//! `wlan_connection_mode_temporary_profile`): nothing is saved to the profile store, no admin
//! rights are needed, and no firewall rule either (this side connects out to the phone).
//! While joined, the adapter leaves its previous network; `release` reconnects the saved
//! profile it was on.

use std::ffi::c_void;
use std::io;
use std::net::{Ipv4Addr, UdpSocket};
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rqs_lib::{WifiCredentials, WifiLink};
use windows_sys::Win32::Foundation::{ERROR_INVALID_STATE, ERROR_SUCCESS, HANDLE};
use windows_sys::Win32::NetworkManagement::WiFi::{
    WLAN_CONNECTION_ATTRIBUTES, WLAN_CONNECTION_PARAMETERS, WLAN_INTERFACE_INFO_LIST,
    WlanCloseHandle, WlanConnect, WlanDisconnect, WlanEnumInterfaces, WlanFreeMemory,
    WlanOpenHandle, WlanQueryInterface, dot11_BSS_type_infrastructure,
    wlan_connection_mode_auto, wlan_connection_mode_profile,
    wlan_connection_mode_temporary_profile, wlan_interface_state_connected,
    wlan_interface_state_disconnected, wlan_intf_opcode_current_connection,
};
use windows_sys::core::GUID;

type Pending<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// Association plus DHCP; the library bounds the whole join at 30 s.
const ASSOCIATE_TIMEOUT: Duration = Duration::from_secs(12);
/// Windows' DHCP on a network it has not seen before can take several seconds.
const ADDRESS_TIMEOUT: Duration = Duration::from_secs(16);
const RESTORE_TIMEOUT: Duration = Duration::from_secs(15);
const POLL: Duration = Duration::from_millis(100);

/// What a join changed, so `release` can undo it.
#[derive(Clone)]
struct Joined {
    interface: GUID,
    /// Name of our temporary profile.
    profile: String,
    /// The saved profile the adapter was connected with, if any.
    previous: Option<String>,
}

pub struct NativeWifiLink {
    /// Held from the start of a join until `release` has restored the network, so a
    /// second join can neither race the first nor start while the restore runs.
    busy: AtomicBool,
    joined: Mutex<Option<Joined>>,
}

impl NativeWifiLink {
    pub fn new() -> Self {
        Self {
            busy: AtomicBool::new(false),
            joined: Mutex::new(None),
        }
    }
}

/// Clears `busy` when dropped unless the join changed the network (then `release` does).
struct Reservation<'a> {
    busy: &'a AtomicBool,
    keep: bool,
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        if !self.keep {
            self.busy.store(false, Ordering::Release);
        }
    }
}

impl WifiLink for NativeWifiLink {
    fn can_host(&self) -> bool {
        false
    }

    fn host(&self, _: u16, _: Option<bool>) -> Pending<'_, io::Result<WifiCredentials>> {
        Box::pin(async { Err(io::Error::other("Windows hosts no access point")) })
    }

    fn join<'a>(&'a self, creds: &'a WifiCredentials) -> Pending<'a, io::Result<Ipv4Addr>> {
        Box::pin(async move {
            if self.busy.swap(true, Ordering::AcqRel) {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "another transfer uses the Wi-Fi",
                ));
            }
            let mut reservation = Reservation {
                busy: &self.busy,
                keep: false,
            };
            let creds = creds.clone();
            let (result, joined) = tokio::task::spawn_blocking(move || join_blocking(&creds))
                .await
                .map_err(io::Error::other)?;
            // Recorded even on failure: the connect may have changed the network.
            if joined.is_some() {
                *self.joined.lock().unwrap() = joined;
                reservation.keep = true;
            }
            result
        })
    }

    fn release(&self) -> Pending<'_, ()> {
        Box::pin(async move {
            let Some(joined) = self.joined.lock().unwrap().take() else {
                return;
            };
            // Freed once the restore has finished (or this wait is abandoned).
            let _reservation = Reservation {
                busy: &self.busy,
                keep: false,
            };
            match tokio::task::spawn_blocking(move || restore_blocking(&joined)).await {
                Ok(Ok(())) => eprintln!("wifi: back on the previous network"),
                Ok(Err(e)) => eprintln!("wifi: could not restore the previous network: {e}"),
                Err(e) => eprintln!("wifi: restore task failed: {e}"),
            }
        })
    }
}

fn check(code: u32, what: &str) -> io::Result<()> {
    if code == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::other(format!("{what} failed ({code})")))
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn xml_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

/// A Native Wi-Fi client handle, closed on drop.
struct Client(HANDLE);

impl Client {
    fn open() -> io::Result<Self> {
        let mut version = 0u32;
        let mut handle: HANDLE = null_mut();
        check(
            unsafe { WlanOpenHandle(2, null(), &mut version, &mut handle) },
            "WlanOpenHandle",
        )?;
        Ok(Self(handle))
    }

    /// The single Wi-Fi interface that is connected or idle (not mid-connection).
    fn interface(&self) -> io::Result<GUID> {
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = null_mut();
        check(
            unsafe { WlanEnumInterfaces(self.0, null(), &mut list) },
            "WlanEnumInterfaces",
        )?;
        let mut found = None;
        unsafe {
            let count = (*list).dwNumberOfItems as usize;
            let items = std::slice::from_raw_parts((*list).InterfaceInfo.as_ptr(), count);
            for item in items {
                if item.isState == wlan_interface_state_connected
                    || item.isState == wlan_interface_state_disconnected
                {
                    found = Some(item.InterfaceGuid);
                    break;
                }
            }
            WlanFreeMemory(list as *const c_void);
        }
        found.ok_or_else(|| io::Error::other("no usable Wi-Fi adapter"))
    }

    /// The current connection: (state, mode, profile name), `None` when disconnected.
    fn current(&self, interface: &GUID) -> io::Result<Option<(i32, i32, String)>> {
        let mut size = 0u32;
        let mut data: *mut c_void = null_mut();
        let code = unsafe {
            WlanQueryInterface(
                self.0,
                interface,
                wlan_intf_opcode_current_connection,
                null(),
                &mut size,
                &mut data,
                null_mut(),
            )
        };
        if code == ERROR_INVALID_STATE {
            return Ok(None);
        }
        check(code, "WlanQueryInterface")?;
        let result = unsafe {
            if data.is_null() || (size as usize) < size_of::<WLAN_CONNECTION_ATTRIBUTES>() {
                None
            } else {
                let attrs = &*(data as *const WLAN_CONNECTION_ATTRIBUTES);
                Some((
                    attrs.isState,
                    attrs.wlanConnectionMode,
                    from_wide(&attrs.strProfileName),
                ))
            }
        };
        unsafe { WlanFreeMemory(data) };
        Ok(result)
    }

    fn connect(&self, interface: &GUID, mode: i32, profile: &[u16]) -> io::Result<()> {
        let params = WLAN_CONNECTION_PARAMETERS {
            wlanConnectionMode: mode,
            strProfile: profile.as_ptr(),
            pDot11Ssid: null_mut(),
            pDesiredBssidList: null_mut(),
            dot11BssType: dot11_BSS_type_infrastructure,
            dwFlags: 0,
        };
        check(
            unsafe { WlanConnect(self.0, interface, &params, null()) },
            "WlanConnect",
        )
    }

    fn disconnect(&self, interface: &GUID) -> io::Result<()> {
        let code = unsafe { WlanDisconnect(self.0, interface, null()) };
        if code == ERROR_INVALID_STATE {
            return Ok(());
        }
        check(code, "WlanDisconnect")
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        unsafe { WlanCloseHandle(self.0, null()) };
    }
}

fn join_blocking(creds: &WifiCredentials) -> (io::Result<Ipv4Addr>, Option<Joined>) {
    let client = match Client::open() {
        Ok(c) => c,
        Err(e) => return (Err(e), None),
    };
    let interface = match client.interface() {
        Ok(i) => i,
        Err(e) => return (Err(e), None),
    };
    let previous = match client.current(&interface) {
        Ok(Some((_, mode, name)))
            if mode == wlan_connection_mode_profile || mode == wlan_connection_mode_auto =>
        {
            Some(name)
        }
        Ok(Some(_)) => {
            // Another program's temporary network: there is no saved profile to go back to.
            return (
                Err(io::Error::other("the Wi-Fi is on a network this cannot restore")),
                None,
            );
        }
        Ok(None) => None,
        Err(e) => return (Err(e), None),
    };
    let profile = format!("Gall Quick Share {:08x}", rand_u32());
    let ssid_hex: String = creds.ssid.bytes().map(|b| format!("{b:02X}")).collect();
    let xml = format!(
        "<?xml version=\"1.0\"?><WLANProfile xmlns=\"http://www.microsoft.com/networking/WLAN/profile/v1\">\
         <name>{}</name><SSIDConfig><SSID><hex>{ssid_hex}</hex></SSID></SSIDConfig>\
         <connectionType>ESS</connectionType><connectionMode>manual</connectionMode>\
         <MSM><security><authEncryption><authentication>WPA2PSK</authentication>\
         <encryption>AES</encryption><useOneX>false</useOneX></authEncryption>\
         <sharedKey><keyType>passPhrase</keyType><protected>false</protected>\
         <keyMaterial>{}</keyMaterial></sharedKey></security></MSM></WLANProfile>",
        xml_text(&profile),
        xml_text(&creds.password)
    );
    let joined = Joined {
        interface,
        profile: profile.clone(),
        previous,
    };
    eprintln!(
        "wifi: joining the phone's hotspot (previous network saved: {})",
        joined.previous.is_some()
    );
    if let Err(e) = client.connect(
        &interface,
        wlan_connection_mode_temporary_profile,
        &wide(&xml),
    ) {
        return (Err(e), None);
    }
    let result = wait_joined(&client, &interface, &profile, creds.gateway);
    (result, Some(joined))
}

fn wait_joined(
    client: &Client,
    interface: &GUID,
    profile: &str,
    gateway: Ipv4Addr,
) -> io::Result<Ipv4Addr> {
    let deadline = Instant::now() + ASSOCIATE_TIMEOUT;
    loop {
        if let Some((state, mode, name)) = client.current(interface)? {
            if state == wlan_interface_state_connected
                && mode == wlan_connection_mode_temporary_profile
                && name == profile
            {
                break;
            }
        }
        if Instant::now() >= deadline {
            return Err(io::Error::other("the phone's hotspot did not accept us in time"));
        }
        std::thread::sleep(POLL);
    }
    let associated = Instant::now();
    eprintln!("wifi: associated, waiting for an address");
    let deadline = associated + ADDRESS_TIMEOUT;
    let mut last = None;
    loop {
        let seen = route_source(gateway);
        if seen != last {
            eprintln!(
                "wifi: route to the phone uses {seen:?} after {:?}",
                associated.elapsed()
            );
            last = seen;
        }
        if let Some(local) = seen.filter(|l| *l != gateway && l.octets()[..3] == gateway.octets()[..3]) {
            eprintln!("wifi: on the phone's hotspot as {local}");
            return Ok(local);
        }
        if Instant::now() >= deadline {
            return Err(io::Error::other("no address on the phone's hotspot"));
        }
        std::thread::sleep(POLL);
    }
}

/// The source address the OS picks to reach `gateway`. On the phone's network it is on the
/// same /24 (phone hotspots use /24 subnets).
fn route_source(gateway: Ipv4Addr) -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((gateway, 9)).ok()?;
    match socket.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(local) => Some(local),
        std::net::IpAddr::V6(_) => None,
    }
}

fn restore_blocking(joined: &Joined) -> io::Result<()> {
    let client = Client::open()?;
    let iface = &joined.interface;
    // Leave our network only if it is still the current one: a network the user picked
    // meanwhile stays.
    match client.current(iface)? {
        Some((_, mode, name))
            if mode == wlan_connection_mode_temporary_profile && name == joined.profile =>
        {
            client.disconnect(iface)?;
        }
        Some(_) => return Ok(()),
        None => {}
    }
    let Some(previous) = &joined.previous else {
        return Ok(());
    };
    client.connect(iface, wlan_connection_mode_profile, &wide(previous))?;
    let deadline = Instant::now() + RESTORE_TIMEOUT;
    loop {
        if let Some((state, _, name)) = client.current(iface)? {
            if state == wlan_interface_state_connected && name != joined.profile {
                return Ok(());
            }
        }
        if Instant::now() >= deadline {
            return Err(io::Error::other("timed out reconnecting"));
        }
        std::thread::sleep(POLL);
    }
}

fn rand_u32() -> u32 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0),
    );
    h.finish() as u32
}
