//! Local media URLs for explicitly opened Drop Portal previews.

use gall_core::util::sync::LockExt;
use std::{
    collections::HashMap,
    io,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use gall_core::{
    drop_portal::{session::MediaSource, MAX_READ_BYTES},
    fs::archive_view::stream::parse_range,
};
use serde::Serialize;
use tauri::http::{Response, StatusCode};

const MAX_MEDIA_PREVIEWS: usize = 8;
const LIFETIME: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Default)]
pub struct MediaStore(Arc<Mutex<HashMap<String, Arc<MediaSession>>>>);

struct MediaSession {
    source: Mutex<Box<MediaSource>>,
    size: u64,
    mime: &'static str,
    expires_at: Instant,
}

#[derive(Serialize)]
pub struct MediaPreview {
    kind: &'static str,
    token: String,
    mime: &'static str,
}

impl MediaStore {
    pub(super) fn open(&self, source: Box<MediaSource>) -> io::Result<MediaPreview> {
        let mut sessions = self.0.locked();
        let now = Instant::now();
        sessions.retain(|_, session| session.expires_at > now);
        if sessions.len() >= MAX_MEDIA_PREVIEWS {
            return Err(io::Error::other("Too many open Drop Portal media previews"));
        }
        let bytes = ring::rand::generate::<[u8; 16]>(&ring::rand::SystemRandom::new())
            .map_err(|_| io::Error::other("Could not generate Drop Portal media token"))?;
        let token = bytes
            .expose()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let mime = source.mime;
        sessions.insert(
            token.clone(),
            Arc::new(MediaSession {
                size: source.size,
                mime,
                source: Mutex::new(source),
                expires_at: now + LIFETIME,
            }),
        );
        Ok(MediaPreview {
            kind: "media",
            token,
            mime,
        })
    }

    pub(super) fn close(&self, token: &str) {
        self.0.locked().remove(token);
    }

    fn session(&self, token: &str) -> Option<Arc<MediaSession>> {
        let mut sessions = self.0.locked();
        let session = sessions.get(token)?;
        if Instant::now() >= session.expires_at {
            sessions.remove(token);
            return None;
        }
        Some(session.clone())
    }

    pub fn respond(&self, token: &str, range: Option<&str>, head_only: bool) -> Response<Vec<u8>> {
        let Some(session) = self.session(token) else {
            return empty(StatusCode::NOT_FOUND);
        };
        let size = session.size;
        let response = Response::builder()
            .header("Content-Type", session.mime)
            .header("Accept-Ranges", "bytes")
            .header("Cache-Control", "no-store")
            .header("X-Content-Type-Options", "nosniff");
        let (start, end, partial) = match range {
            Some(range) => {
                let Some((start, end)) = parse_range(range, size) else {
                    return response
                        .status(StatusCode::RANGE_NOT_SATISFIABLE)
                        .header("Content-Range", format!("bytes */{size}"))
                        .header("Content-Length", 0)
                        .body(Vec::new())
                        .unwrap();
                };
                (start, end, true)
            }
            None => (
                0,
                size.saturating_sub(1),
                !head_only && size > u64::from(MAX_READ_BYTES),
            ),
        };
        let end = if partial {
            end.min(start.saturating_add(u64::from(MAX_READ_BYTES) - 1))
        } else {
            end
        };
        let length = if size == 0 { 0 } else { end - start + 1 };
        let body = if head_only || length == 0 {
            Vec::new()
        } else {
            let mut source = session.source.locked();
            // The token may have been closed while this request waited for a range.
            if !self
                .session(token)
                .is_some_and(|active| Arc::ptr_eq(&active, &session))
            {
                return empty(StatusCode::NOT_FOUND);
            }
            match source.read(start, length as u32) {
                Ok(bytes) => bytes,
                Err(error) => {
                    log::debug!("Drop Portal media range unavailable: {error}");
                    return empty(StatusCode::BAD_GATEWAY);
                }
            }
        };
        let response = if partial {
            response
                .status(StatusCode::PARTIAL_CONTENT)
                .header("Content-Range", format!("bytes {start}-{end}/{size}"))
        } else {
            response.status(StatusCode::OK)
        };
        response
            .header("Content-Length", length)
            .body(body)
            .unwrap()
    }
}

fn empty(status: StatusCode) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header("Content-Length", 0)
        .body(Vec::new())
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gall_core::drop_portal::{
        offer::Offer,
        secure::Identity,
        session::{OfferSession, PreparedPreview, RemoteOffer},
    };
    use std::{fs, thread};

    #[cfg(unix)]
    #[test]
    fn loopback_routes_verified_peer_media() -> io::Result<()> {
        use std::{
            io::{Read, Write},
            net::TcpStream,
            sync::atomic::{AtomicBool, Ordering},
        };

        let directory = tempfile::tempdir()?;
        let clip = directory.path().join("clip.mp4");
        std::fs::write(&clip, b"abcdefghij")?;
        let sender = Identity::from_key(Identity::generate_key()?)?;
        let receiver = Identity::from_key(Identity::generate_key()?)?;
        let server = OfferSession::bind(
            "127.0.0.1:0".parse().unwrap(),
            receiver.pairing_code(),
            Instant::now() + Duration::from_secs(8),
            Offer::new(1, &[clip])?,
        )?;
        let address = server.local_addr()?;
        let cancelled = AtomicBool::new(false);
        thread::scope(|scope| {
            let worker = scope.spawn(|| {
                server.serve_concurrent(&sender, || cancelled.load(Ordering::Relaxed), |_| {})
            });
            let result = (|| {
                let offer = RemoteOffer::connect(&receiver, address, sender.pairing_code())?;
                let entry_id = offer.entries()[0].entry_id;
                let PreparedPreview::Media(source) =
                    offer.prepare_preview(receiver, address, entry_id)?
                else {
                    panic!("expected a peer media source");
                };
                let store = MediaStore::default();
                let preview = store.open(source)?;
                let base = crate::media_server::start(store)?;
                let url = base.strip_prefix("http://").unwrap();
                let (host, prefix) = url.split_once('/').unwrap();
                let route = format!("/{prefix}_peer/{}", preview.token);
                let request = |method: &str, host_header: &str, route: &str| {
                    let mut stream = TcpStream::connect(host)?;
                    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
                    write!(
                        stream,
                        "{method} {route} HTTP/1.1\r\nHost: {host_header}\r\nOrigin: null\r\nRange: bytes=3-5\r\n\r\n"
                    )?;
                    let mut raw = Vec::new();
                    stream.read_to_end(&mut raw)?;
                    let header_end = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
                    Ok::<_, std::io::Error>((
                        String::from_utf8_lossy(&raw[..header_end]).to_ascii_lowercase(),
                        raw.split_off(header_end),
                    ))
                };
                let (head, body) = request("GET", host, &route)?;
                assert!(head.starts_with("http/1.1 206"));
                assert!(head.contains("content-range: bytes 3-5/10\r\n"));
                assert!(head.contains("content-type: video/mp4\r\n"));
                assert!(head.contains("access-control-allow-origin: *\r\n"));
                assert_eq!(body, b"def");

                let (head, body) = request("HEAD", host, &route)?;
                assert!(head.starts_with("http/1.1 206"));
                assert!(head.contains("content-length: 3\r\n"));
                assert!(body.is_empty());
                assert!(request("GET", "example.invalid", &route)?
                    .0
                    .starts_with("http/1.1 403"));
                let wrong_token = format!("/{prefix}_peer/invalid");
                assert!(request("GET", host, &wrong_token)?
                    .0
                    .starts_with("http/1.1 404"));
                Ok(())
            })();
            cancelled.store(true, Ordering::Relaxed);
            worker.join().expect("offer server panicked")?;
            result
        })
    }

    #[test]
    fn serves_only_requested_bytes_and_revokes_the_preview_url() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("clip.mp4");
        fs::write(&path, b"abcdefghij")?;
        let sender = Identity::from_key(Identity::generate_key()?)?;
        let receiver = Identity::from_key(Identity::generate_key()?)?;
        let sender_code = sender.pairing_code();
        let server = OfferSession::bind(
            "127.0.0.1:0".parse().unwrap(),
            receiver.pairing_code(),
            Instant::now() + Duration::from_secs(8),
            Offer::new(1, &[path])?,
        )?;
        let address = server.local_addr()?;
        thread::scope(|scope| {
            let serving = scope.spawn(move || {
                for connection in 0..2 {
                    loop {
                        let checks = std::cell::Cell::new(0);
                        match server.serve_pending(&sender, || {
                            let count = checks.get() + 1;
                            checks.set(count);
                            // The initial connection serves the manifest and two ranges.
                            connection == 0 && count == 5
                        }) {
                            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                                thread::sleep(Duration::from_millis(5))
                            }
                            result => {
                                result?;
                                if connection == 0 {
                                    assert_eq!(
                                        checks.get(),
                                        5,
                                        "the preview opened an extra connection"
                                    );
                                }
                                break;
                            }
                        }
                    }
                }
                Ok::<_, io::Error>(())
            });
            let offer = RemoteOffer::connect(&receiver, address, sender_code)?;
            let entry_id = offer.entries()[0].entry_id;
            let PreparedPreview::Media(source) =
                offer.prepare_preview(receiver, address, entry_id)?
            else {
                panic!("expected a media preview");
            };
            let store = MediaStore::default();
            let preview = store.open(source)?;
            let head = store.respond(&preview.token, None, true);
            assert_eq!(head.headers()["content-length"], "10");
            assert!(head.body().is_empty());

            let partial = store.respond(&preview.token, Some("bytes=3-5"), false);
            assert_eq!(partial.status(), StatusCode::PARTIAL_CONTENT);
            assert_eq!(partial.headers()["content-range"], "bytes 3-5/10");
            assert_eq!(partial.body(), b"def");
            assert_eq!(
                store
                    .respond(&preview.token, Some("bytes=90-"), false)
                    .status(),
                StatusCode::RANGE_NOT_SATISFIABLE
            );
            let earlier = store.respond(&preview.token, Some("bytes=0-1"), false);
            assert_eq!(earlier.body(), b"ab");
            let reconnected = store.respond(&preview.token, Some("bytes=8-"), false);
            assert_eq!(reconnected.status(), StatusCode::PARTIAL_CONTENT);
            assert_eq!(reconnected.body(), b"ij");
            store.close(&preview.token);
            assert_eq!(
                store.respond(&preview.token, None, false).status(),
                StatusCode::NOT_FOUND
            );
            serving.join().expect("offer server panicked")
        })
    }
}
