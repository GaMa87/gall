//! The HTTP client behind remote archives (`gall_core::fs::remote`): a HEAD-like probe
//! for the size and range support, then one range request per block.

use gall_core::fs::remote::RangeFetcher;
use std::io::{self, Read};
use std::time::Duration;

struct Http {
    client: std::sync::OnceLock<Result<reqwest::blocking::Client, String>>,
}

impl Http {
    /// Runs a request on a plain thread: the blocking client must not run inside the
    /// async runtime, whose worker and blocking threads the commands use.
    fn off_runtime<T: Send>(
        &self,
        f: impl FnOnce(&reqwest::blocking::Client) -> io::Result<T> + Send,
    ) -> io::Result<T> {
        std::thread::scope(|s| {
            s.spawn(|| {
                let client = self
                    .client
                    .get_or_init(|| {
                        if rustls::crypto::CryptoProvider::get_default().is_none() {
                            // Deprecated in rustls 0.23.48 for lacking post-quantum key
                            // exchange; the updater's reqwest uses the same provider.
                            #[allow(deprecated)]
                            let provider = rustls::crypto::ring::default_provider();
                            let _ = provider.install_default();
                        }
                        reqwest::blocking::Client::builder()
                            .user_agent(concat!("Gall/", env!("CARGO_PKG_VERSION")))
                            .connect_timeout(Duration::from_secs(15))
                            .timeout(Duration::from_secs(120))
                            .redirect(redirect_policy())
                            .build()
                            .map_err(|e| e.to_string())
                    })
                    .as_ref()
                    .map_err(io_err)?;
                f(client)
            })
            .join()
            .map_err(|_| io_err("the request failed"))?
        })
    }
}

/// Follows at most 5 redirects, and none from `https` to plain `http`, so an archive asked
/// for over TLS is never read from an unencrypted connection.
fn redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        match refused_redirect(attempt.url(), attempt.previous()) {
            Some(why) => attempt.error(why),
            None => attempt.follow(),
        }
    })
}

/// Why a redirect to `next` after `previous` is not followed, if it is not.
fn refused_redirect(next: &reqwest::Url, previous: &[reqwest::Url]) -> Option<&'static str> {
    if next.scheme() != "https" && previous.iter().any(|u| u.scheme() == "https") {
        Some("refused a redirect from https to an unencrypted address")
    } else if previous.len() > 5 {
        Some("too many redirects")
    } else {
        None
    }
}

fn io_err(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

impl RangeFetcher for Http {
    fn probe(&self, url: &str) -> io::Result<(u64, bool)> {
        self.off_runtime(|client| probe(client, url))
    }

    fn fetch(&self, url: &str, start: u64, len: u64) -> io::Result<Vec<u8>> {
        self.off_runtime(|client| fetch(client, url, start, len))
    }
}

fn probe(client: &reqwest::blocking::Client, url: &str) -> io::Result<(u64, bool)> {
    // A one-byte range answers both questions; some servers refuse HEAD.
    let r = client
        .get(url)
        .header(reqwest::header::RANGE, "bytes=0-0")
        .send()
        .map_err(io_err)?;
    let status = r.status();
    if !status.is_success() {
        return Err(io_err(format!("the server answered {status}")));
    }
    let total = r
        .headers()
        .get(reqwest::header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.rsplit('/').next())
        .and_then(|n| n.trim().parse::<u64>().ok());
    match (status.as_u16(), total) {
        (206, Some(len)) => Ok((len, true)),
        // The whole file came back: no ranges.
        _ => Ok((r.content_length().unwrap_or(0), false)),
    }
}

fn fetch(
    client: &reqwest::blocking::Client,
    url: &str,
    start: u64,
    len: u64,
) -> io::Result<Vec<u8>> {
    if len == 0 {
        return Ok(Vec::new());
    }
    let end = start.saturating_add(len - 1);
    let r = client
        .get(url)
        .header(reqwest::header::RANGE, format!("bytes={start}-{end}"))
        .send()
        .map_err(io_err)?;
    if r.status().as_u16() != 206 {
        return Err(io_err(format!(
            "the server answered {} to a range request",
            r.status()
        )));
    }
    if r.content_length().is_some_and(|n| n > len) {
        return Err(io_err("the server sent more than was asked for"));
    }
    let answered = r
        .headers()
        .get(reqwest::header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(range_start);
    // A 206 answer to one range must say which bytes it holds (RFC 9110, 15.3.7).
    if answered != Some(start) {
        return Err(io_err("the server answered a different range"));
    }
    read_capped(r, len)
}

/// Reads at most `len` bytes and fails if the body is longer, so a server that streams an
/// endless answer cannot make Gall hold it all in memory.
fn read_capped(body: impl io::Read, len: u64) -> io::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(usize::try_from(len).unwrap_or(0).min(1 << 20));
    body.take(len.saturating_add(1)).read_to_end(&mut out)?;
    if out.len() as u64 > len {
        return Err(io_err("the server sent more than was asked for"));
    }
    Ok(out)
}

/// The first byte of a `Content-Range: bytes START-END/TOTAL` answer.
fn range_start(value: &str) -> Option<u64> {
    let range = value.trim().strip_prefix("bytes")?.trim_start();
    range.split('-').next()?.trim().parse().ok()
}

/// Installs the client; it is built, and requests start, only when a remote archive
/// is opened.
pub fn install() {
    gall_core::fs::remote::set_fetcher(Box::new(Http {
        client: std::sync::OnceLock::new(),
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirects_never_leave_tls_and_stop_after_five() {
        let url = |u: &str| reqwest::Url::parse(u).unwrap();
        let tls = [url("https://example.org/a.zip")];
        assert!(refused_redirect(&url("http://example.org/a.zip"), &tls).is_some());
        assert!(refused_redirect(&url("https://cdn.example.org/a.zip"), &tls).is_none());
        let plain = [url("http://example.org/a.zip")];
        assert!(refused_redirect(&url("https://example.org/a.zip"), &plain).is_none());
        assert!(refused_redirect(&url("http://mirror.example.org/a.zip"), &plain).is_none());
        let many: Vec<_> = (0..6).map(|i| url(&format!("https://e.org/{i}"))).collect();
        assert!(refused_redirect(&url("https://e.org/x"), &many).is_some());
    }

    #[test]
    fn read_capped_refuses_a_longer_body_without_reading_all_of_it() {
        assert_eq!(read_capped(&b"abcd"[..], 4).unwrap(), b"abcd");
        assert_eq!(read_capped(&b"ab"[..], 4).unwrap(), b"ab");
        assert!(read_capped(&b"abcde"[..], 4).is_err());
        // An endless body ends after `len + 1` bytes.
        assert!(read_capped(io::repeat(0), 1 << 16).is_err());
    }

    #[test]
    fn range_start_reads_the_answered_offset() {
        assert_eq!(range_start("bytes 100-199/1000"), Some(100));
        assert_eq!(range_start("bytes 0-0/*"), Some(0));
        assert_eq!(range_start("items 1-2/3"), None);
    }
}
