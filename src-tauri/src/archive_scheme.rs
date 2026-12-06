//! `gallar://` serves video and audio inside archives by byte range (see
//! `gall_core::fs::archive_view::stream`), so a clip starts playing before it is out of
//! the archive. On Linux WebKitGTK cannot play media from a custom scheme, so the
//! loopback media server answers the same requests under `_ar/` instead.

use gall_core::fs::archive_view::stream;
use gall_core::preview::{classify, PreviewKind};
use std::path::{Path, PathBuf};

/// Largest answer to one request: players ask again for the next part.
pub const MAX_CHUNK: u64 = 4 << 20;

pub fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Opens a media member of an archive; anything else (an ordinary file, a document in
/// an archive) is refused, so the scheme cannot read files the preview would not play.
pub fn open_media(path: &Path) -> Option<stream::MemberStream> {
    let (archive, inner) = gall_core::fs::archive_view::split(path)?;
    let entry = gall_core::fs::archive_view::stat(&archive, &inner).ok()??;
    if !matches!(classify(&entry), PreviewKind::Video | PreviewKind::Audio) {
        return None;
    }
    stream::open(path).ok()
}

/// The answer to one request for `encoded` (the URL path after the scheme's host).
pub fn respond(encoded: &str, range: Option<&str>) -> tauri::http::Response<Vec<u8>> {
    let path = percent_decode(encoded.trim_start_matches('/')).map(PathBuf::from);
    let Some(s) = path.as_deref().and_then(open_media) else {
        return tauri::http::Response::builder()
            .status(404)
            .body(Vec::new())
            .unwrap();
    };
    let (status, headers, body) = stream::answer_range(&s, range, MAX_CHUNK);
    let mut b = tauri::http::Response::builder().status(status);
    for (k, v) in headers {
        b = b.header(k, v);
    }
    b.body(body).unwrap()
}
