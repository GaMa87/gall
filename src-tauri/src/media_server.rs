//! Local HTTP server for video and audio previews on Linux.
//!
//! WebKitGTK cannot play `<video>`/`<audio>` from a custom URI scheme such as Tauri's
//! `asset://` (WebKit bug 146351): the player fails with "format or codec not supported"
//! for every file, whatever its codec. Plain `http://127.0.0.1` works, so media is served
//! from here instead. The server only listens on the loopback interface and every URL
//! carries a random token, so other local programs and web pages cannot read files
//! through it. Other platforms keep using the asset protocol.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gall_core::preview::video::{
    run_bounded, ToolRun, FF_INPUT_PROTOCOLS, PROBE_DEADLINE, STILL_DEADLINE,
};

/// Most bytes read per request head; real browsers send well under 2 KB.
const MAX_HEAD: usize = 16 * 1024;
const CHUNK: usize = 256 * 1024;
/// Maximum size of a single JPEG frame returned by `/_ff/frame/`.
const MAX_SINGLE_FRAME: usize = 8 * 1024 * 1024;
const MJPEG_BOUNDARY: &str = "gallframe";
/// Media seconds an FFmpeg stream may run ahead of real time.
const STREAM_BURST_SECS: f64 = 2.0;
/// Stereo `f32le` at 44.1 kHz.
const AUDIO_BYTES_PER_SEC: f64 = 44_100.0 * 8.0;

/// Starts the server on a free loopback port and returns the URL prefix
/// (`http://127.0.0.1:PORT/TOKEN/`). The path of the file follows, percent-encoded.
pub fn start(peer_media: crate::drop_portal::media::MediaStore) -> std::io::Result<String> {
    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))?;
    let port = listener.local_addr()?.port();
    let token = random_token()?;
    let prefix = format!("/{token}/");
    let expected_host = format!("127.0.0.1:{port}");
    std::thread::Builder::new()
        .name("media-server".into())
        .spawn({
            let prefix = prefix.clone();
            move || {
                let open = Arc::new(AtomicUsize::new(0));
                for stream in listener.incoming().flatten() {
                    // Dropping the stream closes it: a player retries, a flood ends here.
                    let Some(slot) = Slot::take(&open) else {
                        continue;
                    };
                    let prefix = prefix.clone();
                    let host = expected_host.clone();
                    let peer_media = peer_media.clone();
                    let _ =
                        std::thread::Builder::new()
                            .name("media-conn".into())
                            .spawn(move || {
                                let _slot = slot;
                                let _ = serve(stream, &prefix, &host, &peer_media);
                            });
                }
            }
        })?;
    Ok(format!("http://127.0.0.1:{port}{prefix}"))
}

fn random_token() -> std::io::Result<String> {
    let mut bytes = [0u8; 24];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

#[derive(Debug, PartialEq)]
struct Request {
    head_only: bool,
    target: String,
    range: Option<String>,
    host: Option<String>,
    origin: Option<String>,
}

fn parse_request(head: &str) -> Option<Request> {
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let method = first.next()?;
    let target = first.next()?.to_string();
    if method != "GET" && method != "HEAD" {
        return None;
    }
    let (mut range, mut host, mut origin) = (None, None, None);
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        match name.trim().to_ascii_lowercase().as_str() {
            "range" => range = Some(value.trim().to_string()),
            "host" => host = Some(value.trim().to_string()),
            "origin" => origin = Some(value.trim().to_string()),
            _ => {}
        }
    }
    Some(Request {
        head_only: method == "HEAD",
        target,
        range,
        host,
        origin,
    })
}

/// Returns CORS headers for `fetch()` requests that already passed the loopback `Host` check and
/// the per-session 192-bit secret token in the URL path. WebKitGTK sends `Origin: null` for
/// custom-scheme (`tauri://localhost`) fetches, so `*` is required after token verification.
fn cors_headers(origin: Option<&str>) -> String {
    if origin.is_some() {
        "Access-Control-Allow-Origin: *\r\n".to_string()
    } else {
        String::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct FfQuery {
    start_sec: f64,
    fps: f64,
    max_width: u32,
}

impl Default for FfQuery {
    fn default() -> Self {
        Self {
            start_sec: 0.0,
            fps: 24.0,
            max_width: 1280,
        }
    }
}

fn parse_ff_query(query: Option<&str>) -> FfQuery {
    let mut out = FfQuery::default();
    let Some(q) = query else {
        return out;
    };
    for pair in q.split('&') {
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        match k {
            "t" => {
                if let Ok(sec) = v.parse::<f64>() {
                    if sec.is_finite() {
                        out.start_sec = sec.clamp(0.0, 864_000.0);
                    }
                }
            }
            "fps" => {
                if let Ok(fps) = v.parse::<f64>() {
                    if fps.is_finite() {
                        out.fps = fps.clamp(1.0, 30.0);
                    }
                }
            }
            "w" => {
                if let Ok(w) = v.parse::<u32>() {
                    out.max_width = w.clamp(64, 1920);
                }
            }
            _ => {}
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FfMode {
    Frame,
    Video,
    Audio,
}

fn split_ff_route(rest: &str) -> (Option<FfMode>, &str) {
    if let Some(p) = rest.strip_prefix("_ff/frame/") {
        (Some(FfMode::Frame), p)
    } else if let Some(p) = rest.strip_prefix("_ff/video/") {
        (Some(FfMode::Video), p)
    } else if let Some(p) = rest.strip_prefix("_ff/audio/") {
        (Some(FfMode::Audio), p)
    } else {
        (None, rest)
    }
}

struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn ffmpeg_command(args: &[String]) -> Command {
    let argv: Vec<String> = std::iter::once("ffmpeg".to_string())
        .chain(args.iter().cloned())
        .collect();
    let wrapped = gall_core::util::hostspawn::wrap_argv(argv, None, &[]);
    let mut cmd = gall_core::util::hostspawn::host_command(&wrapped[0]);
    cmd.args(&wrapped[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// How FFmpeg decodes a video stream, fastest first.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Decode {
    /// VAAPI decode and scale; only the small output frame leaves the GPU.
    Gpu,
    /// Whatever hardware decoder FFmpeg finds, falling back to software by itself.
    Auto,
    Software,
}

/// The attempts for one video stream, in order. `scale_vaapi` ignores the display matrix,
/// so a rotated video must not take the all-GPU path.
fn decode_attempts(rotated: bool) -> &'static [Decode] {
    if rotated {
        &[Decode::Auto, Decode::Software]
    } else {
        &[Decode::Gpu, Decode::Auto, Decode::Software]
    }
}

/// Whether `ffprobe -show_entries stream_side_data=rotation -of csv=p=0` reported a turn.
fn parse_rotated(out: &str) -> bool {
    out.lines()
        .filter_map(|line| line.trim().trim_matches(',').parse::<f64>().ok())
        .any(|degrees| degrees != 0.0)
}

/// Unknown counts as rotated: the other decoders always turn the picture correctly.
fn is_rotated(path: &str) -> bool {
    let argv = [
        "ffprobe",
        "-v",
        "error",
        FF_INPUT_PROTOCOLS[0],
        FF_INPUT_PROTOCOLS[1],
        "-select_streams",
        "v:0",
        "-show_entries",
        "stream_side_data=rotation",
        "-of",
        "csv=p=0",
        path,
    ];
    let wrapped = gall_core::util::hostspawn::wrap_argv(argv.map(String::from).into(), None, &[]);
    let mut cmd = gall_core::util::hostspawn::host_command(&wrapped[0]);
    cmd.args(&wrapped[1..])
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    match run_bounded(&mut cmd, PROBE_DEADLINE, &AtomicBool::new(false), 4096) {
        ToolRun::Done {
            success: true,
            stdout,
        } => parse_rotated(&String::from_utf8_lossy(&stdout)),
        _ => true,
    }
}

fn video_args(path: &str, q: FfQuery, decode: Decode) -> Vec<String> {
    let ss = format!("{:.3}", q.start_sec);
    let fps = format!("fps={:.2}", q.fps);
    let width = format!("'min({},iw)'", q.max_width);
    let (input, vf): (&[&str], String) = match decode {
        Decode::Gpu => (
            &["-hwaccel", "vaapi", "-hwaccel_output_format", "vaapi"],
            format!("{fps},scale_vaapi=w={width}:h=-2:format=nv12,hwdownload,format=nv12"),
        ),
        Decode::Auto => (&["-hwaccel", "auto"], format!("{fps},scale={width}:-2")),
        Decode::Software => (&[], format!("{fps},scale={width}:-2")),
    };
    let mut args = vec!["-v", "error", "-nostdin"];
    args.extend_from_slice(input);
    args.extend_from_slice(&FF_INPUT_PROTOCOLS);
    args.extend_from_slice(&["-ss", &ss, "-i", path, "-an", "-sn", "-dn", "-vf", &vf]);
    args.extend_from_slice(&[
        "-pix_fmt",
        "yuvj420p",
        "-c:v",
        "mjpeg",
        "-q:v",
        "5",
        "-f",
        "mpjpeg",
        "-boundary_tag",
        MJPEG_BOUNDARY,
        "pipe:1",
    ]);
    args.into_iter().map(String::from).collect()
}

fn audio_args(path: &str, start_sec: f64) -> Vec<String> {
    let ss = format!("{start_sec:.3}");
    [
        "-v",
        "error",
        "-nostdin",
        FF_INPUT_PROTOCOLS[0],
        FF_INPUT_PROTOCOLS[1],
        "-ss",
        &ss,
        "-i",
        path,
        "-vn",
        "-sn",
        "-dn",
        "-ac",
        "2",
        "-ar",
        "44100",
        "-f",
        "f32le",
        "-acodec",
        "pcm_f32le",
        "pipe:1",
    ]
    .map(String::from)
    .into()
}

/// Holds an FFmpeg stream to playback speed. WebKitGTK's `fetch()` applies no backpressure: it
/// buffers everything the server sends, however slowly the page reads. Unpaced, FFmpeg turns a
/// film into gigabytes of PCM and JPEG within seconds and the web process aborts. Pacing here,
/// rather than with `-readrate`, also works with FFmpeg releases that lack that option.
enum Pacer {
    Audio {
        bytes: u64,
    },
    Video {
        fps: f64,
        frames: u64,
        /// End of the previous chunk, in case a boundary is split between two.
        tail: Vec<u8>,
    },
}

impl Pacer {
    fn video(fps: f64) -> Self {
        Self::Video {
            fps,
            frames: 0,
            tail: Vec::new(),
        }
    }

    fn sent(&mut self, chunk: &[u8]) {
        match self {
            Self::Audio { bytes } => *bytes += chunk.len() as u64,
            Self::Video { frames, tail, .. } => {
                let boundary = MJPEG_BOUNDARY.as_bytes();
                tail.extend_from_slice(chunk);
                *frames += tail
                    .windows(boundary.len())
                    .filter(|w| *w == boundary)
                    .count() as u64;
                // Too short to hold a whole boundary, so none is counted twice.
                tail.drain(..tail.len().saturating_sub(boundary.len() - 1));
            }
        }
    }

    /// How long to hold the next chunk, `elapsed` after the first one. A decoder that falls
    /// behind real time is never delayed.
    fn delay(&self, elapsed: Duration) -> Duration {
        let media = match self {
            Self::Audio { bytes } => *bytes as f64 / AUDIO_BYTES_PER_SEC,
            Self::Video { fps, frames, .. } => *frames as f64 / fps,
        };
        Duration::from_secs_f64((media - STREAM_BURST_SECS).max(0.0)).saturating_sub(elapsed)
    }
}

fn serve_ffmpeg(
    stream: &mut TcpStream,
    mode: FfMode,
    path: &Path,
    q: FfQuery,
    head_only: bool,
    cors: &str,
) -> std::io::Result<()> {
    let path_str = path.to_string_lossy().into_owned();
    let ss = format!("{:.3}", q.start_sec);
    let scale = format!("scale='min({},iw)':-2", q.max_width);
    match mode {
        FfMode::Frame => {
            let args = vec![
                "-v".into(),
                "error".into(),
                "-nostdin".into(),
                FF_INPUT_PROTOCOLS[0].into(),
                FF_INPUT_PROTOCOLS[1].into(),
                "-ss".into(),
                ss,
                "-i".into(),
                path_str,
                "-an".into(),
                "-sn".into(),
                "-dn".into(),
                "-frames:v".into(),
                "1".into(),
                "-vf".into(),
                scale,
                "-pix_fmt".into(),
                "yuvj420p".into(),
                "-c:v".into(),
                "mjpeg".into(),
                "-q:v".into(),
                "4".into(),
                "-f".into(),
                "image2pipe".into(),
                "pipe:1".into(),
            ];
            let jpeg = match run_bounded(
                &mut ffmpeg_command(&args),
                STILL_DEADLINE,
                &AtomicBool::new(false),
                MAX_SINGLE_FRAME,
            ) {
                ToolRun::Missing => return reply(stream, "503 Service Unavailable", cors),
                ToolRun::Done { stdout, .. } if !stdout.is_empty() => stdout,
                _ => return reply(stream, "404 Not Found", cors),
            };
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n{cors}\r\n",
                jpeg.len()
            );
            stream.write_all(head.as_bytes())?;
            if !head_only {
                stream.write_all(&jpeg)?;
            }
            Ok(())
        }
        FfMode::Video | FfMode::Audio => {
            // Always use `application/octet-stream` + RFC 9112 chunked transfer: WebKitGTK/libsoup3
            // aborts `fetch()` ReadableStream on `multipart/x-mixed-replace` or unframed HTTP/1.1
            // bodies with `TypeError: Load failed`.
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nTransfer-Encoding: chunked\r\nCache-Control: no-store\r\nConnection: close\r\n{cors}\r\n"
            );
            if head_only {
                return stream.write_all(head.as_bytes());
            }
            let (attempts, mut pacer) = if mode == FfMode::Video {
                let attempts = decode_attempts(is_rotated(&path_str))
                    .iter()
                    .map(|&decode| video_args(&path_str, q, decode))
                    .collect();
                (attempts, Pacer::video(q.fps))
            } else {
                (
                    vec![audio_args(&path_str, q.start_sec)],
                    Pacer::Audio { bytes: 0 },
                )
            };
            let mut buf = vec![0u8; 32 * 1024];
            // A decoder this machine or file cannot use ends without output: try the next.
            let mut running = None;
            for args in &attempts {
                let Ok(child) = ffmpeg_command(args).spawn() else {
                    return reply(stream, "503 Service Unavailable", cors);
                };
                let mut guard = KillOnDrop(child);
                let Some(mut stdout) = guard.0.stdout.take() else {
                    return reply(stream, "500 Internal Server Error", cors);
                };
                let n = stdout.read(&mut buf)?;
                if n > 0 {
                    running = Some((guard, stdout, n));
                    break;
                }
            }
            stream.write_all(head.as_bytes())?;
            if let Some((_guard, mut stdout, mut n)) = running {
                let started = Instant::now();
                while n > 0 {
                    std::thread::sleep(pacer.delay(started.elapsed()));
                    let chunk_head = format!("{n:x}\r\n");
                    if stream.write_all(chunk_head.as_bytes()).is_err()
                        || stream.write_all(&buf[..n]).is_err()
                        || stream.write_all(b"\r\n").is_err()
                    {
                        return Ok(());
                    }
                    pacer.sent(&buf[..n]);
                    n = stdout.read(&mut buf)?;
                }
            }
            let _ = stream.write_all(b"0\r\n\r\n");
            let _ = stream.flush();
            Ok(())
        }
    }
}

fn percent_decode(s: &str) -> Option<Vec<u8>> {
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
    Some(out)
}

/// First byte range of a `Range: bytes=a-b` header (`a-`, `-n` included), clamped to the
/// file. `None` means unsatisfiable; the whole-file case is the caller's (no header).
fn parse_range(header: &str, len: u64) -> Option<(u64, u64)> {
    let spec = header.trim().strip_prefix("bytes=")?;
    let first = spec.split(',').next()?.trim();
    let (a, b) = first.split_once('-')?;
    if len == 0 {
        return None;
    }
    let (start, end) = if a.is_empty() {
        let n: u64 = b.parse().ok()?;
        if n == 0 {
            return None;
        }
        (len.saturating_sub(n), len - 1)
    } else {
        let start: u64 = a.parse().ok()?;
        let end = if b.is_empty() {
            len - 1
        } else {
            b.parse::<u64>().ok()?.min(len - 1)
        };
        (start, end)
    };
    (start <= end && start < len).then_some((start, end))
}

fn content_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("mp4" | "m4v") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mkv") => "video/x-matroska",
        Some("mov") => "video/quicktime",
        Some("ogv") => "video/ogg",
        Some("avi") => "video/x-msvideo",
        Some("mp3") => "audio/mpeg",
        Some("ogg" | "oga" | "opus") => "audio/ogg",
        Some("wav") => "audio/wav",
        Some("flac") => "audio/flac",
        Some("m4a") => "audio/mp4",
        Some("aac") => "audio/aac",
        _ => "application/octet-stream",
    }
}

/// Connections served at once. A video element opens a few range requests; a local
/// program that opens thousands and never finishes them must not exhaust the threads.
const MAX_CONNECTIONS: usize = 64;

/// How long a client may take to send the whole request head (each read also has its own
/// timeout, so one byte every few seconds cannot hold a connection open for minutes).
const HEAD_DEADLINE: Duration = Duration::from_secs(15);

/// One of the [`MAX_CONNECTIONS`] places, given back when dropped.
struct Slot(Arc<AtomicUsize>);

impl Slot {
    fn take(open: &Arc<AtomicUsize>) -> Option<Slot> {
        let slot = Slot(open.clone());
        // Over the limit, dropping `slot` gives the place back.
        (open.fetch_add(1, Ordering::AcqRel) < MAX_CONNECTIONS).then_some(slot)
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Reads from the socket until `deadline`, then fails with `TimedOut`.
struct UntilDeadline {
    stream: TcpStream,
    deadline: Instant,
    per_read: Option<Duration>,
}

impl Read for UntilDeadline {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let left = self
            .deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or(std::io::ErrorKind::TimedOut)?;
        let timeout = self.per_read.map_or(left, |t| t.min(left));
        self.stream.set_read_timeout(Some(timeout))?;
        self.stream.read(buf)
    }
}

fn read_head(stream: &mut TcpStream) -> std::io::Result<Option<String>> {
    read_head_within(stream, HEAD_DEADLINE)
}

fn read_head_within(stream: &mut TcpStream, limit: Duration) -> std::io::Result<Option<String>> {
    let per_read = stream.read_timeout()?;
    let mut reader = BufReader::new(UntilDeadline {
        stream: stream.try_clone()?,
        deadline: Instant::now() + limit,
        per_read,
    });
    let mut head = String::new();
    loop {
        let remaining = MAX_HEAD.saturating_sub(head.len());
        let mut line = String::new();
        let n = reader
            .by_ref()
            .take(remaining as u64 + 1)
            .read_line(&mut line)?;
        if n == 0 {
            return Ok(None);
        }
        let blank = line == "\r\n" || line == "\n";
        let normalized = line.replace("\r\n", "\n").replace('\n', "\r\n");
        if head.len() + normalized.len() > MAX_HEAD {
            return Ok(None);
        }
        head.push_str(&normalized);
        if blank {
            stream.set_read_timeout(per_read)?;
            return Ok(Some(head));
        }
    }
}

fn reply(stream: &mut TcpStream, status: &str, extra: &str) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n{extra}\r\n"
    )
}

/// Video or audio inside an archive (`_ar/<path>`), by range (see `archive_scheme`).
fn serve_archive_member(
    stream: &mut TcpStream,
    encoded: &str,
    req: &Request,
    cors: &str,
) -> std::io::Result<()> {
    let path = crate::archive_scheme::percent_decode(encoded)
        .map(|p| format!("/{}", p.trim_start_matches('/')));
    let Some(member) = path
        .as_deref()
        .and_then(|p| crate::archive_scheme::open_media(Path::new(p)))
    else {
        return reply(stream, "404 Not Found", cors);
    };
    let (status, headers, body) = gall_core::fs::archive_view::stream::answer_range(
        &member,
        req.range.as_deref(),
        crate::archive_scheme::MAX_CHUNK,
    );
    let reason = match status {
        200 => "OK",
        206 => "Partial Content",
        416 => "Range Not Satisfiable",
        _ => "Internal Server Error",
    };
    let mut out = format!("HTTP/1.1 {status} {reason}\r\n");
    for (k, v) in headers {
        out.push_str(&format!("{k}: {v}\r\n"));
    }
    out.push_str(&format!(
        "Content-Length: {}\r\nConnection: close\r\n{cors}\r\n",
        body.len()
    ));
    stream.write_all(out.as_bytes())?;
    if !req.head_only {
        stream.write_all(&body)?;
    }
    Ok(())
}

fn serve(
    mut stream: TcpStream,
    prefix: &str,
    expected_host: &str,
    peer_media: &crate::drop_portal::media::MediaStore,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(30)))?;
    let Some(head) = read_head(&mut stream)? else {
        return reply(&mut stream, "400 Bad Request", "");
    };
    let Some(req) = parse_request(&head) else {
        return reply(
            &mut stream,
            "405 Method Not Allowed",
            "Allow: GET, HEAD\r\n",
        );
    };
    // A web page that rebinds its own name to 127.0.0.1 sends a different Host.
    if req.host.as_deref() != Some(expected_host) {
        return reply(&mut stream, "403 Forbidden", "");
    }
    let Some(rest) = strip_token(&req.target, prefix) else {
        return reply(&mut stream, "403 Forbidden", "");
    };
    let cors = cors_headers(req.origin.as_deref());
    let rest_no_hash = rest.split('#').next().unwrap_or("");
    let (route_path, query) = match rest_no_hash.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (rest_no_hash, None),
    };
    if let Some(token) = route_path.strip_prefix("_peer/") {
        let response = peer_media.respond(token, req.range.as_deref(), req.head_only);
        let status = response.status();
        write!(
            stream,
            "HTTP/1.1 {} {}\r\n",
            status.as_u16(),
            status.canonical_reason().unwrap_or("")
        )?;
        for (key, value) in response.headers() {
            if let Ok(value) = value.to_str() {
                write!(stream, "{key}: {value}\r\n")?;
            }
        }
        write!(stream, "Connection: close\r\n{cors}\r\n")?;
        return stream.write_all(response.body());
    }
    if let Some(encoded) = route_path.strip_prefix("_ar/") {
        return serve_archive_member(&mut stream, encoded, &req, &cors);
    }
    let (ff_mode, encoded_path) = split_ff_route(route_path);
    let Some(path) = percent_decode(encoded_path).and_then(|b| String::from_utf8(b).ok()) else {
        return reply(&mut stream, "400 Bad Request", &cors);
    };
    // The path is absolute; the URL may or may not repeat the slash after the token.
    let path = format!("/{}", path.trim_start_matches('/'));
    let path = Path::new(&path);
    // Checked before opening: opening a FIFO would block this thread.
    let len = match std::fs::metadata(path) {
        Ok(m) if m.is_file() => m.len(),
        _ => return reply(&mut stream, "404 Not Found", &cors),
    };
    if let Some(mode) = ff_mode {
        let q = parse_ff_query(query);
        return serve_ffmpeg(&mut stream, mode, path, q, req.head_only, &cors);
    }
    let Some(mut file) = open_regular(path) else {
        return reply(&mut stream, "404 Not Found", &cors);
    };
    // The size of the file as opened, not as it was before: it may have been replaced since.
    let len = file.metadata().map_or(len, |m| m.len());
    let (status, start, end) = match &req.range {
        None => ("200 OK", 0, len.saturating_sub(1)),
        Some(r) => match parse_range(r, len) {
            Some((s, e)) => ("206 Partial Content", s, e),
            None => {
                return reply(
                    &mut stream,
                    "416 Range Not Satisfiable",
                    &format!("Content-Range: bytes */{len}\r\n{cors}"),
                )
            }
        },
    };
    let count = if len == 0 { 0 } else { end - start + 1 };
    let mut out = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {}\r\nContent-Length: {count}\r\nAccept-Ranges: bytes\r\nCache-Control: no-store\r\nConnection: close\r\n{cors}",
        content_type(path)
    );
    if status.starts_with("206") {
        out.push_str(&format!("Content-Range: bytes {start}-{end}/{len}\r\n"));
    }
    out.push_str("\r\n");
    stream.write_all(out.as_bytes())?;
    if req.head_only || count == 0 {
        return Ok(());
    }
    file.seek(SeekFrom::Start(start))?;
    let mut left = count;
    let mut buf = vec![0u8; CHUNK];
    while left > 0 {
        let n = file.read(&mut buf[..left.min(CHUNK as u64) as usize])?;
        if n == 0 {
            // The file shrank while it was sent. An error drops the connection, so the
            // player sees a cut response rather than a complete one with missing bytes.
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "the file got shorter while it was sent",
            ));
        }
        // The player closes the connection when it seeks; that is not an error.
        stream.write_all(&buf[..n])?;
        left -= n as u64;
    }
    Ok(())
}

/// `target` after `prefix` (`/<token>/`), compared in constant time so the answer's timing says
/// nothing about how much of a guessed token was right.
fn strip_token<'a>(target: &'a str, prefix: &str) -> Option<&'a str> {
    let head = target.as_bytes().get(..prefix.len())?;
    let differ = head
        .iter()
        .zip(prefix.as_bytes())
        .fold(0u8, |acc, (a, b)| acc | (a ^ b));
    // The prefix is ASCII, so equal bytes end on a character boundary.
    (differ == 0).then(|| &target[prefix.len()..])
}

/// Opens `path` only if it is a regular file. On Unix it opens without waiting, so a file
/// replaced by a FIFO after the first check cannot hold this thread, and checks the type of
/// what was opened.
fn open_regular(path: &Path) -> Option<File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path).ok()?;
    file.metadata().ok()?.is_file().then_some(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_token_must_match_whole() {
        assert_eq!(strip_token("/abc/x.mp4", "/abc/"), Some("x.mp4"));
        assert_eq!(strip_token("/abd/x.mp4", "/abc/"), None);
        assert_eq!(strip_token("/ab", "/abc/"), None);
        assert_eq!(strip_token("/abc/", "/abc/"), Some(""));
        assert_eq!(strip_token("/é/", "/ab/"), None);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_fifo_is_refused_without_waiting_for_a_writer() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("pipe");
        let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        // SAFETY: `c` is a valid NUL-terminated path that outlives the call.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        let started = std::time::Instant::now();
        assert!(open_regular(&fifo).is_none());
        assert!(started.elapsed() < Duration::from_secs(2));
        let file = dir.path().join("f.bin");
        std::fs::write(&file, b"data").unwrap();
        assert!(open_regular(&file).is_some());
    }

    #[test]
    fn ranges() {
        assert_eq!(parse_range("bytes=0-1445", 10_000), Some((0, 1445)));
        assert_eq!(parse_range("bytes=9000-", 10_000), Some((9000, 9999)));
        assert_eq!(parse_range("bytes=-500", 10_000), Some((9500, 9999)));
        assert_eq!(parse_range("bytes=0-99999", 10_000), Some((0, 9999)));
        assert_eq!(parse_range("bytes=0-1,5-9", 10_000), Some((0, 1)));
        assert_eq!(parse_range("bytes=10000-", 10_000), None);
        assert_eq!(parse_range("bytes=5-2", 10_000), None);
        assert_eq!(parse_range("bytes=0-", 0), None);
        assert_eq!(parse_range("items=0-1", 10), None);
    }

    #[test]
    fn decodes_percent_escapes() {
        assert_eq!(
            percent_decode("/a%20b/%C4%8D.mp4").unwrap(),
            "/a b/č.mp4".as_bytes()
        );
        assert!(percent_decode("/bad%2").is_none());
        assert!(percent_decode("/bad%zz").is_none());
    }

    #[test]
    fn parses_request_head() {
        let r =
            parse_request("GET /t/x.mp4 HTTP/1.1\r\nHost: 127.0.0.1:1\r\nRange: bytes=0-1\r\n\r\n")
                .unwrap();
        assert_eq!(r.target, "/t/x.mp4");
        assert_eq!(r.range.as_deref(), Some("bytes=0-1"));
        assert_eq!(r.host.as_deref(), Some("127.0.0.1:1"));
        assert!(!r.head_only);
        assert!(parse_request("POST / HTTP/1.1\r\n\r\n").is_none());
    }

    #[test]
    fn parses_ff_routes_queries_and_cors_origins() {
        assert_eq!(
            split_ff_route("_ff/video/home/u/a.mp4"),
            (Some(FfMode::Video), "home/u/a.mp4")
        );
        assert_eq!(
            split_ff_route("_ff/frame/home/u/a.mp4"),
            (Some(FfMode::Frame), "home/u/a.mp4")
        );
        assert_eq!(
            split_ff_route("_ff/audio/home/u/a.flac"),
            (Some(FfMode::Audio), "home/u/a.flac")
        );
        assert_eq!(split_ff_route("home/u/a.mp4"), (None, "home/u/a.mp4"));

        assert_eq!(
            parse_ff_query(Some("t=3.5&fps=24&w=960")),
            FfQuery {
                start_sec: 3.5,
                fps: 24.0,
                max_width: 960,
            }
        );
        assert_eq!(
            parse_ff_query(Some("t=-5&fps=999&w=10")),
            FfQuery {
                start_sec: 0.0,
                fps: 30.0,
                max_width: 64,
            }
        );
        assert_eq!(parse_ff_query(None), FfQuery::default());

        assert_eq!(
            cors_headers(Some("http://tauri.localhost")),
            "Access-Control-Allow-Origin: *\r\n"
        );
        assert_eq!(
            cors_headers(Some("null")),
            "Access-Control-Allow-Origin: *\r\n"
        );
        assert!(cors_headers(None).is_empty());
    }

    #[test]
    fn rotated_video_skips_the_all_gpu_decoder() {
        assert!(parse_rotated("90\n"));
        assert!(parse_rotated("-90,\n"));
        assert!(!parse_rotated(""));
        assert!(!parse_rotated("0\n"));
        assert_eq!(decode_attempts(false)[0], Decode::Gpu);
        assert!(!decode_attempts(true).contains(&Decode::Gpu));
        assert_eq!(decode_attempts(true).last(), Some(&Decode::Software));

        let q = FfQuery::default();
        let gpu = video_args("/v.mp4", q, Decode::Gpu).join(" ");
        assert!(
            gpu.contains("-hwaccel_output_format vaapi -protocol_whitelist file,pipe -ss"),
            "{gpu}"
        );
        assert!(gpu.contains("scale_vaapi="), "{gpu}");
        let software = video_args("/v.mp4", q, Decode::Software).join(" ");
        assert!(!software.contains("-hwaccel"), "{software}");
    }

    #[test]
    fn every_stream_limits_the_input_to_local_protocols() {
        let video = video_args("/v.m3u8", FfQuery::default(), Decode::Software);
        for args in [video, audio_args("/a.m3u8", 0.0)] {
            // An input option only applies when it comes before `-i`.
            assert!(
                args.join(" ")
                    .split(" -i ")
                    .next()
                    .unwrap()
                    .contains("-protocol_whitelist file,pipe"),
                "{args:?}"
            );
        }
    }

    #[test]
    fn pacer_holds_streams_to_playback_speed() {
        let mut audio = Pacer::Audio { bytes: 0 };
        assert_eq!(audio.delay(Duration::ZERO), Duration::ZERO);
        audio.sent(&vec![0; AUDIO_BYTES_PER_SEC as usize * 5]);
        assert_eq!(audio.delay(Duration::ZERO), Duration::from_secs(3));
        assert_eq!(audio.delay(Duration::from_secs(1)), Duration::from_secs(2));
        // Behind real time: send at once.
        assert_eq!(audio.delay(Duration::from_secs(9)), Duration::ZERO);

        // Forty frames at 10 fps, with every boundary split between chunks.
        let mut video = Pacer::video(10.0);
        for _ in 0..40 {
            video.sent(b"jpeg--gall");
            video.sent(b"frame\r\n");
        }
        assert_eq!(video.delay(Duration::ZERO), Duration::from_secs(2));
        // A boundary that ends a chunk is not counted again with the next one.
        video.sent(b"--gallframe");
        video.sent(b"x");
        assert!(matches!(video, Pacer::Video { frames: 41, .. }));
    }

    #[test]
    fn streams_ffmpeg_frame_video_and_audio_when_ffmpeg_is_installed() {
        if Command::new("ffmpeg")
            .arg("-version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_err()
        {
            return;
        }
        let dir = std::env::temp_dir().join(format!("gall-media-ff-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mp4 = dir.join("clip.mp4");
        let generated = Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=blue:s=64x64:d=0.4:r=10",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=0.4",
                "-c:v",
                "mpeg4",
                "-c:a",
                "aac",
                "-shortest",
                "-y",
            ])
            .arg(&mp4)
            .stdin(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        assert!(generated, "ffmpeg failed to create test mp4");

        let base = start(crate::drop_portal::media::MediaStore::default()).unwrap();
        let url = base.strip_prefix("http://").unwrap();
        let (host, prefix) = url.split_once('/').unwrap();
        let enc = mp4.to_string_lossy().trim_start_matches('/').to_string();

        let fetch = |sub: &str, origin: &str| -> (String, Vec<u8>) {
            let mut s = TcpStream::connect(host).unwrap();
            write!(
                s,
                "GET /{prefix}{sub} HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\n\r\n"
            )
            .unwrap();
            let mut raw = Vec::new();
            s.read_to_end(&mut raw).unwrap();
            let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
            (
                String::from_utf8_lossy(&raw[..split]).into_owned(),
                raw[split..].to_vec(),
            )
        };

        let (head, body) = fetch(&format!("_ff/frame/{enc}?t=0.0&w=64"), "null");
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert!(head.contains("Content-Type: image/jpeg"), "{head}");
        assert!(head.contains("Access-Control-Allow-Origin: *"), "{head}");
        assert!(
            body.len() > 100 && body[0] == 0xFF && body[1] == 0xD8,
            "expected JPEG frame"
        );

        let decode_chunked = |raw: &[u8]| -> Vec<u8> {
            let mut out = Vec::new();
            let mut i = 0;
            while i < raw.len() {
                let end = raw[i..].windows(2).position(|w| w == b"\r\n").unwrap() + i;
                let size_str = std::str::from_utf8(&raw[i..end]).unwrap().trim();
                let size = usize::from_str_radix(size_str, 16).unwrap();
                i = end + 2;
                if size == 0 {
                    break;
                }
                out.extend_from_slice(&raw[i..i + size]);
                i += size + 2;
            }
            out
        };

        let (head, raw_body) = fetch(
            &format!("_ff/video/{enc}?t=0.0&fps=10&w=64"),
            "tauri://localhost",
        );
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert!(
            head.contains("Content-Type: application/octet-stream"),
            "{head}"
        );
        assert!(head.contains("Transfer-Encoding: chunked"), "{head}");
        let body = decode_chunked(&raw_body);
        assert!(body.windows(11).any(|w| w == b"--gallframe"));
        assert!(body.windows(2).any(|w| w == [0xFF, 0xD8]));

        let (head, raw_body) = fetch(&format!("_ff/audio/{enc}?t=0.0"), "null");
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert!(
            head.contains("Content-Type: application/octet-stream"),
            "{head}"
        );
        assert!(head.contains("Transfer-Encoding: chunked"), "{head}");
        let body = decode_chunked(&raw_body);
        assert!(body.len() >= 1024 && body.len() % 8 == 0);

        std::fs::remove_dir_all(&dir).ok();
    }

    fn get(base: &str, path_and_query: &str, range: Option<&str>) -> (String, Vec<u8>) {
        let url = base.strip_prefix("http://").unwrap();
        let (host, prefix) = url.split_once('/').unwrap();
        let mut s = TcpStream::connect(host).unwrap();
        let range = range.map(|r| format!("Range: {r}\r\n")).unwrap_or_default();
        write!(
            s,
            "GET /{prefix}{path_and_query} HTTP/1.1\r\nHost: {host}\r\n{range}\r\n"
        )
        .unwrap();
        let mut raw = Vec::new();
        s.read_to_end(&mut raw).unwrap();
        let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
        (
            String::from_utf8_lossy(&raw[..split]).into_owned(),
            raw[split..].to_vec(),
        )
    }

    #[test]
    fn serves_files_with_ranges_and_refuses_others() {
        let dir = std::env::temp_dir().join(format!("gall-media-server-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("clip één.mp4");
        std::fs::write(&file, (0..=255u8).cycle().take(5000).collect::<Vec<_>>()).unwrap();
        let base = start(crate::drop_portal::media::MediaStore::default()).unwrap();
        let enc = file
            .to_string_lossy()
            .bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() || b == b'/' || b == b'.' {
                    (b as char).to_string()
                } else {
                    format!("%{b:02X}")
                }
            })
            .collect::<String>();
        let enc = enc.trim_start_matches('/');

        let (head, body) = get(&base, enc, None);
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert!(head.contains("Content-Type: video/mp4"));
        assert_eq!(body.len(), 5000);

        let (head, body) = get(&base, enc, Some("bytes=0-1445"));
        assert!(head.starts_with("HTTP/1.1 206"), "{head}");
        assert!(head.contains("Content-Range: bytes 0-1445/5000"));
        assert_eq!(body.len(), 1446);

        let (head, body) = get(&base, enc, Some("bytes=4990-"));
        assert!(head.contains("Content-Range: bytes 4990-4999/5000"));
        assert_eq!(
            body,
            (4990..5000).map(|i| (i % 256) as u8).collect::<Vec<_>>()
        );

        let (head, _) = get(&base, enc, Some("bytes=9000-"));
        assert!(head.starts_with("HTTP/1.1 416"));

        // Wrong token and a directory are refused.
        let wrong = base.replace(base.rsplit('/').nth(1).unwrap(), "nope");
        assert!(get(&wrong, enc, None).0.starts_with("HTTP/1.1 403"));
        let dir_enc = dir.to_string_lossy().trim_start_matches('/').to_string();
        assert!(get(&base, &dir_enc, None).0.starts_with("HTTP/1.1 404"));

        std::fs::remove_dir_all(&dir).ok();
    }

    /// Sends `head` as it is and returns the response head.
    fn raw_head(base: &str, head: &str) -> String {
        let host = base
            .strip_prefix("http://")
            .unwrap()
            .split('/')
            .next()
            .unwrap();
        let mut s = TcpStream::connect(host).unwrap();
        s.write_all(head.as_bytes()).unwrap();
        let mut raw = Vec::new();
        s.read_to_end(&mut raw).unwrap();
        String::from_utf8_lossy(&raw).into_owned()
    }

    #[test]
    fn a_web_page_gets_nothing_without_the_token_or_through_another_host_name() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("private.mp4");
        std::fs::write(&file, b"secret").unwrap();
        let base = start(crate::drop_portal::media::MediaStore::default()).unwrap();
        let url = base.strip_prefix("http://").unwrap();
        let (host, prefix) = url.split_once('/').unwrap();
        let token = prefix.trim_end_matches('/');
        let path = file.to_string_lossy().trim_start_matches('/').to_string();
        // The right token works, and only then does a cross-origin page get CORS headers.
        let ok = raw_head(&base, &format!("GET /{prefix}{path} HTTP/1.1\r\nHost: {host}\r\nOrigin: https://evil.example\r\n\r\n"));
        assert!(
            ok.starts_with("HTTP/1.1 200") && ok.contains("Access-Control-Allow-Origin: *"),
            "{ok}"
        );
        // A page that guesses the path but not the token.
        let guessed = raw_head(
            &base,
            &format!(
                "GET /{}x/{path} HTTP/1.1\r\nHost: {host}\r\nOrigin: https://evil.example\r\n\r\n",
                &token[..token.len() - 1]
            ),
        );
        assert!(guessed.starts_with("HTTP/1.1 403"), "{guessed}");
        assert!(!guessed.contains("Access-Control-Allow-Origin") && !guessed.contains("secret"));
        // A page that rebinds its own name to 127.0.0.1 sends its own Host, even with the token.
        let rebound = raw_head(&base, &format!("GET /{prefix}{path} HTTP/1.1\r\nHost: evil.example:{}\r\nOrigin: http://evil.example\r\n\r\n", host.rsplit(':').next().unwrap()));
        assert!(rebound.starts_with("HTTP/1.1 403"), "{rebound}");
        assert!(!rebound.contains("secret"));
    }

    #[test]
    fn connection_slots_are_limited_and_given_back() {
        let open = Arc::new(AtomicUsize::new(0));
        let slots: Vec<Slot> = (0..MAX_CONNECTIONS)
            .map(|_| Slot::take(&open).unwrap())
            .collect();
        assert!(Slot::take(&open).is_none());
        drop(slots);
        assert_eq!(open.load(Ordering::Acquire), 0);
        assert!(Slot::take(&open).is_some());
    }

    #[test]
    fn read_head_gives_up_on_a_client_that_trickles_past_the_deadline() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let _client = std::thread::spawn(move || {
            let mut client = TcpStream::connect(addr).unwrap();
            // One header byte at a time, never a blank line.
            for _ in 0..200 {
                if client.write_all(b"a").is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let start = Instant::now();
        let head = read_head_within(&mut stream, Duration::from_millis(800));
        assert!(!matches!(head, Ok(Some(_))), "{head:?}");
        assert!(
            start.elapsed() < Duration::from_secs(4),
            "{:?}",
            start.elapsed()
        );
    }

    #[test]
    fn read_head_bare_lf_at_max_head_boundary_does_not_underflow() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let writer = std::thread::spawn(move || {
            let mut client = TcpStream::connect(addr).unwrap();
            let mut payload = vec![b'a'; MAX_HEAD - 1];
            payload.push(b'\n');
            payload.push(b'\n');
            let _ = client.write_all(&payload);
        });
        let (mut server, _) = listener.accept().unwrap();
        assert_eq!(read_head(&mut server).unwrap(), None);
        writer.join().unwrap();
    }
}
