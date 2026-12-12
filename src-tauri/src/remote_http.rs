//! The HTTP client behind remote archives (`gall_core::fs::remote`): a HEAD-like probe
//! for the size and range support, then one range request per block.

use gall_core::fs::remote::RangeFetcher;
use std::io;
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
    let end = start + len - 1;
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
    let body = r.bytes().map_err(io_err)?;
    if body.len() as u64 > len {
        return Err(io_err("the server sent more than was asked for"));
    }
    Ok(body.to_vec())
}

/// Installs the client; it is built, and requests start, only when a remote archive
/// is opened.
pub fn install() {
    gall_core::fs::remote::set_fetcher(Box::new(Http {
        client: std::sync::OnceLock::new(),
    }));
}
