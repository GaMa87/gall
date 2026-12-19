//! A Drop Portal client reading answers from a hostile peer: manifest, digests and reads.
//! Errors are fine; panics and unbounded allocations are not.
#![no_main]

use gall_core::drop_portal::wire::Client;
use gall_core::drop_portal::{ReadRequest, PROTOCOL_VERSION};
use libfuzzer_sys::fuzz_target;
use std::io::{self, Read, Write};

/// Answers with the fuzz input, after a valid version, and swallows what the client sends.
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

fuzz_target!(|data: &[u8]| {
    let mut answers = PROTOCOL_VERSION.to_be_bytes().to_vec();
    answers.extend_from_slice(data);
    let Ok(mut client) = Client::connect(Peer(&answers)) else {
        return;
    };
    let Ok((offer_id, entries)) = client.manifest() else {
        return;
    };
    for entry in entries.iter().take(4) {
        if client.digest(offer_id, entry).is_err() {
            return;
        }
        let request = ReadRequest {
            offer_id,
            entry_id: entry.entry_id,
            revision: entry.revision,
            offset: 0,
            length: 4096,
        };
        if client.read(request).is_err() {
            return;
        }
    }
});
