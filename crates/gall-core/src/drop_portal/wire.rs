//! Framed request/response messages over an authenticated, authorized stream.
//! The caller owns peer authentication, offer lifetime, timeouts and reconnects.

use std::{
    io::{self, Read, Write},
    sync::mpsc,
    thread,
};

use serde::{de::DeserializeOwned, Deserialize, Serialize};

use super::{
    offer::{Offer, OfferedEntry},
    receive::IncomingFile,
    thumbnail::{validate_png, MAX_PNG_BYTES},
    ReadRequest, MAX_READ_BYTES, PROTOCOL_VERSION,
};

const MAX_REQUEST: u32 = 1024;
const MAX_RESPONSE: u32 = 4 * 1024 * 1024;
// Keep more requests in flight on higher-latency links. Only the small
// request frames are queued here; replies still reuse one chunk buffer.
const READS_PER_BATCH: usize = 16;

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Request {
    Manifest,
    Digest {
        offer_id: u64,
        entry_id: u64,
        revision: u64,
    },
    Read(ReadRequest),
    ImagePreview {
        offer_id: u64,
        entry_id: u64,
        revision: u64,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Response {
    Manifest {
        offer_id: u64,
        entries: Vec<OfferedEntry>,
    },
    Digest {
        sha256: [u8; 32],
    },
    Data {
        length: u32,
    },
    Thumbnail {
        length: u32,
    },
    Unavailable,
}

/// Exchanges protocol versions after authenticating the stream. Both peers
/// write and flush first, then read. One connection uses a single version.
pub fn negotiate(stream: &mut (impl Read + Write)) -> io::Result<()> {
    stream.write_all(&PROTOCOL_VERSION.to_be_bytes())?;
    stream.flush()?;
    let mut version = [0; 2];
    stream.read_exact(&mut version)?;
    if u16::from_be_bytes(version) != PROTOCOL_VERSION {
        return Err(invalid("Unsupported Drop Portal protocol version"));
    }
    Ok(())
}

type ReadAheadResult = (ReadRequest, io::Result<()>, Vec<u8>);

/// Reads the next contiguous range of a file on a helper thread while the
/// current reply is encrypted and sent. Reads go through the offer, so
/// source checks and the incremental digest behave as for direct reads.
pub struct ReadAhead {
    jobs: mpsc::SyncSender<(ReadRequest, Vec<u8>)>,
    done: mpsc::Receiver<ReadAheadResult>,
    pending: bool,
    spare: Vec<u8>,
}

impl ReadAhead {
    /// The helper stops when this value is dropped; the scope joins it.
    pub fn start<'scope, 'env>(
        scope: &'scope thread::Scope<'scope, 'env>,
        offer: &'env Offer,
    ) -> io::Result<Self> {
        let (jobs, queue) = mpsc::sync_channel::<(ReadRequest, Vec<u8>)>(1);
        let (finished, done) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("gall-drop-read-ahead".into())
            .spawn_scoped(scope, move || {
                for (request, mut buffer) in queue {
                    let result = offer.read(request, &mut buffer);
                    if finished.send((request, result, buffer)).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            jobs,
            done,
            pending: false,
            spare: Vec::new(),
        })
    }

    /// Fills `buffer` with the requested range, using the prefetched copy
    /// when it matches, then starts reading the range that follows.
    fn read(
        &mut self,
        offer: &Offer,
        request: ReadRequest,
        buffer: &mut Vec<u8>,
    ) -> io::Result<()> {
        let mut ready = false;
        if self.pending {
            self.pending = false;
            if let Ok((prefetched, result, mut bytes)) = self.done.recv() {
                std::mem::swap(buffer, &mut bytes);
                self.spare = bytes;
                ready = prefetched == request && result.is_ok();
            }
        }
        if !ready {
            offer.read(request, buffer)?;
        }
        let next = request.offset + u64::from(request.length);
        let size = usize::try_from(request.entry_id)
            .ok()
            .and_then(|index| offer.manifest().get(index))
            .map_or(0, |entry| entry.size);
        if next < size {
            let following = ReadRequest {
                offset: next,
                length: (size - next).min(u64::from(request.length)) as u32,
                ..request
            };
            self.pending = self
                .jobs
                .send((following, std::mem::take(&mut self.spare)))
                .is_ok();
        }
        Ok(())
    }
}

/// Handles one request with the offer explicitly authorized for the peer.
/// An unavailable response reveals neither local paths nor filesystem errors.
pub fn serve(
    stream: &mut (impl Read + Write),
    offer: &Offer,
    buffer: &mut Vec<u8>,
) -> io::Result<()> {
    serve_request(stream, offer, buffer, None)
}

/// Like [`serve`], and overlaps the next file read with sending this reply.
pub fn serve_ahead(
    stream: &mut (impl Read + Write),
    offer: &Offer,
    buffer: &mut Vec<u8>,
    read_ahead: &mut ReadAhead,
) -> io::Result<()> {
    serve_request(stream, offer, buffer, Some(read_ahead))
}

fn serve_request(
    stream: &mut (impl Read + Write),
    offer: &Offer,
    buffer: &mut Vec<u8>,
    read_ahead: Option<&mut ReadAhead>,
) -> io::Result<()> {
    match read_frame(stream, MAX_REQUEST)? {
        Request::Manifest => write_frame(
            stream,
            &Response::Manifest {
                offer_id: offer.id(),
                entries: offer.manifest().to_vec(),
            },
            MAX_RESPONSE,
        )?,
        Request::Digest {
            offer_id,
            entry_id,
            revision,
        } => {
            let response = match offer.digest(offer_id, entry_id, revision) {
                Ok(sha256) => Response::Digest { sha256 },
                Err(_) => Response::Unavailable,
            };
            write_frame(stream, &response, MAX_RESPONSE)?;
        }
        Request::ImagePreview {
            offer_id,
            entry_id,
            revision,
        } => {
            if let Ok(png) = offer.image_preview(offer_id, entry_id, revision) {
                write_frame(
                    stream,
                    &Response::Thumbnail {
                        length: png.len() as u32,
                    },
                    MAX_RESPONSE,
                )?;
                stream.write_all(&png)?;
            } else {
                write_frame(stream, &Response::Unavailable, MAX_RESPONSE)?;
            }
        }
        Request::Read(request) => {
            let result = match read_ahead {
                Some(read_ahead) => read_ahead.read(offer, request, buffer),
                None => offer.read(request, buffer),
            };
            if result.is_ok() {
                write_frame(
                    stream,
                    &Response::Data {
                        length: request.length,
                    },
                    MAX_RESPONSE,
                )?;
                stream.write_all(buffer)?;
            } else {
                write_frame(stream, &Response::Unavailable, MAX_RESPONSE)?;
            }
        }
    }
    stream.flush()
}

pub struct Client<S> {
    stream: S,
    buffer: Vec<u8>,
    requests: Vec<u8>,
    /// The digest received with the final batch of a download.
    digest: Option<(u64, u64, u64, [u8; 32])>,
    /// Set while replies are pending. A failed exchange leaves it set, and the
    /// connection is refused for reuse so callers reconnect instead of reading
    /// stale replies.
    outstanding: bool,
}

impl<S: Read + Write> Client<S> {
    pub fn connect(mut stream: S) -> io::Result<Self> {
        negotiate(&mut stream)?;
        Ok(Self {
            stream,
            buffer: Vec::new(),
            requests: Vec::new(),
            digest: None,
            outstanding: false,
        })
    }

    pub fn manifest(&mut self) -> io::Result<(u64, Vec<OfferedEntry>)> {
        match self.request(Request::Manifest)? {
            Response::Manifest { offer_id, entries } => Ok((offer_id, entries)),
            response => Err(unexpected(response)),
        }
    }

    pub fn digest(&mut self, offer_id: u64, file: &OfferedEntry) -> io::Result<[u8; 32]> {
        if let Some((cached_offer, entry_id, revision, sha256)) = self.digest.take() {
            if (cached_offer, entry_id, revision) == (offer_id, file.entry_id, file.revision) {
                return Ok(sha256);
            }
        }
        match self.request(Request::Digest {
            offer_id,
            entry_id: file.entry_id,
            revision: file.revision,
        })? {
            Response::Digest { sha256 } => Ok(sha256),
            response => Err(unexpected(response)),
        }
    }

    pub(super) fn image_preview(
        &mut self,
        offer_id: u64,
        file: &OfferedEntry,
    ) -> io::Result<Vec<u8>> {
        match self.request(Request::ImagePreview {
            offer_id,
            entry_id: file.entry_id,
            revision: file.revision,
        })? {
            Response::Thumbnail { length } if (1..=MAX_PNG_BYTES).contains(&length) => {
                let mut png = vec![0; length as usize];
                self.stream.read_exact(&mut png)?;
                self.outstanding = false;
                validate_png(&png)?;
                Ok(png)
            }
            response => Err(unexpected(response)),
        }
    }

    pub fn read(&mut self, request: ReadRequest) -> io::Result<&[u8]> {
        if !(1..=MAX_READ_BYTES).contains(&request.length) {
            return Err(invalid("Invalid Drop Portal read length"));
        }
        self.begin()?;
        write_frame(&mut self.stream, &Request::Read(request), MAX_REQUEST)?;
        self.stream.flush()?;
        match self.read_data(request.length) {
            // An unavailable reply has no body, so the exchange is complete.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.outstanding = false;
                Err(error)
            }
            Err(error) => Err(error),
            Ok(_) => {
                self.outstanding = false;
                Ok(&self.buffer)
            }
        }
    }

    pub(super) fn read_owned(&mut self, request: ReadRequest) -> io::Result<Vec<u8>> {
        self.read(request)?;
        Ok(std::mem::take(&mut self.buffer))
    }

    fn read_data(&mut self, expected: u32) -> io::Result<&[u8]> {
        match read_frame(&mut self.stream, MAX_RESPONSE)? {
            Response::Data { length } if length == expected => {
                self.buffer.resize(length as usize, 0);
                self.stream.read_exact(&mut self.buffer)?;
                Ok(&self.buffer)
            }
            response => Err(unexpected(response)),
        }
    }

    /// Copies the remainder of an explicitly selected file. The caller retains
    /// the staging object if the stream fails and can retry with a new client.
    pub fn download(
        &mut self,
        offer_id: u64,
        file: &OfferedEntry,
        output: &mut IncomingFile,
    ) -> io::Result<()> {
        while self.download_batch(offer_id, file, output, |_| Ok(()))? {}
        Ok(())
    }

    /// Sends a bounded group of requests before waiting for replies. Each
    /// reply is staged in order using one reusable body buffer. An error
    /// can leave replies pending, so discard that connection before retrying.
    pub(super) fn download_batch(
        &mut self,
        offer_id: u64,
        file: &OfferedEntry,
        output: &mut IncomingFile,
        mut on_progress: impl FnMut(u64) -> io::Result<()>,
    ) -> io::Result<bool> {
        let start = output.received();
        if start > file.size {
            return Err(invalid("Partial download exceeds offered file size"));
        }
        if start == file.size {
            return Ok(false);
        }

        self.begin()?;
        self.requests.clear();
        let mut next = start;
        let mut lengths = [0; READS_PER_BATCH];
        for length in &mut lengths {
            if next == file.size {
                break;
            }
            *length = (file.size - next).min(u64::from(MAX_READ_BYTES)) as u32;
            append_frame(
                &mut self.requests,
                &Request::Read(ReadRequest {
                    offer_id,
                    entry_id: file.entry_id,
                    revision: file.revision,
                    offset: next,
                    length: *length,
                }),
                MAX_REQUEST,
            )?;
            next += u64::from(*length);
        }
        // The sender has hashed every range once it reaches this request,
        // so the final batch also asks for the digest without another wait.
        let with_digest = next == file.size;
        if with_digest {
            append_frame(
                &mut self.requests,
                &Request::Digest {
                    offer_id,
                    entry_id: file.entry_id,
                    revision: file.revision,
                },
                MAX_REQUEST,
            )?;
        }
        self.stream.write_all(&self.requests)?;
        self.stream.flush()?;

        self.digest = None;
        for length in lengths.into_iter().take_while(|&length| length != 0) {
            let bytes = self.read_data(length)?;
            output.append(output.received(), bytes)?;
            on_progress(output.received())?;
        }
        if with_digest {
            match read_frame(&mut self.stream, MAX_RESPONSE)? {
                Response::Digest { sha256 } => {
                    self.digest = Some((offer_id, file.entry_id, file.revision, sha256));
                }
                // Asking again reports why the digest is unavailable.
                Response::Unavailable => {}
                response => return Err(unexpected(response)),
            }
        }
        self.outstanding = false;
        Ok(true)
    }

    /// Starts an exchange on a connection without pending replies.
    fn begin(&mut self) -> io::Result<()> {
        if self.outstanding {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "Drop Portal connection has unread replies",
            ));
        }
        self.outstanding = true;
        Ok(())
    }

    /// Sends one request and reads its reply frame. A thumbnail body follows
    /// its frame, so the caller completes that exchange.
    fn request(&mut self, request: Request) -> io::Result<Response> {
        self.begin()?;
        write_frame(&mut self.stream, &request, MAX_REQUEST)?;
        self.stream.flush()?;
        let response = read_frame(&mut self.stream, MAX_RESPONSE)?;
        self.outstanding = matches!(response, Response::Thumbnail { .. });
        Ok(response)
    }

    /// Requests each whole file and its digest in one burst, so a group of
    /// small files costs one wait instead of one per file. Read the replies
    /// in the same order with [`Self::receive_whole_file`].
    pub fn request_whole_files<'a>(
        &mut self,
        offer_id: u64,
        files: impl IntoIterator<Item = &'a OfferedEntry>,
    ) -> io::Result<()> {
        self.begin()?;
        self.requests.clear();
        for file in files {
            if file.size > u64::from(MAX_READ_BYTES) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "File is too large for a whole-file request",
                ));
            }
            if file.size != 0 {
                append_frame(
                    &mut self.requests,
                    &Request::Read(ReadRequest {
                        offer_id,
                        entry_id: file.entry_id,
                        revision: file.revision,
                        offset: 0,
                        length: file.size as u32,
                    }),
                    MAX_REQUEST,
                )?;
            }
            append_frame(
                &mut self.requests,
                &Request::Digest {
                    offer_id,
                    entry_id: file.entry_id,
                    revision: file.revision,
                },
                MAX_REQUEST,
            )?;
        }
        self.stream.write_all(&self.requests)?;
        self.stream.flush()
    }

    /// Stages the next whole file requested by [`Self::request_whole_files`]
    /// and returns its digest. Pass `last` for the final file of the burst.
    pub fn receive_whole_file(
        &mut self,
        file: &OfferedEntry,
        output: &mut IncomingFile,
        last: bool,
    ) -> io::Result<[u8; 32]> {
        if output.received() != 0 {
            return Err(invalid("Whole-file download into a partial file"));
        }
        if file.size != 0 {
            let bytes = self.read_data(file.size as u32)?;
            output.append(0, bytes)?;
        }
        let response = read_frame(&mut self.stream, MAX_RESPONSE)?;
        if last {
            self.outstanding = false;
        }
        match response {
            Response::Digest { sha256 } => Ok(sha256),
            response => Err(unexpected(response)),
        }
    }
}

fn read_frame<T: DeserializeOwned>(stream: &mut impl Read, limit: u32) -> io::Result<T> {
    let mut header = [0; 4];
    stream.read_exact(&mut header)?;
    let length = u32::from_be_bytes(header);
    if length == 0 || length > limit {
        return Err(invalid("Invalid Drop Portal message length"));
    }
    let mut bytes = vec![0; length as usize];
    stream.read_exact(&mut bytes)?;
    serde_json::from_slice(&bytes)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn write_frame(stream: &mut impl Write, value: &impl Serialize, limit: u32) -> io::Result<()> {
    let mut bytes = Vec::new();
    append_frame(&mut bytes, value, limit)?;
    stream.write_all(&bytes)
}

fn append_frame(bytes: &mut Vec<u8>, value: &impl Serialize, limit: u32) -> io::Result<()> {
    let start = bytes.len();
    bytes.extend_from_slice(&[0; 4]);
    serde_json::to_writer(&mut *bytes, value)?;
    let length = bytes.len() - start - 4;
    if length > limit as usize {
        return Err(invalid("Drop Portal message exceeds the frame limit"));
    }
    bytes[start..start + 4].copy_from_slice(&(length as u32).to_be_bytes());
    Ok(())
}

fn unexpected(response: Response) -> io::Error {
    if matches!(response, Response::Unavailable) {
        io::Error::new(io::ErrorKind::NotFound, "Offered file is unavailable")
    } else {
        invalid("Unexpected Drop Portal response")
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drop_portal::secure::Identity;
    use std::{
        fs,
        net::{TcpListener, TcpStream},
        thread,
        time::Duration,
    };

    #[test]
    fn rejects_large_frames_before_reading_the_body() {
        let header = (MAX_REQUEST + 1).to_be_bytes();
        let error = read_frame::<Request>(&mut header.as_slice(), MAX_REQUEST).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn read_ahead_serves_any_range_order_and_refuses_a_broken_exchange() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("clip");
        let data: Vec<u8> = (0..3 * 1024 + 7).map(|index| (index % 251) as u8).collect();
        fs::write(&source, &data)?;
        let offer = Offer::new(9, &[source])?;
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let socket = TcpStream::connect(listener.local_addr()?)?;
        let (peer, _) = listener.accept()?;
        let timeout = Duration::from_secs(5);
        let sender_identity = Identity::from_key(Identity::generate_key()?)?;
        let receiver_identity = Identity::from_key(Identity::generate_key()?)?;
        let sender_key = sender_identity.pairing_code();
        let receiver_key = receiver_identity.pairing_code();
        // Contiguous, repeated, backwards and final ranges, then a read the
        // sender rejects in the middle of a batch.
        let ranges = [
            (0, 1024),
            (1024, 1024),
            (1024, 1024),
            (0, 512),
            (2048, 1031),
        ];

        thread::scope(|scope| {
            let offer = &offer;
            let sender = scope.spawn(move || {
                let mut peer = sender_identity.accept(peer, receiver_key, timeout)?;
                negotiate(&mut peer)?;
                thread::scope(|scope| {
                    let mut read_ahead = ReadAhead::start(scope, offer)?;
                    let mut buffer = Vec::new();
                    // The manifest, the ranges, a digest and the whole-file pair.
                    for _ in 0..1 + ranges.len() + 3 {
                        serve_ahead(&mut peer, offer, &mut buffer, &mut read_ahead)?;
                    }
                    Ok::<_, io::Error>(())
                })
            });
            let stream = receiver_identity.connect(socket, sender_key, timeout)?;
            let mut client = Client::connect(stream)?;
            let (offer_id, manifest) = client.manifest()?;
            let file = manifest[0].clone();
            for (offset, length) in ranges {
                let bytes = client.read(ReadRequest {
                    offer_id,
                    entry_id: file.entry_id,
                    revision: file.revision,
                    offset,
                    length,
                })?;
                assert_eq!(
                    bytes,
                    &data[offset as usize..(offset + u64::from(length)) as usize]
                );
            }
            // Every byte was read once, so the sender can report the digest.
            let sha256: [u8; 32] = <sha2::Sha256 as sha2::Digest>::digest(&data).into();
            assert_eq!(client.digest(offer_id, &file)?, sha256);

            // The first whole-file reply is unavailable. Its digest reply is
            // still pending, so the connection cannot serve another request.
            let changed = OfferedEntry {
                revision: file.revision + 1,
                ..file.clone()
            };
            client.request_whole_files(offer_id, [&changed])?;
            let mut output = IncomingFile::new(dir.path().join("saved"), changed.size)?;
            let error = client
                .receive_whole_file(&changed, &mut output, true)
                .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::NotFound);
            let error = client.digest(offer_id, &file).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::ConnectionAborted);
            sender.join().expect("sender panicked")
        })
    }

    #[test]
    fn selects_and_downloads_a_file_over_mutual_tls() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("clip");
        let other = dir.path().join("other");
        let target = dir.path().join("saved");
        let data = vec![42; MAX_READ_BYTES as usize * READS_PER_BATCH + 1];
        fs::write(&source, &data)?;
        fs::write(&other, b"not selected")?;
        let offer = Offer::new(72, &[source, other])?;
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let socket = TcpStream::connect(listener.local_addr()?)?;
        let (peer, _) = listener.accept()?;
        let timeout = Duration::from_secs(5);
        let sender_identity = Identity::from_key(Identity::generate_key()?)?;
        let receiver_identity = Identity::from_key(Identity::generate_key()?)?;
        let sender_key = sender_identity.pairing_code().to_string().parse()?;
        let receiver_key = receiver_identity.pairing_code().to_string().parse()?;

        thread::scope(|scope| {
            let sender = scope.spawn(move || {
                let mut peer = sender_identity.accept(peer, receiver_key, timeout)?;
                negotiate(&mut peer)?;
                let mut buffer = Vec::new();
                // One full batch, one short read, the manifest and the digest.
                for _ in 0..READS_PER_BATCH + 3 {
                    serve(&mut peer, &offer, &mut buffer)?;
                }
                Ok::<_, io::Error>(())
            });
            let stream = receiver_identity.connect(socket, sender_key, timeout)?;
            let mut client = Client::connect(stream)?;
            let (offer_id, manifest) = client.manifest()?;
            assert_eq!(manifest.len(), 2);
            let file = &manifest[0];
            assert_eq!(file.name, "clip");
            let mut output = IncomingFile::new(target.clone(), file.size)?;
            client.download(offer_id, file, &mut output)?;
            output.finish(client.digest(offer_id, file)?)?;
            sender.join().expect("sender panicked")?;
            assert_eq!(fs::read(target)?, data);
            Ok(())
        })
    }
}
