//! Coordinates authorized offers and resumable transfers over real sockets.

use crate::util::sync::LockExt;
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Read, Write},
    net::{Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{mpsc, Mutex},
    thread,
    time::{Duration, Instant},
};

use base64::{engine::general_purpose::STANDARD, Engine};
use rustls::{ClientConnection, StreamOwned};
use sha2::{Digest, Sha256};
use socket2::{Domain, Protocol, Socket, Type};
use unicode_normalization::UnicodeNormalization;

use super::{
    offer::{
        is_plain_entry, open_source, Offer, OfferedEntry, MAX_OFFER_DEPTH, MAX_OFFER_PATH_BYTES,
    },
    receive::{hash_file, IncomingFile},
    secure::{Identity, PairingCode},
    thumbnail,
    wire::{self, Client},
    ReadRequest, MAX_READ_BYTES,
};

const MAX_CONNECTIONS: usize = 4;
const ACCEPT_INTERVAL: Duration = Duration::from_millis(20);
const SOCKET_TIMEOUT: Duration = Duration::from_secs(5);
const TEXT_PREVIEW_BYTES: u32 = 64 * 1024;
const TEXT_COMPARE_BYTES: u32 = 256 * 1024;
const TEXT_COMPARE_LINES: usize = 4000;

/// A listener for one offer and one confirmed recipient. Keep the listener
/// after a network failure so the recipient can connect again to this offer.
pub struct OfferSession {
    listener: TcpListener,
    recipient: PairingCode,
    expires_at: Instant,
    offer: Offer,
}

impl OfferSession {
    pub fn bind(
        address: SocketAddr,
        recipient: PairingCode,
        expires_at: Instant,
        offer: Offer,
    ) -> io::Result<Self> {
        Self::from_listener(TcpListener::bind(address)?, recipient, expires_at, offer)
    }

    /// Shares one port across IPv4 and IPv6 where supported.
    pub fn bind_nearby(
        recipient: PairingCode,
        expires_at: Instant,
        offer: Offer,
    ) -> io::Result<Self> {
        let listener =
            dual_stack_listener().or_else(|_| TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)))?;
        Self::from_listener(listener, recipient, expires_at, offer)
    }

    fn from_listener(
        listener: TcpListener,
        recipient: PairingCode,
        expires_at: Instant,
        offer: Offer,
    ) -> io::Result<Self> {
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener,
            recipient,
            expires_at,
            offer,
        })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    /// Handles pending connections one at a time. Returns WouldBlock when
    /// idle, so the caller can wait or drop the offer on user cancellation.
    /// Run on a worker because TLS and file I/O can block.
    pub fn serve_pending(
        &self,
        identity: &Identity,
        cancelled: impl Fn() -> bool,
    ) -> io::Result<()> {
        self.remaining_time()?;
        if cancelled() {
            return Ok(());
        }
        let (socket, _) = self.listener.accept()?;
        self.serve_connection(socket, identity, cancelled)
    }

    /// Serves a bounded number of independent connections for the same recipient.
    /// The listener owns their lifetime and closes every socket on cancellation.
    pub fn serve_concurrent(
        &self,
        identity: &Identity,
        cancelled: impl Fn() -> bool + Sync,
        on_error: impl Fn(io::Error),
    ) -> io::Result<()> {
        thread::scope(|scope| {
            let mut workers =
                Vec::<(TcpStream, thread::ScopedJoinHandle<'_, io::Result<()>>)>::new();
            let result = (|| {
                while !cancelled() && Instant::now() < self.expires_at {
                    let mut index = 0;
                    while index < workers.len() {
                        if workers[index].1.is_finished() {
                            let (_, worker) = workers.swap_remove(index);
                            if let Err(error) = worker.join().map_err(|_| {
                                io::Error::other("Drop Portal connection worker panicked")
                            })? {
                                on_error(error);
                            }
                        } else {
                            index += 1;
                        }
                    }
                    if workers.len() < MAX_CONNECTIONS {
                        match self.listener.accept() {
                            Ok((socket, _)) => {
                                let control = socket.try_clone()?;
                                let cancelled = &cancelled;
                                let worker = thread::Builder::new()
                                    .name("gall-drop-connection".into())
                                    .spawn_scoped(scope, move || {
                                        self.serve_connection(socket, identity, cancelled)
                                    })?;
                                workers.push((control, worker));
                                continue;
                            }
                            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                            Err(error) => return Err(error),
                        }
                    }
                    thread::sleep(ACCEPT_INTERVAL);
                }
                Ok(())
            })();
            for (socket, _) in &workers {
                let _ = socket.shutdown(Shutdown::Both);
            }
            for (_, worker) in workers {
                if worker.join().is_err() {
                    on_error(io::Error::other("Drop Portal connection worker panicked"));
                }
            }
            result
        })
    }

    fn serve_connection(
        &self,
        socket: TcpStream,
        identity: &Identity,
        cancelled: impl Fn() -> bool,
    ) -> io::Result<()> {
        socket.set_nonblocking(false)?;
        let mut stream = identity.accept(socket, self.recipient, self.remaining_time()?)?;
        wire::negotiate(&mut stream)?;
        thread::scope(|scope| {
            let mut read_ahead = wire::ReadAhead::start(scope, &self.offer)?;
            let mut buffer = Vec::new();
            while !cancelled() {
                let timeout = self.remaining_time()?;
                stream.sock.set_read_timeout(Some(timeout))?;
                stream.sock.set_write_timeout(Some(timeout))?;
                match wire::serve_ahead(&mut stream, &self.offer, &mut buffer, &mut read_ahead) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
                    Err(error) => return Err(error),
                }
            }
            stream.conn.send_close_notify();
            stream.flush()
        })
    }

    fn remaining_time(&self) -> io::Result<Duration> {
        let remaining = self.expires_at.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Drop Portal offer expired",
            ))
        } else {
            Ok(remaining.min(SOCKET_TIMEOUT))
        }
    }
}

fn dual_stack_listener() -> io::Result<TcpListener> {
    let socket = Socket::new(Domain::IPV6, Type::STREAM, Some(Protocol::TCP))?;
    socket.set_only_v6(false)?;
    socket.bind(&SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0)).into())?;
    socket.listen(16)?;
    Ok(socket.into())
}

/// One authenticated connection to the device assigned to the offer.
pub struct RemoteOffer {
    sender: PairingCode,
    offer_id: u64,
    entries: Vec<OfferedEntry>,
    client: Client<StreamOwned<ClientConnection, TcpStream>>,
}

#[derive(serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FilePreview {
    Text {
        text: Option<String>,
        truncated: bool,
    },
    Image {
        png: String,
    },
}

#[derive(serde::Serialize)]
pub struct TextComparison {
    identical: bool,
    diff: crate::fs::diff::TextDiffResult,
}

impl RemoteOffer {
    pub fn connect(
        identity: &Identity,
        address: SocketAddr,
        sender: PairingCode,
    ) -> io::Result<Self> {
        let socket = TcpStream::connect_timeout(&address, SOCKET_TIMEOUT)?;
        Self::from_socket(identity, socket, sender)
    }

    /// Authenticates a connected socket and reads its offer manifest.
    pub fn from_socket(
        identity: &Identity,
        socket: TcpStream,
        sender: PairingCode,
    ) -> io::Result<Self> {
        let mut client = Client::connect(identity.connect(socket, sender, SOCKET_TIMEOUT)?)?;
        let (offer_id, entries) = client.manifest()?;
        Ok(Self {
            sender,
            offer_id,
            entries,
            client,
        })
    }

    pub fn id(&self) -> u64 {
        self.offer_id
    }

    pub fn matches(&self, sender: PairingCode, offer_id: u64) -> bool {
        self.sender == sender && self.offer_id == offer_id
    }

    pub fn entries(&self) -> &[OfferedEntry] {
        &self.entries
    }

    pub fn plan_downloads(
        &mut self,
        identity: &Identity,
        address: SocketAddr,
        directory: &Path,
        entries: &[u64],
    ) -> io::Result<DownloadPlan> {
        let offer_id = self.offer_id;
        let sender = self.sender;
        let client = &mut self.client;
        plan_downloads(&self.entries, directory, entries, |entry, target| {
            let mut local = open_source(target)?;
            let before = local.metadata()?;
            if !before.is_file() || !is_plain_entry(&before) || before.len() != entry.size {
                return Ok(false);
            }
            // The sender already has this digest if an earlier run read the
            // complete file. An unrelated local file may not have a digest yet.
            let expected = match client.digest(offer_id, entry) {
                Err(error) if reconnectable(&error) => {
                    *client = connect_client(identity, address, sender)?;
                    client.digest(offer_id, entry)
                }
                result => result,
            };
            let expected = match expected {
                Ok(digest) => digest,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
                Err(error) => return Err(error),
            };
            let (hasher, length) = hash_file((&mut local).take(entry.size))?;
            let after = local.metadata()?;
            let actual: [u8; 32] = hasher.finalize().into();
            Ok(length == entry.size
                && after.len() == before.len()
                && after.modified()? == before.modified()?
                && actual == expected)
        })
    }

    pub fn prepare_preview(
        mut self,
        identity: Identity,
        address: SocketAddr,
        entry_id: u64,
    ) -> io::Result<PreparedPreview> {
        let file = self.file(entry_id)?;
        let mime = crate::fs::archive_view::stream::media_type(&file.name);
        if !mime.starts_with("video/") && !mime.starts_with("audio/") {
            return self.preview(entry_id).map(PreparedPreview::File);
        }
        let source = MediaSource {
            identity,
            address,
            sender: self.sender,
            request: ReadRequest {
                offer_id: self.offer_id,
                entry_id,
                revision: file.revision,
                offset: 0,
                length: 0,
            },
            size: file.size,
            mime,
            client: Some(self.client),
        };
        Ok(PreparedPreview::Media(Box::new(source)))
    }

    pub fn preview(&mut self, entry_id: u64) -> io::Result<FilePreview> {
        let file = self.file(entry_id)?;
        if thumbnail::supports_name(&file.name) {
            let file = file.clone();
            let png = self.client.image_preview(self.offer_id, &file)?;
            return Ok(FilePreview::Image {
                png: STANDARD.encode(png),
            });
        }
        let (bytes, truncated) = self.read_prefix(entry_id, TEXT_PREVIEW_BYTES)?;
        let (text, binary) = crate::preview::decode_text_sample(bytes, truncated);
        Ok(FilePreview::Text {
            text: (!binary).then_some(text),
            truncated,
        })
    }

    /// Compares the complete texts in memory. Uses the same final digest check
    /// as a saved download before returning a comparison of the remote bytes.
    pub fn compare_text(&mut self, entry_id: u64, local: &Path) -> io::Result<TextComparison> {
        if self.file(entry_id)?.size > u64::from(TEXT_COMPARE_BYTES) {
            return Err(compare_limit());
        }
        let mut local_bytes = Vec::new();
        crate::fs::open_regular(local)?
            .take(u64::from(TEXT_COMPARE_BYTES) + 1)
            .read_to_end(&mut local_bytes)?;
        if local_bytes.len() > TEXT_COMPARE_BYTES as usize {
            return Err(compare_limit());
        }
        let local_text = comparison_text(&local_bytes)?;
        let file = self.file(entry_id)?.clone();
        let (remote, _) = self.read_prefix(entry_id, TEXT_COMPARE_BYTES)?;
        let identical = local_bytes == remote;
        let actual: [u8; 32] = Sha256::digest(remote).into();
        let remote_text = comparison_text(remote)?.to_owned();
        if self.client.digest(self.offer_id, &file)? != actual {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Offered file checksum mismatch",
            ));
        }
        let diff = crate::fs::diff::diff_text(local_text, &remote_text, Default::default());
        Ok(TextComparison { identical, diff })
    }

    fn read_prefix(&mut self, entry_id: u64, limit: u32) -> io::Result<(&[u8], bool)> {
        let file = self.file(entry_id)?;
        let length = file.size.min(u64::from(limit)) as u32;
        let truncated = u64::from(length) < file.size;
        let bytes = if length == 0 {
            &[]
        } else {
            self.client.read(ReadRequest {
                offer_id: self.offer_id,
                entry_id,
                revision: file.revision,
                offset: 0,
                length,
            })?
        };
        Ok((bytes, truncated))
    }

    fn file(&self, entry_id: u64) -> io::Result<&OfferedEntry> {
        self.entries
            .iter()
            .find(|file| file.entry_id == entry_id && !file.is_directory)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Unknown offered file"))
    }

    /// The caller resolves the locally chosen target. Remote filenames
    /// are display metadata and are never interpreted as local paths here.
    pub fn select(&self, entry_id: u64, target: PathBuf) -> io::Result<Download> {
        let file = self.file(entry_id)?.clone();
        let incoming = IncomingFile::new(target, file.size)?;
        Ok(Download {
            sender: self.sender,
            offer_id: self.offer_id,
            file,
            incoming,
        })
    }

    /// Reopens only a checkpoint belonging to the authenticated offer, revision,
    /// entry and local destination. The cache directory is private app data.
    pub fn select_resumable(
        &self,
        entry_id: u64,
        target: PathBuf,
        cache: &Path,
    ) -> io::Result<Download> {
        let file = self.file(entry_id)?.clone();
        let mut key = Sha256::new();
        key.update(self.sender.to_string());
        key.update(self.offer_id.to_be_bytes());
        key.update(file.entry_id.to_be_bytes());
        key.update(file.revision.to_be_bytes());
        key.update(file.size.to_be_bytes());
        let parent = target
            .parent()
            .ok_or_else(|| io::Error::other("Missing download directory"))?;
        let name = target
            .file_name()
            .ok_or_else(|| io::Error::other("Missing download name"))?;
        let target = parent.canonicalize()?.join(name);
        key.update(target.as_os_str().as_encoded_bytes());
        let incoming = IncomingFile::reopen(target, file.size, cache, key.finalize().into())?;
        Ok(Download {
            sender: self.sender,
            offer_id: self.offer_id,
            file,
            incoming,
        })
    }

    /// Keeps the staged file across transient network failures. The same
    /// sender and offer must authenticate again before any further reads.
    pub fn copy_with_reconnect(
        self,
        identity: &Identity,
        address: SocketAddr,
        download: Download,
        cancelled: impl Fn() -> bool,
        on_progress: impl FnMut(u64),
    ) -> io::Result<(Self, u64)> {
        self.copy_following_offer(
            identity,
            address,
            download,
            cancelled,
            on_progress,
            |_, _, _| None,
        )
        .map(|(offer, _, size)| (offer, size))
    }

    /// After local reconnects fail, a discovery provider may supply a newly
    /// authenticated endpoint for the same device and offer. Staging survives
    /// this change, including when it could only be kept in a temporary file.
    pub fn copy_following_offer(
        mut self,
        identity: &Identity,
        mut address: SocketAddr,
        mut download: Download,
        cancelled: impl Fn() -> bool,
        mut on_progress: impl FnMut(u64),
        locate: impl FnOnce(PairingCode, u64, SocketAddr) -> Option<(SocketAddr, Self)>,
    ) -> io::Result<(Self, SocketAddr, u64)> {
        let mut locate = Some(locate);
        check_download_cancelled(&cancelled)?;
        let mut retries = 0;
        let staged = download.incoming.received();
        if self.sender == download.sender && self.offer_id == download.offer_id && staged != 0 {
            on_progress(staged);
        }
        loop {
            check_download_cancelled(&cancelled)?;
            if self.sender != download.sender || self.offer_id != download.offer_id {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Download belongs to another offer",
                ));
            }
            let received = download.incoming.received();
            let result = if received == download.file.size {
                match self.client.digest(self.offer_id, &download.file) {
                    Ok(digest) => {
                        check_download_cancelled(&cancelled)?;
                        download.incoming.finish(digest)?;
                        return Ok((self, address, received));
                    }
                    Err(error) => Err(error),
                }
            } else {
                self.client.download_batch(
                    self.offer_id,
                    &download.file,
                    &mut download.incoming,
                    |received| {
                        retries = 0;
                        on_progress(received);
                        check_download_cancelled(&cancelled)
                    },
                )
            };
            check_download_cancelled(&cancelled)?;
            match result {
                Ok(_) => {}
                Err(error) if reconnectable(&error) => {
                    // Discard any queued replies before retrying. Reads and the digest
                    // carry the original offer ID and file revision.
                    drop(self.client);
                    match reconnect(
                        identity,
                        address,
                        self.sender,
                        &mut retries,
                        error,
                        &cancelled,
                    ) {
                        Ok(client) => self.client = client,
                        // The old IP may have been reassigned to another device.
                        // Discovery still needs to authenticate the original peer.
                        Err(error) if error.kind() != io::ErrorKind::Interrupted => {
                            check_download_cancelled(&cancelled)?;
                            let Some((new_address, offer)) = locate
                                .take()
                                .and_then(|locate| locate(self.sender, self.offer_id, address))
                            else {
                                check_download_cancelled(&cancelled)?;
                                return Err(error);
                            };
                            if offer.sender != download.sender
                                || offer.offer_id != download.offer_id
                            {
                                return Err(error);
                            }
                            self = offer;
                            address = new_address;
                            retries = 0;
                        }
                        Err(error) => return Err(error),
                    }
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// The size of a file that `copy_whole_files` can take.
    pub fn whole_file_size(&self, entry_id: u64) -> Option<u64> {
        self.file(entry_id)
            .ok()
            .filter(|file| !file.is_directory && file.size <= WHOLE_FILE_BYTES)
            .map(|file| file.size)
    }

    /// Downloads a group of small files with one request burst and publishes
    /// each verified file, reporting its size to `on_saved`. On a network or
    /// sender error the unfinished downloads are returned in order for
    /// `copy_following_offer`, which reconnects. Errors while publishing a
    /// received file are returned directly.
    pub fn copy_whole_files(
        &mut self,
        downloads: Vec<Download>,
        mut on_saved: impl FnMut(u64),
    ) -> io::Result<Vec<Download>> {
        if downloads.iter().any(|download| {
            download.sender != self.sender
                || download.offer_id != self.offer_id
                || download.file.size > WHOLE_FILE_BYTES
                || download.incoming.received() != 0
        }) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Downloads cannot share a whole-file request",
            ));
        }
        if let Err(error) = self.client.request_whole_files(
            self.offer_id,
            downloads.iter().map(|download| &download.file),
        ) {
            log::debug!("Drop Portal whole-file request failed: {error}");
            return Ok(downloads);
        }
        let count = downloads.len();
        let client = &mut self.client;
        // Publishing syncs each file to disk. Workers do that while later
        // files are still arriving.
        let (finish, queue) = mpsc::channel::<(IncomingFile, [u8; 32], u64)>();
        let (report, finished) = mpsc::channel();
        let queue = Mutex::new(queue);
        thread::scope(|scope| {
            let workers = (0..count.min(PUBLISH_WORKERS))
                .filter(|_| {
                    let (queue, report) = (&queue, report.clone());
                    thread::Builder::new()
                        .name("gall-drop-publish".into())
                        .spawn_scoped(scope, move || loop {
                            let next = queue.locked().recv();
                            let Ok((incoming, digest, size)) = next else {
                                break;
                            };
                            let _ = report.send(incoming.finish(digest).map(|()| size));
                        })
                        .is_ok()
                })
                .count();
            drop(report);

            let mut failure = None;
            let mut publish = |result: io::Result<u64>| match result {
                Ok(size) => on_saved(size),
                Err(error) => {
                    failure.get_or_insert(error);
                }
            };
            let mut unfinished = Vec::new();
            let mut downloads = downloads.into_iter().enumerate();
            while let Some((index, mut download)) = downloads.next() {
                let last = index + 1 == count;
                match client.receive_whole_file(&download.file, &mut download.incoming, last) {
                    Ok(digest) if workers == 0 => {
                        let size = download.file.size;
                        publish(download.incoming.finish(digest).map(|()| size));
                    }
                    Ok(digest) => {
                        // Workers only stop once `finish` is dropped below.
                        let _ = finish.send((download.incoming, digest, download.file.size));
                    }
                    Err(error) => {
                        log::debug!("Drop Portal whole-file download stopped: {error}");
                        unfinished.push(download);
                        unfinished.extend(downloads.map(|(_, download)| download));
                        break;
                    }
                }
                finished.try_iter().for_each(&mut publish);
            }
            drop(finish);
            finished.iter().for_each(&mut publish);
            match failure {
                Some(error) => Err(error),
                None => Ok(unfinished),
            }
        })
    }
}

/// Files up to one read are grouped into a single request burst.
pub const WHOLE_FILE_BYTES: u64 = MAX_READ_BYTES as u64;
/// Small files synced and published in parallel.
const PUBLISH_WORKERS: usize = 4;

pub enum PreparedPreview {
    File(FilePreview),
    Media(Box<MediaSource>),
}

/// A read-only view of one media entry in a verified offer.
pub struct MediaSource {
    identity: Identity,
    address: SocketAddr,
    sender: PairingCode,
    request: ReadRequest,
    client: Option<Client<StreamOwned<ClientConnection, TcpStream>>>,
    pub size: u64,
    pub mime: &'static str,
}

impl MediaSource {
    /// Reuses the authenticated preview connection. If it has closed while
    /// idle, reauthenticate once and replay the same read-only range.
    pub fn read(&mut self, offset: u64, length: u32) -> io::Result<Vec<u8>> {
        let request = ReadRequest {
            offset,
            length,
            ..self.request
        };
        request
            .checked_range(self.request.revision, self.size)
            .map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("Invalid media range: {error:?}"),
                )
            })?;
        if let Some(mut client) = self.client.take() {
            match client.read_owned(request) {
                Ok(bytes) => {
                    self.client = Some(client);
                    return Ok(bytes);
                }
                Err(error) if reconnectable(&error) => {}
                Err(error) => return Err(error),
            }
        }
        let mut client = connect_client(&self.identity, self.address, self.sender)?;
        let bytes = client.read_owned(request)?;
        self.client = Some(client);
        Ok(bytes)
    }
}

fn compare_limit() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "Nearby text comparison is limited to 256 KiB and 4000 lines per file",
    )
}

fn comparison_text(bytes: &[u8]) -> io::Result<&str> {
    let binary = crate::preview::sample_is_binary(bytes);
    let text = std::str::from_utf8(bytes)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    if binary {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Nearby comparison requires UTF-8 text files",
        ));
    }
    if text.lines().take(TEXT_COMPARE_LINES + 1).count() > TEXT_COMPARE_LINES {
        return Err(compare_limit());
    }
    Ok(text)
}

#[derive(Debug)]
pub struct DownloadPlan {
    directories: Vec<PathBuf>,
    targets: Vec<(u64, PathBuf)>,
    verified_bytes: u64,
}

impl DownloadPlan {
    pub fn verified_bytes(&self) -> u64 {
        self.verified_bytes
    }

    /// Prepares the validated folders only after all conflicts were checked.
    pub fn prepare(self) -> io::Result<Vec<(u64, PathBuf)>> {
        for directory in self.directories {
            match fs::create_dir(&directory) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    let metadata = directory.symlink_metadata()?;
                    if !metadata.is_dir() || !is_plain_entry(&metadata) {
                        return Err(error);
                    }
                }
                Err(error) => return Err(error),
            }
        }
        Ok(self.targets)
    }
}

fn plan_downloads(
    files: &[OfferedEntry],
    directory: &Path,
    entries: &[u64],
    mut verify_existing: impl FnMut(&OfferedEntry, &Path) -> io::Result<bool>,
) -> io::Result<DownloadPlan> {
    if entries.is_empty() || entries.len() > files.len() || !directory.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid Drop Portal selection or destination",
        ));
    }
    let directory = directory.canonicalize()?;
    if !fs::metadata(&directory)?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            "Drop Portal destination must be a folder",
        ));
    }
    let mut plan = DownloadPlan {
        directories: Vec::new(),
        targets: Vec::with_capacity(entries.len()),
        verified_bytes: 0,
    };
    let mut names = HashMap::new();
    let mut selected = HashSet::new();

    for &id in entries {
        let file = files
            .iter()
            .find(|file| file.entry_id == id)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Unknown offered file"))?;
        if !selected.insert(id) {
            return Err(conflicting_name(&file.name));
        }
        if file.folders.len() > MAX_OFFER_DEPTH
            || file
                .folders
                .iter()
                .map(|name| name.len() + 1)
                .sum::<usize>()
                + file.name.len()
                > MAX_OFFER_PATH_BYTES
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Offered path is too long",
            ));
        }
        let mut target = directory.clone();
        let mut key = PathBuf::new();
        for folder in file
            .folders
            .iter()
            .chain(file.is_directory.then_some(&file.name))
        {
            append_component(&mut target, &mut key, folder)?;
            if let Some((existing, is_dir)) = names.get(&key) {
                if existing != &target || !is_dir {
                    return Err(conflicting_name(folder));
                }
                continue;
            }
            match target.symlink_metadata() {
                Ok(metadata) if metadata.is_dir() && is_plain_entry(&metadata) => {}
                Ok(_) => return Err(conflicting_name(folder)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
            plan.directories.push(target.clone());
            names.insert(key.clone(), (target.clone(), true));
        }
        if file.is_directory {
            continue;
        }
        append_component(&mut target, &mut key, &file.name)?;
        if names.insert(key, (target.clone(), false)).is_some() {
            return Err(conflicting_name(&file.name));
        }
        match target.symlink_metadata() {
            Ok(metadata)
                if metadata.is_file()
                    && is_plain_entry(&metadata)
                    && verify_existing(file, &target)? =>
            {
                plan.verified_bytes = plan.verified_bytes.saturating_add(file.size);
                continue;
            }
            Ok(_) => return Err(conflicting_name(&file.name)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        plan.targets.push((id, target));
    }
    Ok(plan)
}

fn append_component(target: &mut PathBuf, key: &mut PathBuf, name: &str) -> io::Result<()> {
    crate::fs::ops::validate_name(name)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    if cfg!(any(windows, target_os = "macos")) {
        key.push(name.to_lowercase().nfc().collect::<String>());
    } else {
        key.push(name);
    }
    target.push(name);
    Ok(())
}

fn conflicting_name(name: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("Conflicting destination name: {name}"),
    )
}

const RETRY_DELAYS: [Duration; 3] = [
    Duration::from_millis(100),
    Duration::from_millis(400),
    Duration::from_secs(1),
];

fn connect_client(
    identity: &Identity,
    address: SocketAddr,
    sender: PairingCode,
) -> io::Result<Client<StreamOwned<ClientConnection, TcpStream>>> {
    let socket = TcpStream::connect_timeout(&address, SOCKET_TIMEOUT)?;
    let stream = identity.connect(socket, sender, SOCKET_TIMEOUT)?;
    Client::connect(stream)
}

fn check_download_cancelled(cancelled: impl FnOnce() -> bool) -> io::Result<()> {
    if cancelled() {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Drop Portal transfer paused",
        ));
    }
    Ok(())
}

fn reconnect(
    identity: &Identity,
    address: SocketAddr,
    sender: PairingCode,
    retries: &mut usize,
    mut failure: io::Error,
    cancelled: impl Fn() -> bool,
) -> io::Result<Client<StreamOwned<ClientConnection, TcpStream>>> {
    while let Some(&delay) = RETRY_DELAYS.get(*retries) {
        *retries += 1;
        std::thread::sleep(delay);
        check_download_cancelled(&cancelled)?;
        match connect_client(identity, address, sender) {
            Err(error) if reconnectable(&error) => failure = error,
            result => return result,
        }
    }
    Err(failure)
}

fn reconnectable(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::ConnectionAborted
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::BrokenPipe
            | io::ErrorKind::NotConnected
            | io::ErrorKind::NetworkUnreachable
            | io::ErrorKind::HostUnreachable
            | io::ErrorKind::TimedOut
            | io::ErrorKind::WouldBlock
            | io::ErrorKind::UnexpectedEof
    )
}

pub struct Download {
    sender: PairingCode,
    offer_id: u64,
    file: OfferedEntry,
    incoming: IncomingFile,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drop_portal::MAX_READ_BYTES;
    use std::{fs, thread};

    #[test]
    fn nearby_listener_authenticates_both_families_on_one_port() -> io::Result<()> {
        use std::io::Read;

        if TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).is_err() {
            return Ok(());
        }
        let listener = dual_stack_listener()?;
        let port = listener.local_addr()?.port();
        let sender = Identity::from_key(Identity::generate_key()?)?;
        let receiver = Identity::from_key(Identity::generate_key()?)?;
        let timeout = Duration::from_secs(2);
        for address in [
            SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
            SocketAddr::from((Ipv6Addr::LOCALHOST, port)),
        ] {
            let client = TcpStream::connect_timeout(&address, timeout)?;
            let (incoming, _) = listener.accept()?;
            thread::scope(|scope| {
                let serving = scope.spawn(|| {
                    let mut stream = sender.accept(incoming, receiver.pairing_code(), timeout)?;
                    stream.write_all(b"gall")?;
                    stream.flush()
                });
                let mut stream = receiver.connect(client, sender.pairing_code(), timeout)?;
                let mut bytes = [0; 4];
                stream.read_exact(&mut bytes)?;
                assert_eq!(&bytes, b"gall");
                serving.join().expect("TLS sender panicked")
            })?;
        }
        Ok(())
    }

    #[test]
    fn download_plan_checks_all_selected_names_before_writing() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let mut files = vec![
            OfferedEntry {
                entry_id: 0,
                revision: 1,
                name: "first".into(),
                folders: vec![],
                is_directory: false,
                size: 0,
            },
            OfferedEntry {
                entry_id: 1,
                revision: 1,
                name: "second".into(),
                folders: vec![],
                is_directory: false,
                size: 0,
            },
        ];
        let root = directory.path().canonicalize()?;
        let path = root.as_path();
        assert_eq!(
            plan_downloads(&files, path, &[1, 0], |_, _| Ok(false))?.prepare()?,
            vec![(1, path.join("second")), (0, path.join("first"))]
        );
        assert_eq!(
            plan_downloads(&files, path, &[0, 0], |_, _| Ok(false))
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        fs::write(path.join("second"), b"keep")?;
        assert_eq!(
            plan_downloads(&files, path, &[0, 1], |_, _| Ok(false))
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        assert!(!path.join("first").exists());
        files[1].name = "../second".into();
        assert_eq!(
            plan_downloads(&files, path, &[1], |_, _| Ok(false))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(fs::read(path.join("second"))?, b"keep");
        Ok(())
    }

    #[test]
    fn selected_folder_files_keep_their_relative_paths() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let source = directory.path().join("project");
        fs::create_dir_all(source.join("clips"))?;
        fs::write(source.join("clips/clip.txt"), b"clip")?;
        fs::write(source.join("notes.txt"), b"notes")?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(directory.path(), source.join("outside"))?;
        let offer = Offer::new(1, &[source])?;
        assert_eq!(offer.manifest().len(), 2);
        let clip = offer
            .manifest()
            .iter()
            .find(|file| file.name == "clip.txt")
            .unwrap();
        assert_eq!(clip.folders, ["project", "clips"]);

        let destination = directory.path().join("received");
        fs::create_dir(&destination)?;
        let destination = destination.canonicalize()?;
        let plan = plan_downloads(offer.manifest(), &destination, &[clip.entry_id], |_, _| {
            Ok(false)
        })?;
        assert!(!destination.join("project").exists());
        let targets = plan.prepare()?;
        assert_eq!(
            targets,
            [(clip.entry_id, destination.join("project/clips/clip.txt"))]
        );
        assert!(destination.join("project/clips").is_dir());
        Ok(())
    }

    #[test]
    fn empty_folders_have_no_payload_and_are_created_only_if_selected() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let source = directory.path().join("project");
        fs::create_dir_all(source.join("empty"))?;
        fs::create_dir(source.join("skip"))?;
        let offer = Offer::new(1, &[source])?;
        assert_eq!(offer.manifest().len(), 2);
        let empty = offer
            .manifest()
            .iter()
            .find(|entry| entry.name == "empty")
            .unwrap();
        assert!(empty.is_directory);
        let entry_id = empty.entry_id;
        assert!(offer.digest(1, entry_id, 1).is_err());
        let target = directory.path().join("target");
        fs::create_dir(&target)?;
        let plan = plan_downloads(offer.manifest(), &target, &[entry_id], |_, _| Ok(false))?;

        assert!(plan.prepare()?.is_empty());
        assert!(target.join("project/empty").is_dir());
        assert!(!target.join("project/skip").exists());
        Ok(())
    }

    #[test]
    fn concurrent_offer_serves_another_connection_and_cancels_open_sockets() -> io::Result<()> {
        use std::sync::atomic::{AtomicBool, Ordering};

        let directory = tempfile::tempdir()?;
        let source = directory.path().join("source");
        fs::write(&source, b"nearby data")?;
        let sender = Identity::from_key(Identity::generate_key()?)?;
        let receiver = Identity::from_key(Identity::generate_key()?)?;
        let cancelled = AtomicBool::new(false);
        let server = OfferSession::bind(
            "127.0.0.1:0".parse().unwrap(),
            receiver.pairing_code(),
            Instant::now() + Duration::from_secs(10),
            Offer::new(54, &[source])?,
        )?;
        let address = server.local_addr()?;
        thread::scope(|scope| {
            let worker = scope.spawn(|| {
                server.serve_concurrent(&sender, || cancelled.load(Ordering::Relaxed), |_| {})
            });
            let clients = (|| {
                let mut first = RemoteOffer::connect(&receiver, address, sender.pairing_code())?;
                let mut second = RemoteOffer::connect(&receiver, address, sender.pairing_code())?;
                let entry_id = first.entries()[0].entry_id;
                assert_eq!(second.read_prefix(entry_id, 6)?.0, b"nearby");
                assert_eq!(first.read_prefix(entry_id, 11)?.0, b"nearby data");
                Ok::<_, io::Error>((first, second))
            })();
            cancelled.store(true, Ordering::Relaxed);
            worker.join().expect("offer server panicked")?;
            let (mut first, mut second) = clients?;
            assert!(first.client.manifest().is_err());
            assert!(second.client.manifest().is_err());
            Ok(())
        })
    }

    #[test]
    fn small_files_share_one_burst_and_fall_back_after_a_failed_reply() -> io::Result<()> {
        use std::sync::atomic::{AtomicBool, Ordering};

        let directory = tempfile::tempdir()?;
        let sources = directory.path().join("sources");
        let saved = directory.path().join("saved");
        fs::create_dir(&sources)?;
        fs::create_dir(&saved)?;
        let names = ["a", "empty", "b", "changed", "c"];
        let paths: Vec<_> = names.iter().map(|name| sources.join(name)).collect();
        for (path, name) in paths.iter().zip(names) {
            let contents = if name == "empty" {
                String::new()
            } else {
                name.repeat(1000)
            };
            fs::write(path, contents)?;
        }
        let sender = Identity::from_key(Identity::generate_key()?)?;
        let receiver = Identity::from_key(Identity::generate_key()?)?;
        let cancelled = AtomicBool::new(false);
        let server = OfferSession::bind(
            "127.0.0.1:0".parse().unwrap(),
            receiver.pairing_code(),
            Instant::now() + Duration::from_secs(10),
            Offer::new(5, &paths)?,
        )?;
        let address = server.local_addr()?;
        // The sender's file changes after the offer, so its reply is unavailable.
        thread::sleep(Duration::from_millis(20));
        fs::write(&paths[3], "different and longer")?;

        thread::scope(|scope| {
            let worker = scope.spawn(|| {
                server.serve_concurrent(&sender, || cancelled.load(Ordering::Relaxed), |_| {})
            });
            let result = (|| {
                let mut offer = RemoteOffer::connect(&receiver, address, sender.pairing_code())?;
                let downloads = offer
                    .entries()
                    .iter()
                    .map(|entry| {
                        assert!(offer.whole_file_size(entry.entry_id).is_some());
                        offer.select(entry.entry_id, saved.join(&entry.name))
                    })
                    .collect::<io::Result<Vec<_>>>()?;
                let mut published = Vec::new();
                let unfinished = offer.copy_whole_files(downloads, |size| published.push(size))?;
                // Workers publish in parallel, so sizes arrive in any order.
                published.sort_unstable();
                assert_eq!(published, [0, 1000, 1000]);
                assert_eq!(fs::read_to_string(saved.join("a"))?, "a".repeat(1000));
                assert_eq!(fs::read(saved.join("empty"))?, b"");
                assert_eq!(fs::read_to_string(saved.join("b"))?, "b".repeat(1000));
                let names: Vec<_> = unfinished.iter().map(|d| d.file.name.clone()).collect();
                assert_eq!(names, ["changed", "c"]);

                // The per-file path reconnects past the pending replies.
                let mut unfinished = unfinished.into_iter();
                let changed = unfinished.next().unwrap();
                let last = unfinished.next().unwrap();
                let (offer, size) =
                    offer.copy_with_reconnect(&receiver, address, last, || false, |_| {})?;
                assert_eq!(size, 1000);
                assert_eq!(fs::read_to_string(saved.join("c"))?, "c".repeat(1000));
                let error = offer
                    .copy_with_reconnect(&receiver, address, changed, || false, |_| {})
                    .err()
                    .expect("a changed source cannot be downloaded");
                assert_eq!(error.kind(), io::ErrorKind::NotFound);
                assert!(!saved.join("changed").exists());
                Ok::<_, io::Error>(())
            })();
            cancelled.store(true, Ordering::Relaxed);
            worker.join().expect("offer server panicked")?;
            result
        })
    }

    const CHECKPOINT_TEST_EXIT: i32 = 73;

    #[test]
    #[ignore = "spawned by the receiver process-exit regression"]
    fn checkpoint_receiver_child() -> io::Result<()> {
        let Some(root) = std::env::var_os("GALL_CHECKPOINT_TEST_ROOT") else {
            return Ok(());
        };
        let root = PathBuf::from(root);
        let address: SocketAddr = std::env::var("GALL_CHECKPOINT_TEST_ADDRESS")
            .unwrap()
            .parse()
            .unwrap();
        let sender = std::env::var("GALL_CHECKPOINT_TEST_SENDER")
            .unwrap()
            .parse()?;
        let receiver = Identity::open_or_create(&root.join("keys"))?;
        let offer = RemoteOffer::connect(&receiver, address, sender)?;
        let destination = root.join("received");
        let target = destination.join("source");
        let cache = root.join("cache");
        let entry_id = offer.entries()[0].entry_id;
        let complete_id = offer.entries()[1].entry_id;
        let complete = offer.select_resumable(complete_id, destination.join("complete"), &cache)?;
        let (mut offer, _) =
            offer.copy_with_reconnect(&receiver, address, complete, || false, |_| {})?;
        let mut download = offer.select_resumable(entry_id, target.clone(), &cache)?;
        download
            .incoming
            .append(0, offer.read_prefix(entry_id, 6)?.0)?;
        assert!(!target.exists());
        assert!(offer.select_resumable(entry_id, target, &cache).is_err());
        // Leave the connection and locked checkpoint alive. Rust destructors do not run.
        std::process::exit(CHECKPOINT_TEST_EXIT);
    }

    #[test]
    fn reopens_partial_after_receiver_process_exit() -> io::Result<()> {
        use std::sync::atomic::{AtomicBool, Ordering};

        let directory = tempfile::tempdir()?;
        let source = directory.path().join("source");
        let completed_source = directory.path().join("complete");
        let destination = directory.path().join("received");
        fs::create_dir(&destination)?;
        let destination = destination.canonicalize()?;
        let target = destination.join("source");
        let cache = directory.path().join("cache");
        super::super::receive::prepare_checkpoints(&cache)?;
        let data = b"nearby data";
        fs::write(&source, data)?;
        fs::write(&completed_source, b"saved")?;
        let sender = Identity::from_key(Identity::generate_key()?)?;
        let keys = directory.path().join("keys");
        fs::create_dir(&keys)?;
        let receiver = Identity::open_or_create(&keys)?;
        let cancelled = AtomicBool::new(false);
        let server = OfferSession::bind(
            "127.0.0.1:0".parse().unwrap(),
            receiver.pairing_code(),
            Instant::now() + Duration::from_secs(8),
            Offer::new(54, &[source, completed_source])?,
        )?;
        let address = server.local_addr()?;
        thread::scope(|scope| {
            let worker = scope.spawn(|| {
                server.serve_concurrent(&sender, || cancelled.load(Ordering::Relaxed), |_| {})
            });
            let result = (|| {
                let output = std::process::Command::new(std::env::current_exe()?)
                    .args([
                        "--ignored",
                        "--exact",
                        "drop_portal::session::tests::checkpoint_receiver_child",
                    ])
                    .env("GALL_CHECKPOINT_TEST_ROOT", directory.path())
                    .env("GALL_CHECKPOINT_TEST_ADDRESS", address.to_string())
                    .env(
                        "GALL_CHECKPOINT_TEST_SENDER",
                        sender.pairing_code().to_string(),
                    )
                    .output()?;
                assert_eq!(
                    output.status.code(),
                    Some(CHECKPOINT_TEST_EXIT),
                    "{}{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
                assert!(!target.exists());
                assert_eq!(fs::read(destination.join("complete"))?, b"saved");
                drop(receiver);

                let receiver = Identity::open_or_create(&keys)?;
                let mut offer = RemoteOffer::connect(&receiver, address, sender.pairing_code())?;
                let entry_id = offer.entries()[0].entry_id;
                let complete_id = offer.entries()[1].entry_id;
                let plan = offer.plan_downloads(
                    &receiver,
                    address,
                    &destination,
                    &[complete_id, entry_id],
                )?;
                assert_eq!(plan.verified_bytes(), 5);
                assert_eq!(plan.prepare()?, [(entry_id, target.clone())]);
                let unrelated =
                    offer.select_resumable(entry_id, directory.path().join("different"), &cache)?;
                assert_eq!(unrelated.incoming.received(), 0);
                drop(unrelated);
                let download = offer.select_resumable(entry_id, target.clone(), &cache)?;
                assert_eq!(download.incoming.received(), 6);
                let pause = AtomicBool::new(false);
                let mut offsets = Vec::new();
                let result = offer.copy_with_reconnect(
                    &receiver,
                    address,
                    download,
                    || pause.load(Ordering::Relaxed),
                    |offset| {
                        offsets.push(offset);
                        if offset == data.len() as u64 {
                            pause.store(true, Ordering::Relaxed);
                        }
                    },
                );
                assert!(matches!(result, Err(error) if error.kind() == io::ErrorKind::Interrupted));
                assert_eq!(offsets, [6, data.len() as u64]);
                assert!(!target.exists());

                let offer = RemoteOffer::connect(&receiver, address, sender.pairing_code())?;
                let download = offer.select_resumable(entry_id, target.clone(), &cache)?;
                assert_eq!(download.incoming.received(), data.len() as u64);
                let (_, size) =
                    offer.copy_with_reconnect(&receiver, address, download, || false, |_| {})?;
                assert_eq!(size, data.len() as u64);
                assert_eq!(fs::read(&target)?, data);
                Ok(())
            })();
            cancelled.store(true, Ordering::Relaxed);
            worker.join().expect("offer server panicked")?;
            result
        })
    }

    #[test]
    fn follows_the_same_offer_to_a_new_endpoint_without_rereading_staged_bytes() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let source = directory.path().join("source");
        let target = directory.path().join("target");
        let data = vec![47; MAX_READ_BYTES as usize + 11];
        fs::write(&source, &data)?;
        let sender = Identity::from_key(Identity::generate_key()?)?;
        let receiver = Identity::from_key(Identity::generate_key()?)?;
        let sender_code = sender.pairing_code();
        let receiver_code = receiver.pairing_code();
        // Windows retries a refused loopback connection for about two seconds,
        // so the three reconnects to the closed listener alone take ~7.5 s.
        let deadline = Instant::now() + Duration::from_secs(30);
        let first = OfferSession::bind(
            "127.0.0.1:0".parse().unwrap(),
            receiver_code,
            deadline,
            Offer::new(54, &[source])?,
        )?;
        let old_address = first.local_addr()?;
        let second = TcpListener::bind("127.0.0.1:0")?;
        let new_address = second.local_addr()?;
        thread::scope(|scope| {
            let serving = scope.spawn(|| {
                let checks = std::cell::Cell::new(0);
                loop {
                    match first.serve_pending(&sender, || {
                        checks.set(checks.get() + 1);
                        // Failed nonblocking accepts only increment the first check.
                        checks.get() == 4
                    }) {
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            checks.set(0);
                            thread::sleep(Duration::from_millis(5));
                        }
                        result => {
                            result?;
                            break;
                        }
                    }
                }
                let OfferSession {
                    offer, listener, ..
                } = first;
                drop(listener);
                let second = OfferSession::from_listener(second, receiver_code, deadline, offer)?;
                loop {
                    match second.serve_pending(&sender, || false) {
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                        }
                        result => return result,
                    }
                }
            });
            let offer = RemoteOffer::connect(&receiver, old_address, sender_code)?;
            let entry_id = offer.entries()[0].entry_id;
            // Deliberately use ephemeral staging to prove the data is retained
            // inside the live transfer, rather than restored by the caller.
            let download = offer.select(entry_id, target.clone())?;
            let mut offsets = Vec::new();
            let (offer, address, size) = offer.copy_following_offer(
                &receiver,
                old_address,
                download,
                || false,
                |offset| offsets.push(offset),
                |sender, id, previous| {
                    assert_eq!((sender, id, previous), (sender_code, 54, old_address));
                    RemoteOffer::connect(&receiver, new_address, sender)
                        .map(|offer| (new_address, offer))
                        .ok()
                },
            )?;
            assert_eq!(address, new_address);
            assert_eq!(offsets, [u64::from(MAX_READ_BYTES), size]);
            assert_eq!(fs::read(target)?, data);
            drop(offer);
            serving.join().expect("offer server panicked")
        })
    }

    #[test]
    fn reconnects_automatically_and_finishes_the_same_staged_file() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let source = directory.path().join("source");
        let target = directory.path().join("target");
        let data = vec![47; MAX_READ_BYTES as usize * 4 + 11];
        fs::write(&source, &data)?;
        let sender = Identity::from_key(Identity::generate_key()?)?;
        let receiver = Identity::from_key(Identity::generate_key()?)?;
        let sender_code = sender.pairing_code();
        let server = OfferSession::bind(
            "127.0.0.1:0".parse().unwrap(),
            receiver.pairing_code(),
            Instant::now() + Duration::from_secs(10),
            Offer::new(54, &[source])?,
        )?;
        let address = server.local_addr()?;
        thread::scope(|scope| {
            let accepting = scope.spawn(move || {
                for request_budget in [2, 5] {
                    loop {
                        let checks = std::cell::Cell::new(0);
                        match server.serve_pending(&sender, || {
                            let count = checks.get() + 1;
                            checks.set(count);
                            // The first connection serves a manifest and one range.
                            // The second has room for four ranges and the digest only
                            // if the transfer does not ask for another manifest.
                            count == request_budget + 2
                        }) {
                            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                                thread::sleep(Duration::from_millis(1))
                            }
                            result => {
                                result?;
                                break;
                            }
                        }
                    }
                }
                Ok::<_, io::Error>(())
            });
            let first = RemoteOffer::connect(&receiver, address, sender_code)?;
            let entry_id = first.entries()[0].entry_id;
            let download = first.select(entry_id, target.clone())?;
            let mut offsets = Vec::new();
            let (connected, completed) = first.copy_with_reconnect(
                &receiver,
                address,
                download,
                || false,
                |offset| {
                    assert!(!target.exists());
                    offsets.push(offset);
                },
            )?;
            let expected = [1, 2, 3, 4].map(|chunks| chunks * u64::from(MAX_READ_BYTES));
            assert_eq!(offsets[..4], expected);
            assert_eq!(offsets[4..], [data.len() as u64]);
            assert_eq!(completed, data.len() as u64);
            drop(connected);
            accepting.join().expect("offer server panicked")?;
            assert_eq!(fs::read(target)?, data);
            Ok(())
        })
    }
}
