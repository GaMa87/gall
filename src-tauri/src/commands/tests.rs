#[cfg(target_os = "macos")]
#[test]
fn app_icon_is_a_png_of_the_requested_size() {
    let app = std::path::Path::new("/System/Applications/Calculator.app");
    if !app.is_dir() {
        return;
    }
    let png = super::icon_png(app, 32).unwrap();
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    let img = image::load_from_memory(&png).unwrap();
    assert_eq!(img.width(), img.height());
    assert!((32..=96).contains(&img.width()), "{} px", img.width());
    assert!(super::icon_png(std::path::Path::new("/no/such.app"), 32).is_err());
}

use super::{
    classify_clipboard_text, hyprland_resize_lua, hyprland_window_geometry, ActionTargetInput,
    ClipContent, SelftestCaptureMode,
};
use gall_core::nav::path as npath;
use gall_core::util::actions::{filter_actions_with, ActionDef};
use std::path::PathBuf;

#[test]
fn hyprland_resize_lua_targets_exact_pid_and_dimensions() {
    let lua = hyprland_resize_lua(4242, 800, 600);
    assert!(lua.contains("w.pid == 4242"));
    assert!(lua.contains("x = 800, y = 600, exact = true"));
    assert!(lua.contains("hl.dsp.window.float"));
}

#[test]
fn selftest_capture_mode_parses_known_and_rejects_unknown() {
    assert_eq!(
        SelftestCaptureMode::parse(None).unwrap(),
        SelftestCaptureMode::Auto
    );
    assert_eq!(
        SelftestCaptureMode::parse(Some("  ")).unwrap(),
        SelftestCaptureMode::Auto
    );
    assert_eq!(
        SelftestCaptureMode::parse(Some("auto")).unwrap(),
        SelftestCaptureMode::Auto
    );
    assert_eq!(
        SelftestCaptureMode::parse(Some("webview")).unwrap(),
        SelftestCaptureMode::Webview
    );
    assert_eq!(
        SelftestCaptureMode::parse(Some("spectacle")).unwrap(),
        SelftestCaptureMode::Spectacle
    );
    assert_eq!(
        SelftestCaptureMode::parse(Some("grim")).unwrap(),
        SelftestCaptureMode::Grim
    );
    assert!(SelftestCaptureMode::parse(Some("scrot")).is_err());
}

#[test]
fn hyprland_window_geometry_formats_valid_bounds_and_rejects_invalid() {
    assert_eq!(
        hyprland_window_geometry(r#"{"at":[120,80],"size":[1100,800]}"#).as_deref(),
        Some("120,80 1100x800")
    );
    assert_eq!(
        hyprland_window_geometry(r#"{"at":[-10,0],"size":[640,480]}"#).as_deref(),
        Some("-10,0 640x480")
    );
    assert_eq!(
        hyprland_window_geometry(r#"{"at":[0,0],"size":[0,800]}"#),
        None
    );
    assert_eq!(hyprland_window_geometry("{}"), None);
    assert_eq!(hyprland_window_geometry("not json"), None);
}

#[test]
fn a_running_git_job_blocks_updates_but_not_other_mutations() {
    use std::sync::mpsc;
    use std::time::Duration;
    let (job, _cancel) = super::JobGuard::register("test-gate-job", "busy").unwrap();
    job.started();
    // The updater sees the job for as long as it runs.
    assert!(super::git_jobs_active());
    assert!(super::JobGuard::register("test-gate-job", "busy").is_err());
    // A rename, delete or undo started meanwhile gets the gate at once.
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _gate = super::mutation_guard();
        let _ = tx.send(());
    });
    assert!(rx.recv_timeout(Duration::from_secs(10)).is_ok());
    drop(job);
    assert!(super::JobGuard::register("test-gate-job", "busy").is_ok());
}

#[test]
fn patch_save_waits_until_application_replacement_finishes() {
    use gall_core::fs::diff::DiffSource;
    use std::sync::mpsc;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    let dest = std::env::temp_dir().join(format!(
        "gall-update-gate-{}-{}.patch",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let gate = super::mutation_guard();
    let (started_tx, started_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let output = dest.clone();
    let worker = std::thread::spawn(move || {
        let text = |text: &str| DiffSource::Text {
            label: "test.txt".into(),
            text: text.into(),
        };
        started_tx.send(()).unwrap();
        let result = tauri::async_runtime::block_on(super::diff_save_patch(
            text("before\n"),
            text("after\n"),
            output,
            None,
        ));
        done_tx.send(result).unwrap();
    });
    started_rx.recv().unwrap();
    assert!(done_rx.recv_timeout(Duration::from_millis(100)).is_err());
    assert!(
        !dest.exists(),
        "A mutation must not write during replacement"
    );
    drop(gate);
    done_rx
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap();
    worker.join().unwrap();
    let patch = std::fs::read_to_string(&dest).unwrap();
    std::fs::remove_file(dest).unwrap();
    assert!(patch.contains("-before"));
    assert!(patch.contains("+after"));
}

#[test]
fn windows_file_uris_become_native_paths() {
    assert_eq!(
        npath::decode_file_uri_for("file:///C:/Users/u/My%20File.txt", true),
        Some(PathBuf::from(r"C:\Users\u\My File.txt"))
    );
    assert_eq!(
        npath::decode_file_uri_for("file://server/share/a.txt", true),
        Some(PathBuf::from(r"\\server\share\a.txt"))
    );
    assert_eq!(npath::file_uri_or_raw(r"C:\plain\path"), r"C:\plain\path");
}

#[cfg(not(windows))]
#[test]
fn file_uris_become_paths() {
    assert_eq!(
        npath::file_uri_or_raw("file:///home/u/My%20File.txt"),
        "/home/u/My File.txt"
    );
    assert_eq!(
        npath::file_uri_or_raw("file://localhost/tmp/a%25b"),
        "/tmp/a%b"
    );
    assert_eq!(
        npath::file_uri_or_raw("file:///home/u/%C4%8Crka.txt"),
        "/home/u/Črka.txt"
    );
    assert_eq!(npath::file_uri_or_raw("/plain/path"), "/plain/path");
    assert_eq!(npath::file_uri_or_raw("file:///bad%2"), "/bad%2");
}

#[test]
fn action_target_input_deserializes_camel_case_and_filters() {
    let raw = r#"[{"path":"/tmp/pic.png","isDir":false},{"path":"/tmp/dir","isDir":true}]"#;
    let inputs: Vec<ActionTargetInput> = serde_json::from_str(raw).unwrap();
    let targets: Vec<gall_core::util::actions::ActionTarget> =
        inputs.into_iter().map(Into::into).collect();
    assert_eq!(targets.len(), 2);
    assert!(!targets[0].is_dir);
    assert!(targets[1].is_dir);

    let any_action: ActionDef = serde_json::from_str(
        r#"{"id":"test.any","label":"Send","command":["echo","{paths}"],"selection":"any"}"#,
    )
    .unwrap();
    let files_only: ActionDef = serde_json::from_str(
        r#"{"id":"test.files","label":"Files","command":["echo","{path}"],"selection":"files"}"#,
    )
    .unwrap();
    let matched = filter_actions_with(&[any_action, files_only], &targets, |_| true);
    assert_eq!(matched.len(), 1);
    assert_eq!(matched[0].id, "test.any");
}

#[test]
fn clip_content_paths_omits_none_cut_and_serializes_present_cut() {
    let plain = ClipContent::Paths {
        paths: vec!["/tmp/a".into()],
        cut: None,
    };
    let plain_json = serde_json::to_value(&plain).unwrap();
    assert_eq!(plain_json["kind"], "paths");
    assert!(plain_json.get("cut").is_none());

    let cut = ClipContent::Paths {
        paths: vec!["/tmp/a".into()],
        cut: Some(true),
    };
    let cut_json = serde_json::to_value(&cut).unwrap();
    assert_eq!(cut_json["cut"], true);

    assert_eq!(
        classify_clipboard_text("https://example.com".into()),
        ClipContent::Url {
            url: "https://example.com".into()
        }
    );
}

#[cfg(target_os = "linux")]
#[test]
fn media_probe_cancel_reaches_one_window_and_may_arrive_first() {
    let jobs = super::ProbeJobs::default();
    let main = ("main".to_string(), 1);
    let preview = ("preview".to_string(), 1);
    let first = jobs.start(main.clone());
    let other = jobs.start(preview);
    jobs.cancel(main.clone());
    assert!(first.load(std::sync::atomic::Ordering::Relaxed));
    assert!(!other.load(std::sync::atomic::Ordering::Relaxed));
    jobs.finish(&main);
    jobs.cancel(("main".to_string(), 2));
    assert!(jobs
        .start(("main".to_string(), 2))
        .load(std::sync::atomic::Ordering::Relaxed));
}

// GVFS exists only on Linux; elsewhere no path counts as one of its mounts.
#[cfg(target_os = "linux")]
#[test]
fn gvfs_slow_mount_guards_skip_probes_and_excerpts() {
    use super::{excerpts_guarded, video_probe_guarded};
    use std::path::Path;

    let gvfs_file = Path::new("/run/user/1000/gvfs/smb-share:server=nas,share=media/video.mp4");
    assert!(gall_core::fs::gvfs::is_slow_or_gvfs_mount(gvfs_file));

    let probe = video_probe_guarded(gvfs_file, Path::new("/tmp"), &Default::default());
    assert!(!probe.ffmpeg);
    assert!(probe.codec.is_none());

    let ex = excerpts_guarded(&[gvfs_file.to_string_lossy().into_owned()], 5);
    assert_eq!(ex, vec![None]);

    let scope = super::check_index_scope(
        &[PathBuf::from("/run/user/1000")],
        Path::new("/run/user/1000/gvfs/smb-share:server=nas,share=media"),
    );
    assert_eq!(
        scope,
        Some(super::ScopeInfo {
            covered: false,
            scanning: false,
            entries: 0,
        })
    );
}
