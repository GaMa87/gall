//! Child processes that start programs of their own.

use std::process::Child;

/// Stops `child` and what it started: its process group on Unix (spawned with
/// `process_group(0)`), its process tree on Windows (`taskkill /T`). A grandchild that kept
/// the output pipes open would otherwise stall the readers. The caller still reaps `child`.
pub fn kill_tree(child: &mut Child) {
    #[cfg(unix)]
    if let Ok(pid) = libc::pid_t::try_from(child.id()) {
        // SAFETY: `kill` takes no pointers. `child` is not reaped yet, so its pid still names
        // it: the group with that id is the one it leads, or none (then the call fails).
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &child.id().to_string(), "/T", "/F"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
    }
    let _ = child.kill();
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::process::CommandExt;
    use std::time::{Duration, Instant};

    #[test]
    fn kill_tree_also_ends_a_grandchild() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let mut child = std::process::Command::new("sh")
            .arg("-c")
            .arg(r#"sleep 30 & echo $! > "$0"; wait"#)
            .arg(&pid_file)
            .process_group(0)
            .spawn()
            .unwrap();
        let start = Instant::now();
        let grandchild = loop {
            if let Some(pid) = std::fs::read_to_string(&pid_file)
                .ok()
                .and_then(|s| s.trim().parse::<libc::pid_t>().ok())
            {
                break pid;
            }
            assert!(start.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(10));
        };
        super::kill_tree(&mut child);
        child.wait().unwrap();
        let start = Instant::now();
        // SAFETY: signal 0 only asks whether the process still exists.
        while unsafe { libc::kill(grandchild, 0) } == 0 {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "grandchild survived"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
