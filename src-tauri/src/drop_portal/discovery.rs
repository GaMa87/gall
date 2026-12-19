//! DNS-SD locates an active offer. The resulting addresses are untrusted
//! candidates until the transfer layer completes mutual TLS authentication.

use gall_core::util::sync::LockExt;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    io,
    net::{IpAddr, Shutdown, SocketAddr, SocketAddrV6, TcpStream},
    sync::{mpsc, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

use gall_core::drop_portal::{
    secure::{Identity, PairingCode},
    session::RemoteOffer,
    PROTOCOL_VERSION,
};
use mdns_sd::{ResolvedService, ScopedIp, ServiceDaemon, ServiceEvent, ServiceInfo};

const SERVICE: &str = "_gall-drop._tcp.local.";
const QUERY_WINDOW: Duration = Duration::from_millis(1500);
const QUERY_ATTEMPTS: usize = 3;
const MAX_ADDRESSES: usize = 3;
const MAX_OFFERS_PER_SCAN: usize = 3;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const FALLBACK_DELAY: Duration = Duration::from_millis(150);
const DISCOVERY_POLL: Duration = Duration::from_millis(25);

type ActiveSockets = Arc<Mutex<Option<HashMap<SocketAddr, TcpStream>>>>;

struct CandidateOffer {
    offer_id: u64,
    addresses: Vec<SocketAddr>,
}

impl CandidateOffer {
    /// Give the preferred address a head start, then try alternatives without
    /// waiting for earlier TCP or TLS timeouts. Only the matching offer wins.
    fn connect(
        self,
        identity: Identity,
        sender: PairingCode,
        discovery_deadline: Instant,
        poll_addresses: impl FnMut() -> Vec<SocketAddr>,
    ) -> io::Result<(SocketAddr, RemoteOffer)> {
        let control = Arc::new(Mutex::new(Some(HashMap::new())));
        let result = self.race(
            Arc::new(identity),
            sender,
            &control,
            discovery_deadline,
            poll_addresses,
        );
        let selected = result.as_ref().ok().map(|(address, _)| *address);
        let sockets = control.locked().take().unwrap();
        for (address, socket) in sockets {
            if Some(address) != selected {
                let _ = socket.shutdown(Shutdown::Both);
            }
        }
        result
    }

    fn race(
        self,
        identity: Arc<Identity>,
        sender: PairingCode,
        control: &ActiveSockets,
        discovery_deadline: Instant,
        mut poll_addresses: impl FnMut() -> Vec<SocketAddr>,
    ) -> io::Result<(SocketAddr, RemoteOffer)> {
        let (send, results) = mpsc::channel();
        let mut failure = None;
        let mut seen: HashSet<_> = self.addresses.iter().copied().collect();
        let mut addresses = VecDeque::from(self.addresses);
        let mut pending = 0;
        let mut next_attempt = Instant::now();

        loop {
            let now = Instant::now();
            let discovering = seen.len() < MAX_ADDRESSES && now < discovery_deadline;
            if discovering {
                for address in poll_addresses() {
                    if seen.insert(address) {
                        addresses.push_back(address);
                        if seen.len() == MAX_ADDRESSES {
                            break;
                        }
                    }
                }
            }

            if (pending == 0 || now >= next_attempt) && !addresses.is_empty() {
                let address = addresses.pop_front().unwrap();
                spawn_attempt(
                    address,
                    self.offer_id,
                    identity.clone(),
                    sender,
                    control.clone(),
                    send.clone(),
                )?;
                pending += 1;
                next_attempt = now + FALLBACK_DELAY;
            }
            if pending == 0 && !discovering {
                break;
            }

            let wait = if !addresses.is_empty() {
                next_attempt.saturating_duration_since(Instant::now())
            } else if discovering {
                DISCOVERY_POLL.min(discovery_deadline.saturating_duration_since(Instant::now()))
            } else {
                // All candidates have been started. Wait for their results.
                drop(send);
                for result in results {
                    match result {
                        Ok(connected) => return Ok(connected),
                        Err(error) => failure = Some(error),
                    }
                }
                break;
            };
            match results.recv_timeout(wait) {
                Ok(Ok(connected)) => return Ok(connected),
                Ok(Err(error)) => {
                    pending -= 1;
                    failure = Some(error);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        Err(failure.unwrap_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "No reachable nearby Drop Portal offer",
            )
        }))
    }
}

fn spawn_attempt(
    address: SocketAddr,
    offer_id: u64,
    identity: Arc<Identity>,
    sender: PairingCode,
    control: ActiveSockets,
    reply: mpsc::Sender<io::Result<(SocketAddr, RemoteOffer)>>,
) -> io::Result<()> {
    thread::Builder::new()
        .name("gall-drop-connect".into())
        .spawn(move || {
            let result = (|| {
                let socket = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT)?;
                {
                    let mut active = control.locked();
                    let active = active.as_mut().ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::Interrupted,
                            "Nearby connection already selected",
                        )
                    })?;
                    active.insert(address, socket.try_clone()?);
                }
                let result = RemoteOffer::from_socket(&identity, socket, sender)
                    .and_then(|offer| super::verify_offer_id(offer, offer_id))
                    .map(|offer| (address, offer));
                if result.is_err() {
                    if let Some(active) = control.locked().as_mut() {
                        active.remove(&address);
                    }
                }
                result
            })();
            let _ = reply.send(result);
        })?;
    Ok(())
}

pub(super) struct Discovery {
    daemon: ServiceDaemon,
    registered: Option<String>,
}

impl Discovery {
    fn new() -> io::Result<Self> {
        Ok(Self {
            daemon: ServiceDaemon::new().map_err(io::Error::other)?,
            registered: None,
        })
    }

    pub(super) fn advertise(
        sender: PairingCode,
        recipient: PairingCode,
        offer_id: u64,
        port: u16,
    ) -> io::Result<Self> {
        let mut discovery = Self::new()?;
        let instance = format!("gall-{offer_id:016x}");
        let properties = [
            ("id", format!("{offer_id:016x}")),
            ("pair", sender.discovery_tag(recipient, offer_id)),
            ("version", PROTOCOL_VERSION.to_string()),
        ];
        let service = ServiceInfo::new(
            SERVICE,
            &instance,
            &format!("{instance}.local."),
            "",
            port,
            properties.as_slice(),
        )
        .map_err(io::Error::other)?
        .enable_addr_auto();
        let name = service.get_fullname().to_owned();
        discovery
            .daemon
            .register(service)
            .map_err(io::Error::other)?;
        discovery.registered = Some(name);
        Ok(discovery)
    }

    pub(super) fn find(
        identity: Identity,
        sender: PairingCode,
    ) -> io::Result<(SocketAddr, RemoteOffer)> {
        Self::find_matching(identity, &[sender], None, QUERY_ATTEMPTS, &[])
            .map(|(_, address, offer)| (address, offer))
    }

    pub(super) fn find_saved(
        identity: Identity,
        senders: &[PairingCode],
        ignored_offers: &[u64],
    ) -> io::Result<(PairingCode, SocketAddr, RemoteOffer)> {
        Self::find_matching(identity, senders, None, 1, ignored_offers)
    }

    pub(super) fn find_replacement(
        identity: &Identity,
        sender: PairingCode,
        offer_id: u64,
        previous: SocketAddr,
    ) -> io::Result<(SocketAddr, RemoteOffer)> {
        Self::find_matching(
            identity.clone(),
            &[sender],
            Some((offer_id, previous)),
            QUERY_ATTEMPTS,
            &[],
        )
        .map(|(_, address, offer)| (address, offer))
    }

    fn find_matching(
        identity: Identity,
        senders: &[PairingCode],
        replacement: Option<(u64, SocketAddr)>,
        attempts: usize,
        ignored_offers: &[u64],
    ) -> io::Result<(PairingCode, SocketAddr, RemoteOffer)> {
        let discovery = Self::new()?;
        let recipient = identity.pairing_code();
        let multiple = senders.len() > 1;
        let mut failure = None;
        for _ in 0..attempts {
            let events = discovery.daemon.browse(SERVICE).map_err(io::Error::other)?;
            let deadline = Instant::now() + QUERY_WINDOW;
            let mut deferred = VecDeque::new();
            let mut checked = Vec::new();
            while checked.len() < MAX_OFFERS_PER_SCAN {
                let Some(event) = deferred
                    .pop_front()
                    .or_else(|| events.recv_deadline(deadline).ok())
                else {
                    break;
                };
                let ServiceEvent::ServiceResolved(service) = event else {
                    continue;
                };
                let matched = senders.iter().copied().find_map(|sender| {
                    candidates(&service, sender, recipient, replacement)
                        .map(|offer| (sender, offer))
                });
                let Some((sender, offer)) = matched else {
                    continue;
                };
                let offer_id = offer.offer_id;
                if ignored_offers.contains(&offer_id) || checked.contains(&(sender, offer_id)) {
                    continue;
                }
                checked.push((sender, offer_id));
                // A first resolution near the query deadline can still be followed by
                // addresses from other interfaces. Keep other offers for a failed match.
                let address_deadline = deadline.max(Instant::now() + FALLBACK_DELAY);
                let result = offer.connect(identity.clone(), sender, address_deadline, || {
                    let mut addresses = Vec::new();
                    for event in std::iter::from_fn(|| events.try_recv().ok()).take(32) {
                        if let ServiceEvent::ServiceResolved(service) = &event {
                            if let Some(offer) = candidates(service, sender, recipient, replacement)
                                .filter(|offer| offer.offer_id == offer_id)
                            {
                                addresses.extend(offer.addresses);
                            } else if multiple && deferred.len() < 32 {
                                deferred.push_back(event);
                            }
                        }
                    }
                    addresses
                });
                match result {
                    Ok((address, offer)) => return Ok((sender, address, offer)),
                    Err(error) if !multiple => return Err(error),
                    Err(error) => failure = Some(error),
                }
            }
        }
        Err(failure.unwrap_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "No matching nearby Drop Portal offer",
            )
        }))
    }
}

impl Drop for Discovery {
    fn drop(&mut self) {
        if let Some(name) = &self.registered {
            if let Ok(status) = self.daemon.unregister(name) {
                let _ = status.recv_timeout(Duration::from_millis(250));
            }
        }
        let _ = self.daemon.shutdown();
    }
}

fn candidates(
    service: &ResolvedService,
    sender: PairingCode,
    recipient: PairingCode,
    replacement: Option<(u64, SocketAddr)>,
) -> Option<CandidateOffer> {
    let offer_id = service
        .get_property_val_str("id")
        .and_then(|id| u64::from_str_radix(id, 16).ok())?;
    if replacement.is_some_and(|(expected, _)| offer_id != expected) {
        return None;
    }
    if service.get_port() == 0
        || service
            .get_property_val_str("version")
            .and_then(|version| version.parse().ok())
            != Some(PROTOCOL_VERSION)
        || service.get_property_val_str("pair")
            != Some(sender.discovery_tag(recipient, offer_id).as_str())
    {
        return None;
    }
    let mut ipv4 = Vec::new();
    let mut ipv6 = Vec::new();
    for scoped in service.get_addresses() {
        let scope = match scoped {
            ScopedIp::V6(address) => address.scope_id().index,
            _ => 0,
        };
        match candidate_address(scoped.to_ip_addr(), service.get_port(), scope) {
            Some(address @ SocketAddr::V4(_)) => ipv4.push(address),
            Some(address @ SocketAddr::V6(_)) => ipv6.push(address),
            None => {}
        }
    }
    ipv4.sort_unstable();
    ipv4.dedup();
    ipv6.sort_unstable();
    ipv6.dedup();
    // Try both families before using the remaining slots on extra interfaces.
    let addresses: Vec<_> = ipv4
        .iter()
        .take(1)
        .chain(ipv6.iter().take(1))
        .chain(ipv4.iter().skip(1))
        .chain(ipv6.iter().skip(1))
        .copied()
        .filter(|address| replacement.is_none_or(|(_, previous)| *address != previous))
        .take(MAX_ADDRESSES)
        .collect();
    (!addresses.is_empty()).then_some(CandidateOffer {
        offer_id,
        addresses,
    })
}

fn candidate_address(ip: IpAddr, port: u16, scope: u32) -> Option<SocketAddr> {
    match ip {
        IpAddr::V4(address) => {
            if address.is_unspecified()
                || address.is_loopback()
                || address.is_multicast()
                || address.is_broadcast()
            {
                None
            } else {
                Some(SocketAddr::from((address, port)))
            }
        }
        IpAddr::V6(address) => {
            if let Some(mapped) = address.to_ipv4_mapped() {
                return candidate_address(IpAddr::V4(mapped), port, 0);
            }
            if address.is_unspecified()
                || address.is_loopback()
                || address.is_multicast()
                || (address.is_unicast_link_local() && scope == 0)
            {
                return None;
            }
            let scope = if address.is_unicast_link_local() {
                scope
            } else {
                0
            };
            Some(SocketAddr::V6(SocketAddrV6::new(address, port, 0, scope)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tries_other_addresses_and_cancels_the_stalled_handshake() -> io::Result<()> {
        use gall_core::drop_portal::{offer::Offer, session::OfferSession};
        use std::{
            io::Read,
            net::TcpListener,
            sync::atomic::{AtomicBool, Ordering},
        };

        let directory = tempfile::tempdir()?;
        let path = directory.path().join("offered.txt");
        std::fs::write(&path, "nearby")?;
        let sender = Identity::from_key(Identity::generate_key()?)?;
        let receiver = Identity::from_key(Identity::generate_key()?)?;
        let stalled = TcpListener::bind("127.0.0.1:0")?;
        let stalled_address = stalled.local_addr()?;
        stalled.set_nonblocking(true)?;
        let deadline = Instant::now() + Duration::from_secs(8);
        let wrong = OfferSession::bind(
            "127.0.0.1:0".parse().unwrap(),
            receiver.pairing_code(),
            deadline,
            Offer::new(1, std::slice::from_ref(&path))?,
        )?;
        let expected = OfferSession::bind(
            "127.0.0.1:0".parse().unwrap(),
            receiver.pairing_code(),
            deadline,
            Offer::new(2, &[path])?,
        )?;
        let expected_address = expected.local_addr()?;
        let candidates = CandidateOffer {
            offer_id: 2,
            addresses: vec![stalled_address],
        };
        let cancelled = AtomicBool::new(false);
        thread::scope(|scope| {
            let silent = scope.spawn(|| {
                let (mut socket, _) = loop {
                    match stalled.accept() {
                        Err(error)
                            if error.kind() == io::ErrorKind::WouldBlock
                                && Instant::now() < deadline =>
                        {
                            thread::sleep(Duration::from_millis(5));
                        }
                        result => break result?,
                    }
                };
                socket.set_nonblocking(false)?;
                socket.set_read_timeout(Some(Duration::from_secs(3)))?;
                let mut hello = Vec::new();
                socket.read_to_end(&mut hello)?;
                assert!(
                    !hello.is_empty(),
                    "the first candidate received no TLS handshake"
                );
                Ok::<_, io::Error>(())
            });
            let serving = [
                scope.spawn(|| {
                    wrong.serve_concurrent(&sender, || cancelled.load(Ordering::Relaxed), |_| {})
                }),
                scope.spawn(|| {
                    expected.serve_concurrent(&sender, || cancelled.load(Ordering::Relaxed), |_| {})
                }),
            ];
            let updates_at = Instant::now() + Duration::from_millis(60);
            let mut updates = vec![stalled_address, wrong.local_addr()?, expected_address];
            let result = candidates.connect(receiver, sender.pairing_code(), deadline, || {
                if Instant::now() >= updates_at {
                    std::mem::take(&mut updates)
                } else {
                    Vec::new()
                }
            });
            cancelled.store(true, Ordering::Relaxed);
            for worker in serving {
                worker.join().expect("offer server panicked")?;
            }
            silent.join().expect("silent server panicked")?;
            let (address, offer) = result?;
            assert_eq!(address, expected_address);
            assert_eq!(offer.id(), 2);
            Ok(())
        })
    }

    #[test]
    fn discovered_link_local_addresses_keep_their_interface() {
        let link_local = "fe80::1234".parse().unwrap();
        assert_eq!(candidate_address(link_local, 123, 0), None);
        let scoped = candidate_address(link_local, 123, 7).unwrap();
        assert_eq!(scoped.to_string(), "[fe80::1234%7]:123");
        assert_eq!(scoped.to_string().parse::<SocketAddr>().unwrap(), scoped);
    }

    #[test]
    fn global_addresses_drop_scope_and_mapped_ipv4_is_normalized() {
        let address = "fd00::1234".parse().unwrap();
        assert_eq!(
            candidate_address(address, 123, 7),
            Some("[fd00::1234]:123".parse().unwrap())
        );
        let mapped = "::ffff:192.168.1.2".parse().unwrap();
        assert_eq!(
            candidate_address(mapped, 123, 7),
            Some("192.168.1.2:123".parse().unwrap())
        );
        assert_eq!(
            candidate_address("::ffff:127.0.0.1".parse().unwrap(), 123, 7),
            None
        );
    }
}
