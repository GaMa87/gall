//! Detects a Gall build made for another processor than the host's: an Intel
//! build translated by Rosetta 2 on Apple silicon, or a Linux build running
//! under an emulator (box64, qemu-user) on the other 64-bit architecture.
//! It names the exact release package to install instead.
//!
//! Windows has no ARM64 build yet, so an x64 build under emulation on ARM64 is
//! the right download there and is not reported. A 32-bit Windows cannot start
//! the x64 build at all; the NSIS installer refuses it (see
//! `packaging/windows/compare-hooks.nsh`).

use serde::Serialize;

use super::InstallKind;

/// Public repository that hosts the release packages.
pub const RELEASE_REPO: &str = "GaMa87/gall";

/// The processor architecture of the host, which differs from
/// [`std::env::consts::ARCH`] when the running build is translated or emulated.
pub fn host_arch() -> &'static str {
    #[cfg(debug_assertions)]
    if let Ok(v) = std::env::var("GALL_TEST_HOST_ARCH") {
        match v.trim() {
            "aarch64" => return "aarch64",
            "x86_64" => return "x86_64",
            _ => {}
        }
    }
    host_arch_hint().unwrap_or(std::env::consts::ARCH)
}

#[cfg(target_os = "macos")]
fn host_arch_hint() -> Option<&'static str> {
    // An Apple silicon build cannot run on an Intel Mac, so only an Intel
    // build can be translated: Rosetta 2 sets `sysctl.proc_translated` to 1.
    if !cfg!(target_arch = "x86_64") {
        return None;
    }
    let mut value: libc::c_int = 0;
    let mut size = std::mem::size_of::<libc::c_int>();
    // SAFETY: the name is NUL-terminated, `value` and `size` describe a valid
    // `c_int` buffer, and no new value is written.
    let rc = unsafe {
        libc::sysctlbyname(
            c"sysctl.proc_translated".as_ptr(),
            (&mut value as *mut libc::c_int).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (rc == 0 && value == 1).then_some("aarch64")
}

#[cfg(target_os = "linux")]
fn host_arch_hint() -> Option<&'static str> {
    std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|text| cpuinfo_arch(&text))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn host_arch_hint() -> Option<&'static str> {
    None
}

/// Reads the CPU family from `/proc/cpuinfo`. Emulators such as box64 pass the
/// host's file through, so it names the real processor. Returns `None` when the
/// text names neither family (emulators that fake the file stay undetected).
pub fn cpuinfo_arch(text: &str) -> Option<&'static str> {
    let key = |line: &str| line.split(':').next().unwrap_or("").trim().to_string();
    let mut arm = false;
    let mut x86 = false;
    for line in text.lines() {
        match key(line).as_str() {
            "CPU implementer" | "CPU architecture" => arm = true,
            "vendor_id" => x86 = true,
            _ => {}
        }
    }
    match (arm, x86) {
        (true, false) => Some("aarch64"),
        (false, true) => Some("x86_64"),
        _ => None,
    }
}

/// Linux package family of the host, used to pick `.deb` or `.rpm`.
pub fn linux_package_family() -> Option<&'static str> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let has = |p: &str| std::path::Path::new(p).exists();
    if has("/etc/debian_version") || has("/var/lib/dpkg/status") {
        Some("deb")
    } else if has("/etc/redhat-release") || has("/etc/fedora-release") || has("/var/lib/rpm") {
        Some("rpm")
    } else {
        None
    }
}

/// A running build made for another processor than the host's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildMismatch {
    pub os: String,
    /// Architecture the running build was compiled for.
    pub build_arch: String,
    /// Architecture of the host processor.
    pub host_arch: String,
    /// Exact release package to install instead, when Gall can tell which.
    pub asset: Option<String>,
    /// Download link of `asset` for the running version.
    pub asset_url: Option<String>,
    /// Release page of the running version, listing every package.
    pub release_url: String,
    /// Gall was installed by a package manager or store, which should install the native build.
    pub managed: bool,
    /// The next in-app update installs the native build by itself.
    pub update_switches: bool,
}

/// Whether the in-app updater should fetch the host's native build instead of
/// the running build's. Only where detection is definitive (Rosetta 2).
pub fn updater_should_switch(os: &str, build_arch: &str, host_arch: &str) -> bool {
    os == "macos" && build_arch == "x86_64" && host_arch == "aarch64"
}

/// Describes the mismatch between the running build and the host, if any.
pub fn build_mismatch(
    os: &str,
    build_arch: &str,
    host_arch: &str,
    version: &str,
    install_kind: InstallKind,
    linux_family: Option<&str>,
) -> Option<BuildMismatch> {
    if build_arch == host_arch {
        return None;
    }
    let native = |x86: &'static str, arm: &'static str| match host_arch {
        "x86_64" => Some(x86),
        "aarch64" => Some(arm),
        _ => None,
    };
    let managed = matches!(
        install_kind,
        InstallKind::Flatpak | InstallKind::Snap | InstallKind::DistroPackage
    );
    let asset = match os {
        "macos" => native("x64", "aarch64").map(|a| format!("Gall_{version}_{a}.dmg")),
        "linux" if managed => None,
        "linux" => {
            let rpm = || native("x86_64", "aarch64").map(|a| format!("Gall-{version}-1.{a}.rpm"));
            let deb = || native("amd64", "arm64").map(|a| format!("Gall_{version}_{a}.deb"));
            let image =
                || native("amd64", "aarch64").map(|a| format!("Gall_{version}_{a}.AppImage"));
            match (install_kind, linux_family) {
                (InstallKind::SystemPackage, Some("deb")) => deb(),
                (InstallKind::SystemPackage, Some("rpm")) => rpm(),
                _ => image(),
            }
        }
        // No Windows ARM64 build exists; the x64 build is the right one.
        _ => return None,
    };
    if !matches!(host_arch, "x86_64" | "aarch64") {
        return None;
    }
    let release_url = format!("https://github.com/{RELEASE_REPO}/releases/tag/v{version}");
    let asset_url = asset
        .as_ref()
        .map(|a| format!("https://github.com/{RELEASE_REPO}/releases/download/v{version}/{a}"));
    Some(BuildMismatch {
        os: os.into(),
        build_arch: build_arch.into(),
        host_arch: host_arch.into(),
        asset,
        asset_url,
        release_url,
        managed,
        update_switches: updater_should_switch(os, build_arch, host_arch),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpuinfo_names_the_real_processor_family() {
        let arm =
            "processor\t: 0\nBogoMIPS\t: 48.00\nCPU implementer\t: 0x41\nCPU architecture: 8\n";
        let x86 = "processor\t: 0\nvendor_id\t: GenuineIntel\nflags\t\t: fpu vme\n";
        assert_eq!(cpuinfo_arch(arm), Some("aarch64"));
        assert_eq!(cpuinfo_arch(x86), Some("x86_64"));
        assert_eq!(cpuinfo_arch("processor : 0\n"), None);
        assert_eq!(cpuinfo_arch(&format!("{arm}{x86}")), None);
    }

    #[test]
    fn matching_builds_and_windows_report_nothing() {
        let none = |os, b, h| build_mismatch(os, b, h, "1.2.3", InstallKind::Local, None);
        assert_eq!(none("macos", "aarch64", "aarch64"), None);
        assert_eq!(none("linux", "x86_64", "x86_64"), None);
        assert_eq!(none("windows", "x86_64", "aarch64"), None);
    }

    #[test]
    fn rosetta_points_to_the_apple_silicon_dmg_and_switches_updates() {
        let m = build_mismatch(
            "macos",
            "x86_64",
            "aarch64",
            "1.2.3",
            InstallKind::MacOsApp,
            None,
        )
        .unwrap();
        assert_eq!(m.asset.as_deref(), Some("Gall_1.2.3_aarch64.dmg"));
        assert_eq!(
            m.asset_url.as_deref(),
            Some("https://github.com/GaMa87/gall/releases/download/v1.2.3/Gall_1.2.3_aarch64.dmg")
        );
        assert_eq!(
            m.release_url,
            "https://github.com/GaMa87/gall/releases/tag/v1.2.3"
        );
        assert!(m.update_switches);
        assert!(!m.managed);
    }

    #[test]
    fn linux_picks_the_package_of_the_same_kind() {
        let asset = |kind, family| {
            build_mismatch("linux", "x86_64", "aarch64", "1.2.3", kind, family)
                .unwrap()
                .asset
        };
        assert_eq!(
            asset(InstallKind::AppImage, Some("deb")).as_deref(),
            Some("Gall_1.2.3_aarch64.AppImage")
        );
        assert_eq!(
            asset(InstallKind::SystemPackage, Some("deb")).as_deref(),
            Some("Gall_1.2.3_arm64.deb")
        );
        assert_eq!(
            asset(InstallKind::SystemPackage, Some("rpm")).as_deref(),
            Some("Gall-1.2.3-1.aarch64.rpm")
        );
        assert_eq!(
            asset(InstallKind::SystemPackage, None).as_deref(),
            Some("Gall_1.2.3_aarch64.AppImage")
        );
        let flatpak = build_mismatch(
            "linux",
            "x86_64",
            "aarch64",
            "1.2.3",
            InstallKind::Flatpak,
            None,
        )
        .unwrap();
        assert!(flatpak.managed && flatpak.asset.is_none() && !flatpak.update_switches);
        let back = build_mismatch(
            "linux",
            "aarch64",
            "x86_64",
            "1.2.3",
            InstallKind::SystemPackage,
            Some("deb"),
        )
        .unwrap();
        assert_eq!(back.asset.as_deref(), Some("Gall_1.2.3_amd64.deb"));
    }
}
