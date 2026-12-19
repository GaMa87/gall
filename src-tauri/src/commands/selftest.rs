//! Commands: self-test (debug builds).

use super::*;

pub(crate) fn selftest_dir() -> Option<PathBuf> {
    if !cfg!(debug_assertions) {
        return None;
    }
    std::env::var_os("GALL_SELFTEST_DIR").map(PathBuf::from)
}

/// Times actual presented frames when the Linux compositor offers hardware feedback.
#[tauri::command]
pub async fn selftest_frame_trace(
    window: tauri::WebviewWindow,
    start: bool,
) -> R<Option<Vec<[u64; 2]>>> {
    if selftest_dir().is_none() {
        return Err("self-test not enabled".into());
    }
    #[cfg(gall_wayland_presentation)]
    {
        let (reply, mut receiver) = tauri::async_runtime::channel(1);
        let target = window.clone();
        window
            .run_on_main_thread(move || {
                let _ = reply.try_send(crate::window_presentation::frame_trace(&target, start));
            })
            .map_err(e)?;
        receiver
            .recv()
            .await
            .ok_or("frame trace ended early".into())
    }
    #[cfg(not(gall_wayland_presentation))]
    {
        let _ = (window, start);
        Ok(None)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SelftestCaptureMode {
    Auto,
    Webview,
    Spectacle,
    Grim,
}

impl SelftestCaptureMode {
    pub(crate) fn parse(raw: Option<&str>) -> Result<Self, String> {
        match raw.map(str::trim).filter(|value| !value.is_empty()) {
            None | Some("auto") => Ok(Self::Auto),
            Some("webview") => Ok(Self::Webview),
            Some("spectacle") => Ok(Self::Spectacle),
            Some("grim") => Ok(Self::Grim),
            Some(other) => Err(format!(
                "unknown GALL_SELFTEST_CAPTURE mode '{other}' (expected auto, webview, spectacle, or grim)"
            )),
        }
    }
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn hyprland_window_geometry(json: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let at = value.get("at")?.as_array()?;
    let size = value.get("size")?.as_array()?;
    if at.len() < 2 || size.len() < 2 {
        return None;
    }
    let (x, y) = (at[0].as_i64()?, at[1].as_i64()?);
    let (w, h) = (size[0].as_i64()?, size[1].as_i64()?);
    if w <= 0 || h <= 0 {
        return None;
    }
    Some(format!("{x},{y} {w}x{h}"))
}

#[cfg(target_os = "linux")]
pub(crate) fn run_with_timeout(
    mut cmd: std::process::Command,
    timeout: std::time::Duration,
    tool_name: &str,
) -> std::io::Result<std::process::ExitStatus> {
    let mut child = cmd.spawn()?;
    let t0 = std::time::Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if t0.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::other(format!("{tool_name} timed out")));
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[cfg(target_os = "linux")]
pub(crate) async fn capture_with_spectacle(out: PathBuf) -> R<()> {
    let o = out.clone();
    let status = tauri::async_runtime::spawn_blocking(move || {
        let mut cmd = gall_core::util::hostspawn::host_command("spectacle");
        cmd.args(["-b", "-n", "-a", "-o"]).arg(&o);
        // The app runs on a private D-Bus; Spectacle needs the desktop session bus.
        if let Ok(bus) = std::env::var("GALL_SELFTEST_DBUS") {
            if !bus.is_empty() {
                cmd.env("DBUS_SESSION_BUS_ADDRESS", bus);
            }
        }
        // Spectacle occasionally never returns; don't let that hang the self-test.
        run_with_timeout(cmd, std::time::Duration::from_secs(10), "spectacle")
    })
    .await
    .map_err(e)?
    .map_err(e)?;
    if !status.success() || !out.exists() {
        return Err(format!("spectacle failed ({status})"));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub(crate) async fn capture_with_grim(out: PathBuf) -> R<()> {
    let o = out.clone();
    let status = tauri::async_runtime::spawn_blocking(move || {
        let geometry = if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
            gall_core::util::hostspawn::host_command("hyprctl")
                .args(["activewindow", "-j"])
                .output()
                .ok()
                .filter(|output| output.status.success())
                .and_then(|output| String::from_utf8(output.stdout).ok())
                .and_then(|json| hyprland_window_geometry(&json))
        } else {
            None
        };
        let mut cmd = gall_core::util::hostspawn::host_command("grim");
        if let Some(region) = geometry {
            cmd.args(["-g", &region]);
        }
        cmd.arg(&o);
        run_with_timeout(cmd, std::time::Duration::from_secs(10), "grim")
    })
    .await
    .map_err(e)?
    .map_err(e)?;
    if !status.success() || !out.exists() {
        return Err(format!("grim failed ({status})"));
    }
    Ok(())
}

/// Captures Gall's owned webview on Linux and Windows, with optional compositor fallbacks on Linux.
#[tauri::command]
pub async fn selftest_shot(window: tauri::WebviewWindow, name: String) -> R<String> {
    let dir = selftest_dir().ok_or("self-test not enabled")?;
    let safe: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let out = dir.join(format!("{safe}.png"));
    let mode_raw = std::env::var("GALL_SELFTEST_CAPTURE").ok();
    let mode = SelftestCaptureMode::parse(mode_raw.as_deref())?;

    match mode {
        SelftestCaptureMode::Webview => {
            let png = crate::report_capture::bug_report_capture(window).await?;
            std::fs::write(&out, png).map_err(e)?;
            Ok(out.to_string_lossy().into_owned())
        }
        SelftestCaptureMode::Spectacle => {
            #[cfg(target_os = "linux")]
            {
                capture_with_spectacle(out.clone()).await?;
                Ok(out.to_string_lossy().into_owned())
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = window;
                Err("GALL_SELFTEST_CAPTURE=spectacle is only supported on Linux".into())
            }
        }
        SelftestCaptureMode::Grim => {
            #[cfg(target_os = "linux")]
            {
                capture_with_grim(out.clone()).await?;
                Ok(out.to_string_lossy().into_owned())
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = window;
                Err("GALL_SELFTEST_CAPTURE=grim is only supported on Linux".into())
            }
        }
        SelftestCaptureMode::Auto => {
            match crate::report_capture::bug_report_capture(window).await {
                Ok(png) => {
                    std::fs::write(&out, png).map_err(e)?;
                    Ok(out.to_string_lossy().into_owned())
                }
                Err(webview_err) => {
                    #[cfg(target_os = "linux")]
                    {
                        if capture_with_spectacle(out.clone()).await.is_ok()
                            || capture_with_grim(out.clone()).await.is_ok()
                        {
                            return Ok(out.to_string_lossy().into_owned());
                        }
                    }
                    Err(webview_err)
                }
            }
        }
    }
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn hyprland_resize_lua(pid: u32, width: u32, height: u32) -> String {
    format!(
        "for _, w in ipairs(hl.get_windows()) do \
         if w.pid == {pid} then \
         hl.dispatch(hl.dsp.window.fullscreen({{ mode = \"fullscreen\", action = \"unset\", window = w }})); \
         hl.dispatch(hl.dsp.window.fullscreen({{ mode = \"maximized\", action = \"unset\", window = w }})); \
         hl.dispatch(hl.dsp.window.float({{ action = \"on\", window = w }})); \
         hl.dispatch(hl.dsp.window.resize({{ x = {width}, y = {height}, exact = true, window = w }})); \
         hl.dispatch(hl.dsp.window.center({{ window = w }})); \
         end end"
    )
}

#[cfg(target_os = "linux")]
pub(crate) fn resize_on_hyprland(pid: u32, width: u32, height: u32) {
    if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_none() {
        return;
    }
    let lua = hyprland_resize_lua(pid, width, height);
    let lua_ok = gall_core::util::hostspawn::host_command("hyprctl")
        .args(["eval", &lua])
        .output()
        .map(|out| {
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            out.status.success() && !text.to_ascii_lowercase().contains("error:")
        })
        .unwrap_or(false);
    if !lua_ok {
        let batch = format!(
            "dispatch fullscreenstate 0 0; \
             dispatch setfloating pid:{pid}; \
             dispatch resizewindowpixel exact {width} {height},pid:{pid}; \
             dispatch centerwindow"
        );
        let _ = gall_core::util::hostspawn::host_command("hyprctl")
            .args(["--batch", &batch])
            .output();
    }
}

/// Resizes the self-test window to exact logical dimensions, including on tiling
/// Wayland compositors such as Hyprland that ignore client-initiated resizes.
#[tauri::command]
pub async fn selftest_resize(window: tauri::WebviewWindow, width: u32, height: u32) -> R<()> {
    if selftest_dir().is_none() {
        return Err("self-test not enabled".into());
    }
    if width == 0 || height == 0 || width > 8192 || height > 8192 {
        return Err(format!("invalid self-test window size: {width}x{height}"));
    }
    let _ = window.unmaximize();
    let _ = window.set_size(tauri::LogicalSize::new(f64::from(width), f64::from(height)));
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
            let pid = std::process::id();
            let _ = tauri::async_runtime::spawn_blocking(move || {
                resize_on_hyprland(pid, width, height);
            })
            .await;
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(400);
            while std::time::Instant::now() < deadline {
                if let (Ok(size), Ok(scale)) = (window.inner_size(), window.scale_factor()) {
                    let lw = (f64::from(size.width) / scale).round() as i64;
                    let lh = (f64::from(size.height) / scale).round() as i64;
                    if (lw - i64::from(width)).abs() <= 8 && (lh - i64::from(height)).abs() <= 8 {
                        break;
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
        }
    }
    Ok(())
}

/// Self-test only: pretends a UWSM session is running when the `uwsm-app` found on the PATH is
/// a stub owned by the current user (a system `uwsm-app` is root-owned and never faked), so the
/// `uwsm-app --` wrapping can be observed without a real session. Returns whether it did.
#[tauri::command]
pub fn selftest_simulate_uwsm() -> R<bool> {
    if selftest_dir().is_none() {
        return Err("self-test not enabled".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Some(p) = gall_core::util::cmdline::resolve("uwsm-app") {
            if std::fs::metadata(&p).is_ok_and(|m| m.uid() != 0) {
                std::env::set_var("UWSM_FINALIZE_VARNAMES", "1");
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Writes the self-test report and quits.
#[tauri::command]
pub fn selftest_done(app: AppHandle, report: String) -> R<()> {
    let dir = selftest_dir().ok_or("self-test not enabled")?;
    std::fs::write(dir.join("report.txt"), report).map_err(e)?;
    app.exit(0);
    Ok(())
}
