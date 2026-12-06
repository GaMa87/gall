//! Local Drop Portal benchmark. Run with:
//! cargo test -p gall-core --release --test drop_portal_speed -- --ignored --nocapture
//!
//! This adds a fixed delay at the first response read of each client request
//! burst. It models application round-trip waits, not packet loss or link
//! bandwidth. TLS, source reads, hashing and verified destination writes are real.

use std::{
    cell::Cell,
    fs::{self, File},
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

use gall_core::drop_portal::{
    offer::{Offer, OfferedEntry},
    receive::IncomingFile,
    secure::Identity,
    session::{OfferSession, RemoteOffer, WHOLE_FILE_BYTES},
    wire, ReadRequest, MAX_READ_BYTES,
};

const FILE_MIB: u64 = 64;
const FILE_BYTES: u64 = FILE_MIB * 1024 * 1024;
/// Matches the client's request batch size.
const READS_PER_BATCH: usize = 16;
/// Matches the app's small-file group size.
const WHOLE_FILE_GROUP: usize = 64;
const SMALL_FILES: usize = 128;
const SMALL_FILE_BYTES: u64 = 256 * 1024;
const TIMEOUT: Duration = Duration::from_secs(10);

struct DelayedResponses<'a, S> {
    stream: S,
    delay: Duration,
    exchanges: &'a Cell<usize>,
    pending: bool,
}

impl<S: Read> Read for DelayedResponses<'_, S> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if self.pending {
            self.pending = false;
            self.exchanges.set(self.exchanges.get() + 1);
            if !self.delay.is_zero() {
                thread::sleep(self.delay);
            }
        }
        self.stream.read(bytes)
    }
}

impl<S: Write> Write for DelayedResponses<'_, S> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.stream.write(bytes)?;
        self.pending |= written != 0;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// One read request per reply, as before batching.
    Sequential,
    /// The download path used by the app.
    Pipelined,
}

fn measure(
    sources: &[PathBuf],
    targets: &Path,
    sender: &Identity,
    receiver: &Identity,
    delay: Duration,
    mode: Mode,
) -> io::Result<(Duration, usize, usize)> {
    let offer = Offer::new(1, sources)?;
    let chunks = |size: u64| size.div_ceil(u64::from(MAX_READ_BYTES)) as usize;
    // The manifest, then every read and one digest per file.
    let requests = 1 + offer
        .manifest()
        .iter()
        .map(|entry| chunks(entry.size) + 1)
        .sum::<usize>();
    // Client waits: one per group of small files, otherwise the digest
    // travels with the final batch of each file.
    let expected = if grouped(mode, offer.manifest()) {
        offer.manifest().len().div_ceil(WHOLE_FILE_GROUP)
    } else {
        offer
            .manifest()
            .iter()
            .map(|entry| match mode {
                Mode::Pipelined => chunks(entry.size).div_ceil(READS_PER_BATCH),
                Mode::Sequential => chunks(entry.size) + 1,
            })
            .sum()
    };
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let socket = TcpStream::connect(listener.local_addr()?)?;
    let (peer, _) = listener.accept()?;
    let exchanges = Cell::new(0);

    thread::scope(|scope| {
        let serving = scope.spawn(|| {
            let mut stream = sender.accept(peer, receiver.pairing_code(), TIMEOUT)?;
            wire::negotiate(&mut stream)?;
            thread::scope(|scope| {
                let mut read_ahead = wire::ReadAhead::start(scope, &offer)?;
                let mut buffer = Vec::new();
                for _ in 0..requests {
                    wire::serve_ahead(&mut stream, &offer, &mut buffer, &mut read_ahead)?;
                }
                Ok::<_, io::Error>(())
            })
        });
        let stream = receiver.connect(socket, sender.pairing_code(), TIMEOUT)?;
        let mut client = wire::Client::connect(DelayedResponses {
            stream,
            delay,
            exchanges: &exchanges,
            pending: false,
        })?;
        let (offer_id, entries) = client.manifest()?;
        let grouped = grouped(mode, &entries);
        exchanges.set(0);
        let start = Instant::now();
        if grouped {
            // Small files share request bursts, as in the app.
            for group in entries.chunks(WHOLE_FILE_GROUP) {
                client.request_whole_files(offer_id, group)?;
                for (index, entry) in group.iter().enumerate() {
                    let mut output = IncomingFile::new(targets.join(&entry.name), entry.size)?;
                    let digest =
                        client.receive_whole_file(entry, &mut output, index + 1 == group.len())?;
                    output.finish(digest)?;
                }
            }
        }
        for entry in entries.iter().filter(|_| !grouped) {
            let target = targets.join(&entry.name);
            let mut output = IncomingFile::new(target, entry.size)?;
            if mode == Mode::Pipelined {
                client.download(offer_id, entry, &mut output)?;
            } else {
                let mut offset = 0;
                while offset < entry.size {
                    let length = (entry.size - offset).min(u64::from(MAX_READ_BYTES)) as u32;
                    let bytes = client.read(ReadRequest {
                        offer_id,
                        entry_id: entry.entry_id,
                        revision: entry.revision,
                        offset,
                        length,
                    })?;
                    output.append(offset, bytes)?;
                    offset += u64::from(length);
                }
            }
            output.finish(client.digest(offer_id, entry)?)?;
        }
        let elapsed = start.elapsed();
        serving.join().expect("benchmark sender panicked")?;
        for entry in &entries {
            assert_eq!(fs::metadata(targets.join(&entry.name))?.len(), entry.size);
        }
        Ok((elapsed, exchanges.get(), expected))
    })
}

/// The app's receive path over a real offer listener, without added delay.
fn measure_session(
    sources: &[PathBuf],
    targets: &Path,
    sender: &Identity,
    receiver: &Identity,
) -> io::Result<Duration> {
    let cancelled = AtomicBool::new(false);
    let server = OfferSession::bind(
        "127.0.0.1:0".parse().unwrap(),
        receiver.pairing_code(),
        Instant::now() + Duration::from_secs(60),
        Offer::new(1, sources)?,
    )?;
    let address = server.local_addr()?;
    thread::scope(|scope| {
        let serving = scope.spawn(|| {
            server.serve_concurrent(sender, || cancelled.load(Ordering::Relaxed), |_| {})
        });
        let result = (|| {
            let mut offer = RemoteOffer::connect(receiver, address, sender.pairing_code())?;
            let entries: Vec<_> = offer.entries().iter().map(|entry| entry.entry_id).collect();
            let start = Instant::now();
            let planned = offer
                .plan_downloads(receiver, address, targets, &entries)?
                .prepare()?;
            let mut whole = Vec::new();
            for (entry_id, target) in planned {
                if offer.whole_file_size(entry_id).is_some() {
                    whole.push(offer.select(entry_id, target)?);
                } else {
                    let download = offer.select(entry_id, target)?;
                    offer = offer
                        .copy_with_reconnect(receiver, address, download, || false, |_| {})?
                        .0;
                }
            }
            let mut rest = whole.into_iter().peekable();
            while rest.peek().is_some() {
                let group: Vec<_> = rest.by_ref().take(WHOLE_FILE_GROUP).collect();
                assert!(offer.copy_whole_files(group, |_| {})?.is_empty());
            }
            Ok(start.elapsed())
        })();
        cancelled.store(true, Ordering::Relaxed);
        serving.join().expect("benchmark sender panicked")?;
        result
    })
}

fn grouped(mode: Mode, entries: &[OfferedEntry]) -> bool {
    mode == Mode::Pipelined && entries.iter().all(|entry| entry.size <= WHOLE_FILE_BYTES)
}

fn write_source(path: &Path, size: u64) -> io::Result<()> {
    let block: Vec<u8> = (0..4096).map(|offset| (offset % 251) as u8).collect();
    let mut file = File::create(path)?;
    for _ in 0..size / block.len() as u64 {
        file.write_all(&block)?;
    }
    file.sync_all()
}

#[test]
#[ignore = "local throughput measurement; run explicitly in release mode"]
fn measures_sequential_and_pipelined_transfers() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let large = directory.path().join("large");
    fs::create_dir(&large)?;
    let source = large.join("source");
    write_source(&source, FILE_BYTES)?;
    let small = directory.path().join("small");
    fs::create_dir(&small)?;
    let small_sources = (0..SMALL_FILES)
        .map(|index| {
            let path = small.join(format!("file-{index:03}"));
            write_source(&path, SMALL_FILE_BYTES).map(|()| path)
        })
        .collect::<io::Result<Vec<_>>>()?;
    let targets = directory.path().join("targets");

    let sender = Identity::from_key(Identity::generate_key()?)?;
    let receiver = Identity::from_key(Identity::generate_key()?)?;
    let scenarios = [
        (format!("1 x {FILE_MIB} MiB"), vec![source], FILE_MIB as f64),
        (
            format!("{SMALL_FILES} x {} KiB", SMALL_FILE_BYTES / 1024),
            small_sources,
            (SMALL_FILES as u64 * SMALL_FILE_BYTES) as f64 / (1024.0 * 1024.0),
        ),
    ];
    println!("Drop Portal: median of three verified transfers per mode");
    for (name, sources, mib) in &scenarios {
        for delay_ms in [0, 20] {
            let delay = Duration::from_millis(delay_ms);
            let mut samples = [Vec::new(), Vec::new()];
            for _ in 0..3 {
                for mode in [Mode::Sequential, Mode::Pipelined] {
                    fs::create_dir(&targets)?;
                    let (elapsed, exchanges, expected) =
                        measure(sources, &targets, &sender, &receiver, delay, mode)?;
                    assert_eq!(exchanges, expected);
                    samples[usize::from(mode == Mode::Pipelined)].push(elapsed);
                    fs::remove_dir_all(&targets)?;
                }
            }
            for (mode, runs) in ["sequential", "pipelined"].into_iter().zip(&mut samples) {
                runs.sort_unstable();
                let elapsed = runs[1].as_secs_f64();
                println!(
                    "{name:>14} | {delay_ms:>2} ms | {mode:>10} | {elapsed:.3} s | {:.1} MiB/s",
                    mib / elapsed
                );
            }
        }
        let mut runs = Vec::new();
        for _ in 0..3 {
            fs::create_dir(&targets)?;
            runs.push(measure_session(sources, &targets, &sender, &receiver)?);
            fs::remove_dir_all(&targets)?;
        }
        runs.sort_unstable();
        let elapsed = runs[1].as_secs_f64();
        println!(
            "{name:>14} |  0 ms | {:>10} | {elapsed:.3} s | {:.1} MiB/s",
            "app path",
            mib / elapsed
        );
    }
    Ok(())
}
