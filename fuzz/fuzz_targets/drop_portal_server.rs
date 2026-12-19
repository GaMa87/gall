//! A Drop Portal offer serving requests from a hostile peer. It may refuse them; it may not
//! panic or read anything but the offered file.
#![no_main]

use gall_core::drop_portal::offer::Offer;
use gall_core::drop_portal::wire::serve;
use gall_core::drop_portal::PROTOCOL_VERSION;
use libfuzzer_sys::fuzz_target;
use std::io::{self, Read, Write};
use std::sync::OnceLock;

struct Peer<'a>(&'a [u8]);

impl Read for Peer<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Write for Peer<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn offer() -> &'static Offer {
    static OFFER: OnceLock<(tempfile::TempDir, Offer)> = OnceLock::new();
    &OFFER
        .get_or_init(|| {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("offered.txt");
            std::fs::write(&file, vec![b'g'; 10_000]).unwrap();
            let offer = Offer::new(1, &[file]).unwrap();
            (dir, offer)
        })
        .1
}

fuzz_target!(|data: &[u8]| {
    let mut requests = PROTOCOL_VERSION.to_be_bytes().to_vec();
    requests.extend_from_slice(data);
    let mut peer = Peer(&requests);
    let mut buffer = Vec::new();
    if gall_core::drop_portal::wire::negotiate(&mut peer).is_err() {
        return;
    }
    for _ in 0..8 {
        if serve(&mut peer, offer(), &mut buffer).is_err() {
            return;
        }
    }
});
