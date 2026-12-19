#!/usr/bin/env python3
"""Stage and verify Gall packages before a release tag can promote them."""

import argparse
import base64
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
from datetime import datetime, timezone
from pathlib import Path

PLATFORMS = (
    "linux-x86_64", "linux-aarch64", "windows-x86_64", "darwin-aarch64", "darwin-x86_64",
)


def release_version():
    version = tomllib.loads(Path("Cargo.toml").read_text(encoding="utf-8"))["workspace"]["package"]["version"]
    numeric = r"(0|[1-9][0-9]*)"
    prerelease = r"([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)"
    match = re.fullmatch(rf"{numeric}\.{numeric}\.{numeric}(?:-{prerelease})?", version)
    if not match:
        raise ValueError(f"Unsupported release version: {version}")
    config = json.loads(Path("src-tauri/tauri.conf.json").read_text(encoding="utf-8"))
    wix_version = config["bundle"]["windows"].get("wix", {}).get("version")
    components = wix_version.split(".") if wix_version else list(filter(None, match.groups()))
    limits = (255, 255, 65535, 65535)
    if len(components) not in (3, 4) or any(
        not re.fullmatch(r"[0-9]+", component) or int(component) > limit
        for component, limit in zip(components, limits)
    ):
        raise ValueError(
            f"Version {version} is incompatible with WiX. Use a numeric prerelease like "
            "0.4.0-1 or set bundle.windows.wix.version to a numeric Windows installer version."
        )
    for directory in (Path("."), Path("ui")):
        for name in ("package.json", "package-lock.json"):
            path = directory / name
            manifest = json.loads(path.read_text(encoding="utf-8"))
            versions = [manifest["version"]]
            if name == "package-lock.json":
                versions.append(manifest["packages"][""]["version"])
            if any(value != version for value in versions):
                raise ValueError(f"{path} does not match Cargo version {version}")
    return version


def package_layout(platform, version):
    """Return source paths by release filename and updater targets by release filename."""
    prefix = f"Gall_{version}"
    bundle = Path("target/release/bundle")
    dist = Path("dist")
    os_name, arch = platform.split("-", 1)
    if os_name == "linux":
        deb_arch = "amd64" if arch == "x86_64" else "arm64"
        image_arch = "amd64" if arch == "x86_64" else "aarch64"
        image = f"{prefix}_{image_arch}.AppImage"
        deb = f"{prefix}_{deb_arch}.deb"
        rpm = f"Gall-{version}-1.{arch}.rpm"
        update = f"{prefix}_linux_{arch}_update.tar.gz"
        report = f"{prefix}_linux_{arch}_webkitgtk.txt"
        files = {
            image: bundle / "appimage" / image,
            deb: bundle / "deb" / deb,
            rpm: bundle / "rpm" / rpm,
            update: dist / update,
            report: dist / report,
        }
        return files, {
            platform: image,
            f"{platform}-appimage": image,
            f"{platform}-deb": deb,
            f"{platform}-rpm": rpm,
            f"{platform}-bin": update,
        }

    if os_name == "windows":
        nsis = f"{prefix}_x64-setup.exe"
        msi = f"{prefix}_x64_en-US.msi"
        update = f"{prefix}_windows_x64_update.zip"
        portable = f"Gall-{version}-windows-x64-portable.zip"
        source = f"{prefix}_quickshare-windows-source.tar.gz"
        return {
            nsis: bundle / "nsis" / nsis,
            msi: bundle / "msi" / msi,
            update: dist / update,
            portable: dist / portable,
            source: dist / source,
        }, {
            platform: nsis,
            f"{platform}-nsis": nsis,
            f"{platform}-msi": msi,
            f"{platform}-bin": update,
        }

    bundle = Path(f"target/{arch}-apple-darwin/release/bundle")
    bundle_arch = "x64" if arch == "x86_64" else "aarch64"
    dmg = f"{prefix}_{bundle_arch}.dmg"
    archive = f"{prefix}_{bundle_arch}.app.tar.gz"
    update = f"{prefix}_darwin_{arch}_update.tar.gz"
    return {
        dmg: bundle / "dmg" / dmg,
        archive: bundle / "macos/Gall.app.tar.gz",
        update: dist / update,
    }, {
        platform: archive,
        f"{platform}-app": update,
    }


def changelog_section(version, text):
    """Return the body of `## <version>` in CHANGELOG.md, or an empty string."""
    lines = text.splitlines()
    body = None
    for line in lines:
        if line.startswith("## "):
            if body is not None:
                break
            title = line[3:].strip()
            if title == version or title.startswith(f"{version} "):
                body = []
            continue
        if body is not None:
            body.append(line)
    return "\n".join(body or []).strip()


def release_notes(version, repository, changelog):
    """Release description that sorts the downloads by operating system.

    GitHub lists assets alphabetically and cannot group them, so the description
    links each package under its system with the question that picks it.
    """
    base = f"https://github.com/{repository}/releases/download/v{version}"
    linux_x86, _ = package_layout("linux-x86_64", version)
    linux_arm, _ = package_layout("linux-aarch64", version)
    windows, _ = package_layout("windows-x86_64", version)

    def link(name):
        return f"[`{name}`]({base}/{name})"

    def find(files, suffix):
        return next(name for name in files if name.endswith(suffix))

    v = version
    notes = f"""## Download

Find your system below and pick the file for your processor. Every other file at the bottom
of this page is for the built-in updater or for verification; you don't need it.

### macOS

| Your Mac | Download |
| --- | --- |
| **Apple silicon**: Apple menu › About This Mac shows *Chip: Apple M1, M2, M3…* | {link(f"Gall_{v}_aarch64.dmg")} |
| **Intel**: About This Mac shows *Processor: Intel* | {link(f"Gall_{v}_x64.dmg")} |

Open the disk image and drag Gall to Applications. If you pick the Intel file on an Apple silicon
Mac, Gall tells you and its next update switches to the Apple silicon version by itself.

### Windows (10 and 11, 64-bit)

| How to install | Download |
| --- | --- |
| **Installer** (recommended) | {link(find(windows, "-setup.exe"))} |
| MSI, for managed or company deployment | {link(find(windows, ".msi"))} |
| Portable ZIP, no installation | {link(find(windows, "-portable.zip"))} |

Windows on ARM runs this build through Windows' built-in emulation. 32-bit Windows is not
supported; the installer says so and stops.

### Linux

Run `uname -m` in a terminal: `x86_64` means the Intel/AMD column, `aarch64` the ARM column.

| Package | Intel/AMD (`x86_64`) | ARM (`aarch64`) |
| --- | --- | --- |
| **AppImage**, any distribution | {link(find(linux_x86, ".AppImage"))} | {link(find(linux_arm, ".AppImage"))} |
| Debian, Ubuntu, Mint (`.deb`) | {link(find(linux_x86, ".deb"))} | {link(find(linux_arm, ".deb"))} |
| Fedora, openSUSE (`.rpm`) | {link(find(linux_x86, ".rpm"))} | {link(find(linux_arm, ".rpm"))} |

Prefer a package manager? See [Install](https://gama87.github.io/gall/#install).

[Corresponding source for the bundled Quick Share service on every platform (GPL)]({base}/Gall_{version}_quickshare-windows-source.tar.gz)
"""
    section = changelog_section(version, changelog)
    if section:
        notes += f"\n## What's new\n\n{section}\n"
    notes += "\nChecksums for every file are in `SHA256SUMS`.\n"
    return notes


def require_file(path):
    if not path.is_file() or path.stat().st_size == 0:
        raise ValueError(f"Missing or empty release file: {path}")
    return path


def stage_packages(platform, version, output):
    files, targets = package_layout(platform, version)
    output.mkdir()
    for name, path in files.items():
        shutil.copyfile(require_file(path), output / name)
    for name in sorted(set(targets.values())):
        signature = files[name].with_name(files[name].name + ".sig")
        shutil.copyfile(require_file(signature), output / f"{name}.sig")


def collect_packages(version, root):
    packages = {}
    targets = {}
    for platform in PLATFORMS:
        directory = root / f"candidate-packages-{platform}"
        files, platform_targets = package_layout(platform, version)
        expected = set(files) | {f"{name}.sig" for name in platform_targets.values()}
        actual = {path.name for path in directory.iterdir()}
        if expected != actual:
            raise ValueError(
                f"{platform}: missing {sorted(expected - actual)}, extra {sorted(actual - expected)}"
            )
        for name in sorted(expected):
            if name in packages:
                raise ValueError(f"Duplicate release filename: {name}")
            packages[name] = require_file(directory / name)
        targets.update(platform_targets)
    return packages, targets


def signed_version(signature):
    """The `version:` field of a base64 Minisign signature's trusted comment, or None."""
    text = base64.b64decode(signature, validate=True).decode("utf-8", "replace")
    for line in text.splitlines():
        if line.startswith("trusted comment: "):
            for field in line[len("trusted comment: "):].split("\t"):
                if field.startswith("version:"):
                    return field[len("version:"):]
    return None


def verify_packages(version, root, metadata, repository, public_key):
    packages, targets = collect_packages(version, root)
    signatures = {}
    with tempfile.TemporaryDirectory() as directory:
        pub_path = Path(directory) / "gall.pub"
        pub_path.write_bytes(base64.b64decode(public_key.strip(), validate=True))
        sig_path = Path(directory) / "package.minisig"
        for name in sorted(set(targets.values())):
            signature = packages[f"{name}.sig"].read_text().strip()
            sig_path.write_bytes(base64.b64decode(signature, validate=True))
            subprocess.run(
                ["minisign", "-q", "-Vm", str(packages[name]), "-p", str(pub_path),
                 "-x", str(sig_path)],
                check=True,
            )
            # Gall refuses an update whose signature does not name the version it offers.
            if signed_version(signature) != version:
                raise ValueError(f"{name}.sig is not signed for version {version}")
            signatures[name] = signature
    manifest = {
        "version": version,
        "notes": "See CHANGELOG.md for details. Linux, Windows and macOS are supported.",
        "pub_date": datetime.now(timezone.utc).isoformat(timespec="seconds"),
        "platforms": {
            target: {
                "url": f"https://github.com/{repository}/releases/download/v{version}/{name}",
                "signature": signatures[name],
            }
            for target, name in targets.items()
        },
    }
    metadata.mkdir()
    manifest_path = metadata / "latest.json"
    manifest_path.write_text(json.dumps(manifest, indent=2) + "\n")
    packages["latest.json"] = manifest_path
    (metadata / "SHA256SUMS").write_text(checksums(packages))


def file_hash(path):
    with path.open("rb") as handle:
        return hashlib.file_digest(handle, "sha256").hexdigest()


def checksums(packages):
    return "".join(f"{file_hash(path)}  {name}\n" for name, path in sorted(packages.items()))


def prepare_draft(version, root, output):
    packages, _ = collect_packages(version, root)
    metadata = root / "candidate-metadata"
    packages["latest.json"] = require_file(metadata / "latest.json")
    sums = require_file(metadata / "SHA256SUMS")
    if sums.read_text() != checksums(packages):
        raise ValueError("Downloaded packages do not match the verified candidate checksums")
    output.mkdir()
    for name, path in packages.items():
        shutil.copyfile(path, output / name)
    shutil.copyfile(sums, output / sums.name)


def verify_upload(version, output, status_path):
    status = json.loads(status_path.read_text())
    if not status["isDraft"] or status["isPrerelease"] != ("-" in version):
        raise ValueError("Release has the wrong draft or prerelease status")
    expected = {path.name: f"sha256:{file_hash(path)}" for path in output.iterdir()}
    actual = {asset["name"]: asset["digest"] for asset in status["assets"]}
    if expected != actual:
        mismatches = sorted(name for name in expected.keys() | actual.keys()
                            if expected.get(name) != actual.get(name))
        raise ValueError(f"Draft assets missing, extra or mismatched: {', '.join(mismatches)}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("version")
    stage = commands.add_parser("stage")
    stage.add_argument("platform", choices=PLATFORMS)
    stage.add_argument("output", type=Path)
    for command in ("verify", "draft"):
        subparser = commands.add_parser(command)
        subparser.add_argument("root", type=Path)
        subparser.add_argument("output", type=Path)
    notes = commands.add_parser("notes")
    notes.add_argument("repository")
    notes.add_argument("output", type=Path)
    upload = commands.add_parser("verify-upload")
    upload.add_argument("output", type=Path)
    upload.add_argument("status", type=Path)
    args = parser.parse_args()
    version = release_version()
    if args.command == "version":
        print(version)
    elif args.command == "stage":
        stage_packages(args.platform, version, args.output)
    elif args.command == "verify":
        verify_packages(
            version, args.root, args.output, os.environ["GITHUB_REPOSITORY"],
            os.environ["GALL_UPDATER_PUBLIC_KEY"],
        )
    elif args.command == "notes":
        changelog = Path("CHANGELOG.md").read_text(encoding="utf-8")
        args.output.write_text(release_notes(version, args.repository, changelog), encoding="utf-8")
    elif args.command == "draft":
        prepare_draft(version, args.root, args.output)
    else:
        verify_upload(version, args.output, args.status)


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        sys.exit(f"Release validation failed: {error}")
