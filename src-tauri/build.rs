#[path = "build_version.rs"]
mod build_version;

fn main() {
    println!("cargo:rustc-check-cfg=cfg(gall_wayland_presentation)");
    println!("cargo:rustc-check-cfg=cfg(gall_bundled_quickshare)");
    println!("cargo:rerun-if-env-changed=GALL_QUICKSHARE_BIN");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        build_wayland_presentation();
    }
    if matches!(
        std::env::var("CARGO_CFG_TARGET_OS").as_deref(),
        Ok("linux" | "windows" | "macos")
    ) {
        bundle_quickshare();
    }
    println!("cargo:rerun-if-env-changed=GALL_UPDATER_PUBLIC_KEY");
    // Git resolves per-worktree HEAD and shared ref storage for linked worktrees.
    for name in ["HEAD", "packed-refs"] {
        if let Ok(output) = std::process::Command::new("git")
            .args(["rev-parse", "--git-path", name])
            .output()
        {
            if output.status.success() {
                println!(
                    "cargo:rerun-if-changed={}",
                    String::from_utf8_lossy(&output.stdout).trim()
                );
            }
        }
    }
    if let Ok(output) = std::process::Command::new("git")
        .args(["symbolic-ref", "-q", "HEAD"])
        .output()
    {
        if output.status.success() {
            let reference = String::from_utf8_lossy(&output.stdout);
            if let Ok(path) = std::process::Command::new("git")
                .args(["rev-parse", "--git-path", reference.trim()])
                .output()
            {
                if path.status.success() {
                    println!(
                        "cargo:rerun-if-changed={}",
                        String::from_utf8_lossy(&path.stdout).trim()
                    );
                }
            }
        }
    }
    let revision = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "unknown".into());
    println!("cargo:rustc-env=GALL_BUILD_REVISION={revision}");

    emit_display_version();
    tauri_build::build()
}

/// The Quick Share service of every platform (`scripts/build-quickshare.ps1` on Windows,
/// `scripts/build-quickshare.sh` on macOS and Linux), embedded under one name.
fn bundle_quickshare() {
    let Some(source) = std::env::var_os("GALL_QUICKSHARE_BIN") else {
        return;
    };
    let source = std::path::PathBuf::from(source);
    assert!(
        source.is_absolute(),
        "GALL_QUICKSHARE_BIN must be an absolute path"
    );
    println!("cargo:rerun-if-changed={}", source.display());
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let bytes = std::fs::copy(&source, out.join("gall-quickshare.bin"))
        .expect("copy the built Quick Share service");
    assert!(bytes > 0, "Quick Share service executable is empty");
    let notices = source.with_file_name("quickshare-licenses.txt");
    println!("cargo:rerun-if-changed={}", notices.display());
    std::fs::copy(&notices, out.join("quickshare-licenses.txt"))
        .expect("copy the notices accompanying the Quick Share service");
    // Fast build-time fingerprint so Gall skips re-reading the whole multi-MB service on startup.
    let stamp = fingerprint_files(&[&source, &notices]);
    println!("cargo:rustc-env=GALL_QUICKSHARE_STAMP={stamp}");
    println!("cargo:rustc-cfg=gall_bundled_quickshare");
}

fn fingerprint_files(paths: &[&std::path::Path]) -> String {
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x8422_2325_cbf2_9ce4;
    let mut total: u64 = 0;
    for path in paths {
        let data = std::fs::read(path).expect("read bundled quickshare artifact for fingerprint");
        total = total.wrapping_add(data.len() as u64);
        for &byte in &data {
            h1 ^= u64::from(byte);
            h1 = h1.wrapping_mul(0x0000_0100_0000_01b3);
            h2 = h2.wrapping_mul(0x0000_0100_0000_01b3);
            h2 ^= u64::from(byte);
        }
    }
    format!("{total:016x}-{h1:016x}-{h2:016x}")
}

fn emit_display_version() {
    println!("cargo:rerun-if-env-changed=GITHUB_REF");
    // Edits, staging and new tags change the shown version without moving HEAD.
    for path in [
        "../Cargo.toml",
        "../Cargo.lock",
        "../crates",
        "../ui/src",
        "src",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    for name in ["index", "refs/tags"] {
        if let Ok(output) = std::process::Command::new("git")
            .args(["rev-parse", "--git-path", name])
            .output()
        {
            let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if output.status.success() && std::path::Path::new(&path).exists() {
                println!("cargo:rerun-if-changed={path}");
            }
        }
    }
    let version = env!("CARGO_PKG_VERSION");
    // A release build of the tag stays plain even if a build step touches tracked files.
    let shown = if std::env::var("GITHUB_REF").is_ok_and(|r| r == format!("refs/tags/v{version}")) {
        version.to_string()
    } else {
        build_version::display_version(std::path::Path::new(".."), version)
    };
    println!("cargo:rustc-env=GALL_BUILD_DISPLAY_VERSION={shown}");
}

fn build_wayland_presentation() {
    use std::{path::PathBuf, process::Command};

    let Ok(path) = pkg_config::get_variable("wayland-protocols", "pkgdatadir") else {
        return;
    };
    let protocol = PathBuf::from(path).join("stable/presentation-time/presentation-time.xml");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo supplies OUT_DIR"));
    let header = out.join("presentation-client.h");
    let source = out.join("presentation-protocol.c");
    for (mode, destination) in [("client-header", &header), ("private-code", &source)] {
        if !Command::new("wayland-scanner")
            .arg(mode)
            .arg(&protocol)
            .arg(destination)
            .status()
            .is_ok_and(|status| status.success())
        {
            return;
        }
    }
    let Ok(gtk) = pkg_config::Config::new().probe("gdk-wayland-3.0") else {
        return;
    };
    let Ok(wayland) = pkg_config::Config::new().probe("wayland-client") else {
        return;
    };
    println!("cargo:rerun-if-changed={}", protocol.display());
    println!("cargo:rerun-if-changed=src/wayland_presentation.c");
    cc::Build::new()
        .file("src/wayland_presentation.c")
        .file(source)
        .include(out)
        .includes(gtk.include_paths)
        .includes(wayland.include_paths)
        .flag_if_supported("-Wno-unused-parameter")
        .compile("gall_wayland_presentation");
    // pkg-config named libwayland-client before this static library; with `--as-needed`
    // the linker drops a shared library named before the objects that need it, and test
    // binaries then fail with "DSO missing from command line". Name it again after it.
    for lib in &wayland.libs {
        println!("cargo:rustc-link-lib=dylib={lib}");
    }
    println!("cargo:rustc-cfg=gall_wayland_presentation");
}
