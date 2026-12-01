//! Lets go of the desktop when Gall exits.
//!
//! A thread that waits for a FUSE or network file system cannot be ended until the
//! file system answers, and open files and sockets are closed only when the last thread
//! is gone. Until then the compositor kept the window of a program that no longer ran
//! (and reported it as not responding), and its D-Bus names stayed taken. Shutting the
//! connections down ends them at once, whatever other threads are doing. The descriptors
//! stay open, so no other thread can get their numbers back for something else.

use std::ffi::OsStr;
use std::mem::ManuallyDrop;
use std::net::Shutdown;
use std::os::fd::{FromRawFd, RawFd};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::Path;

/// Disconnects from the display server, the session bus and the accessibility bus.
/// Only for the very end of the process: nothing can be drawn or sent afterwards.
pub fn disconnect_desktop() {
    let Ok(entries) = std::fs::read_dir("/proc/self/fd") else {
        return;
    };
    let open: Vec<RawFd> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .collect();
    open.into_iter().for_each(disconnect_if_desktop);
}

fn disconnect_if_desktop(fd: RawFd) {
    // SAFETY: the descriptor is only borrowed (`ManuallyDrop` never closes it). For one
    // that is not a Unix socket, or no longer open, `peer_addr` fails.
    let socket = ManuallyDrop::new(unsafe { UnixStream::from_raw_fd(fd) });
    let Ok(peer) = socket.peer_addr() else {
        return;
    };
    // X11 and some D-Bus sessions listen on an abstract name instead of a file.
    let name = peer.as_pathname().or_else(|| {
        let name = peer.as_abstract_name()?;
        Some(Path::new(OsStr::from_bytes(name)))
    });
    if name.is_some_and(is_desktop_socket) {
        let _ = socket.shutdown(Shutdown::Both);
    }
}

/// Whether the server end at `path` is Wayland, X11, a user D-Bus or the accessibility
/// bus. Sockets without a name (WebKit's own) never come here.
fn is_desktop_socket(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let folder = path
        .parent()
        .and_then(Path::file_name)
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    name.starts_with("wayland-")
        || name == "bus"
        || name.starts_with("dbus-")
        || folder == "at-spi"
        || folder == ".X11-unix"
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixListener;

    #[test]
    fn desktop_socket_paths() {
        for path in [
            "/run/user/1000/wayland-1",
            "/run/user/1000/bus",
            "/run/user/1000/at-spi/bus_0",
            "/tmp/.X11-unix/X0",
            "/tmp/dbus-Ab12",
        ] {
            assert!(is_desktop_socket(Path::new(path)), "{path}");
        }
        for path in ["/run/user/1000/gnupg/S.gpg-agent", "/run/systemd/notify"] {
            assert!(!is_desktop_socket(Path::new(path)), "{path}");
        }
    }

    /// The server sees the end of the connection while the descriptor is still open,
    /// which is what a thread stuck in the kernel leaves behind.
    #[test]
    fn only_a_desktop_connection_is_shut_down() {
        let dir = tempfile::tempdir().unwrap();
        let connect = |name: &str| {
            let path = dir.path().join(name);
            let listener = UnixListener::bind(&path).unwrap();
            let client = UnixStream::connect(&path).unwrap();
            let server = listener.accept().unwrap().0;
            server
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            (client, server)
        };
        let (display, mut compositor) = connect("wayland-7");
        let (mut other, mut service) = connect("service.sock");
        disconnect_if_desktop(display.as_raw_fd());
        disconnect_if_desktop(other.as_raw_fd());
        assert_eq!(compositor.read(&mut [0; 1]).unwrap(), 0);
        other.write_all(b"x").unwrap();
        let mut got = [0; 1];
        service.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"x");
    }

    #[test]
    fn an_abstract_desktop_connection_is_shut_down() {
        use std::os::unix::net::SocketAddr;
        let name = format!("/tmp/dbus-gall-test-{}", std::process::id());
        let address = SocketAddr::from_abstract_name(name.as_bytes()).unwrap();
        let listener = UnixListener::bind_addr(&address).unwrap();
        let client = UnixStream::connect_addr(&address).unwrap();
        let mut server = listener.accept().unwrap().0;
        server
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        disconnect_if_desktop(client.as_raw_fd());
        assert_eq!(server.read(&mut [0; 1]).unwrap(), 0);
    }
}
