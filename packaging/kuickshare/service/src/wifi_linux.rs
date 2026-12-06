//! Joins the Wi-Fi hotspot an Android phone hosts for a Quick Share transfer, through
//! NetworkManager's D-Bus API, and returns to the previous network afterwards: the same
//! principle as Windows (`wifi_windows`).
//!
//! The NetworkManager client is KuickShare's own (`src/core/link.rs` of the same source tree),
//! used here for joining only. This computer never hosts an access point, so nothing needs
//! dnsmasq, a firewall change or administrator rights: the library asks the phone to host
//! (UPGRADE_PATH_REQUEST) and calls `join` with the phone's credentials. The join profile is
//! kept in memory by NetworkManager and removed by `release`, which reconnects the profile the
//! adapter was on before.

use std::{io, net::Ipv4Addr};

use rqs_lib::{WifiCredentials, WifiLink};

#[path = "../../src/core/link.rs"]
#[allow(dead_code, unused_imports)]
mod link;

/// What KuickShare's link reports to its requirements engine. The service has no such engine,
/// so the notices are not collected (`NmLink` sends them only when given a channel).
pub(crate) mod requirements {
    #[allow(dead_code)]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum RuntimeEvidence {
        HotspotStarted,
        HotspotFailed,
        FirewallPortOpened,
        FirewallRefused(super::link::BlockReason),
        FirewallConsent(bool),
    }
}

type Pending<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

pub struct NetworkManagerLink {
    inner: link::NmLink,
}

impl NetworkManagerLink {
    pub fn new() -> Self {
        Self {
            inner: link::NmLink::new(),
        }
    }
}

impl WifiLink for NetworkManagerLink {
    fn can_host(&self) -> bool {
        false
    }

    fn host(&self, _: u16, _: Option<bool>) -> Pending<'_, io::Result<WifiCredentials>> {
        Box::pin(async { Err(io::Error::other("this computer hosts no access point")) })
    }

    fn join<'a>(&'a self, creds: &'a WifiCredentials) -> Pending<'a, io::Result<Ipv4Addr>> {
        self.inner.join(creds)
    }

    fn release(&self) -> Pending<'_, ()> {
        self.inner.release()
    }
}
