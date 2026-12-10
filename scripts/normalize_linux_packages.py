#!/usr/bin/env python3
"""Normalize Linux .deb and .rpm bundles to ship lowercase gall.desktop.

Tauri's Linux bundler derives the `.desktop` filename from `productName` ("Gall"),
emitting `/usr/share/applications/Gall.desktop`, while Gall's canonical desktop ID
everywhere else (AppStream metainfo, default-file-manager integration, Arch/AUR/COPR
packages) is lowercase `gall.desktop`.

Usage:
    python3 scripts/normalize_linux_packages.py <package.deb|package.rpm> [...]
"""

import argparse
import os
import re
import shutil
import stat
import subprocess
import sys
import tempfile
from dataclasses import dataclass, field
from pathlib import Path

LEGACY_DESKTOP_REL = Path("usr/share/applications/Gall.desktop")
CANONICAL_DESKTOP_REL = Path("usr/share/applications/gall.desktop")
LEGACY_DESKTOP_ABS = "/usr/share/applications/Gall.desktop"
CANONICAL_DESKTOP_ABS = "/usr/share/applications/gall.desktop"

RPM_NONE = "(none)"


def run(cmd, *, cwd=None, check=True):
    result = subprocess.run(
        cmd,
        cwd=cwd,
        text=True,
        capture_output=True,
    )
    if check and result.returncode != 0:
        detail = (result.stderr or result.stdout or "").strip()
        raise RuntimeError(f"Command failed ({result.returncode}): {' '.join(cmd)}\n{detail}")
    return result


def normalize_md5sums_text(text: str) -> str:
    """Rewrite md5sums entry for Gall.desktop to gall.desktop while keeping all other lines."""
    out = []
    for line in text.splitlines(keepends=True):
        m = re.match(r"^([0-9a-fA-F]{32})(\s+)(\.?/?usr/share/applications/)Gall\.desktop(\r?\n?)$", line)
        if m:
            out.append(f"{m.group(1)}{m.group(2)}{m.group(3)}gall.desktop{m.group(4)}")
        else:
            out.append(line)
    return "".join(out)


def normalize_desktop_in_tree(root: Path, label: str) -> bool:
    """Rename usr/share/applications/Gall.desktop -> gall.desktop inside extracted tree.

    Returns True if renamed, False if already normalized.
    """
    legacy = root / LEGACY_DESKTOP_REL
    canonical = root / CANONICAL_DESKTOP_REL
    if legacy.exists() and canonical.exists():
        raise ValueError(f"{label}: contains both {LEGACY_DESKTOP_REL} and {CANONICAL_DESKTOP_REL}")
    if legacy.exists():
        legacy.rename(canonical)
        return True
    if canonical.exists():
        return False
    raise ValueError(f"{label}: missing {CANONICAL_DESKTOP_REL} and {LEGACY_DESKTOP_REL}")


def verify_deb_listing(listing: str, label: str) -> None:
    """Assert dpkg-deb -c output has canonical gall.desktop and not Gall.desktop."""
    paths = set()
    for line in listing.splitlines():
        parts = line.split()
        if not parts:
            continue
        # Handle symlink display `a -> b` by taking token before `->` if present.
        if "->" in parts:
            path_token = parts[parts.index("->") - 1]
        else:
            path_token = parts[-1]
        paths.add(path_token.lstrip("./"))
    if str(LEGACY_DESKTOP_REL) in paths:
        raise ValueError(f"{label}: still contains {LEGACY_DESKTOP_REL}")
    if str(CANONICAL_DESKTOP_REL) not in paths:
        raise ValueError(f"{label}: missing {CANONICAL_DESKTOP_REL}")


def normalize_deb(deb_path: Path) -> bool:
    """Normalize a .deb package in place. Returns True if modified."""
    deb_path = deb_path.resolve()
    with tempfile.TemporaryDirectory(prefix="gall-deb-norm-") as tmp:
        root = Path(tmp) / "root"
        run(["dpkg-deb", "-R", str(deb_path), str(root)])

        changed = normalize_desktop_in_tree(root, deb_path.name)

        debian_dir = root / "DEBIAN"
        md5sums = debian_dir / "md5sums"
        if md5sums.is_file():
            original_md5 = md5sums.read_text(encoding="utf-8")
            updated_md5 = normalize_md5sums_text(original_md5)
            if updated_md5 != original_md5:
                md5sums.write_text(updated_md5, encoding="utf-8")
                changed = True

        for script_name in ("preinst", "postinst", "prerm", "postrm"):
            script = debian_dir / script_name
            if script.is_file() and "Gall.desktop" in script.read_text(encoding="utf-8", errors="replace"):
                raise ValueError(f"{deb_path.name}: maintainer script DEBIAN/{script_name} references Gall.desktop")

        if changed:
            rebuilt = deb_path.with_name(f".{deb_path.name}.norm-tmp")
            try:
                run(["dpkg-deb", "--root-owner-group", "-Zgzip", "-b", str(root), str(rebuilt)])
                verify_deb_listing(run(["dpkg-deb", "-c", str(rebuilt)]).stdout, deb_path.name)
                os.replace(rebuilt, deb_path)
            finally:
                if rebuilt.exists():
                    rebuilt.unlink()
        else:
            verify_deb_listing(run(["dpkg-deb", "-c", str(deb_path)]).stdout, deb_path.name)
        return changed


@dataclass
class RpmMetadata:
    name: str
    version: str
    release: str
    arch: str
    summary: str
    license: str
    description: str
    epoch: str | None = None
    url: str | None = None
    group: str | None = None
    packager: str | None = None
    vendor: str | None = None
    requires: list[str] = field(default_factory=list)
    provides: list[str] = field(default_factory=list)
    recommends: list[str] = field(default_factory=list)
    suggests: list[str] = field(default_factory=list)
    enhances: list[str] = field(default_factory=list)
    supplements: list[str] = field(default_factory=list)
    conflicts: list[str] = field(default_factory=list)
    obsoletes: list[str] = field(default_factory=list)
    files: list[tuple[int, str]] = field(default_factory=list)


def _rpm_escape_spec_path(path: str) -> str:
    escaped = path.replace("%", "%%").replace("\\", "\\\\").replace('"', '\\"')
    return f'"{escaped}"'


def _filter_rpm_deps(lines: list[str]) -> list[str]:
    out = []
    for raw in lines:
        item = raw.strip()
        if not item or item == RPM_NONE or item.startswith("rpmlib("):
            continue
        if item not in out:
            out.append(item)
    return out


def _filter_extra_provides(lines: list[str], name: str) -> list[str]:
    """Keep explicit Provides while dropping auto-generated package self-provides."""
    out = []
    for item in _filter_rpm_deps(lines):
        if item == name or item.startswith(f"{name} =") or item.startswith(f"{name}("):
            continue
        out.append(item)
    return out


def normalize_rpm_file_entries(files: list[tuple[int, str]], label: str) -> tuple[list[tuple[int, str]], bool]:
    """Rename /usr/share/applications/Gall.desktop -> gall.desktop in an RPM file list."""
    paths = [path for _, path in files]
    has_legacy = LEGACY_DESKTOP_ABS in paths
    has_canonical = CANONICAL_DESKTOP_ABS in paths
    if has_legacy and has_canonical:
        raise ValueError(f"{label}: contains both {LEGACY_DESKTOP_ABS} and {CANONICAL_DESKTOP_ABS}")
    if not has_legacy and not has_canonical:
        raise ValueError(f"{label}: missing {CANONICAL_DESKTOP_ABS} and {LEGACY_DESKTOP_ABS}")
    if not has_legacy:
        return list(files), False
    normalized = [
        (mode, CANONICAL_DESKTOP_ABS if path == LEGACY_DESKTOP_ABS else path)
        for mode, path in files
    ]
    return normalized, True


def build_rpm_spec(meta: RpmMetadata, payload_dir: Path) -> str:
    """Build an rpmbuild spec that reproduces metadata and normalized file ownership."""
    lines = [
        "%global debug_package %{nil}",
        "%global __strip /bin/true",
        "%global _build_id_links none",
        "%global _binary_payload w6.gzdio",
        "%global _binary_filedigest_algorithm 8",
        "",
        f"Name:           {meta.name}",
        f"Version:        {meta.version}",
        f"Release:        {meta.release}",
    ]
    if meta.epoch is not None:
        lines.append(f"Epoch:          {meta.epoch}")
    lines.extend([
        f"Summary:        {meta.summary}",
        f"License:        {meta.license}",
    ])
    if meta.url:
        lines.append(f"URL:            {meta.url}")
    if meta.group:
        lines.append(f"Group:          {meta.group}")
    if meta.packager:
        lines.append(f"Packager:       {meta.packager}")
    if meta.vendor:
        lines.append(f"Vendor:         {meta.vendor}")
    lines.append("AutoReqProv:    no")

    for tag, values in (
        ("Requires", meta.requires),
        ("Provides", meta.provides),
        ("Recommends", meta.recommends),
        ("Suggests", meta.suggests),
        ("Enhances", meta.enhances),
        ("Supplements", meta.supplements),
        ("Conflicts", meta.conflicts),
        ("Obsoletes", meta.obsoletes),
    ):
        for val in values:
            lines.append(f"{tag}:        {val}")

    lines.extend([
        "",
        "%description",
        meta.description.rstrip("\n"),
        "",
        "%install",
        f"cp -a '{str(payload_dir)}'/. '%{{buildroot}}/'",
        "",
        "%files",
        "%defattr(-,root,root,-)",
    ])
    for mode, path in meta.files:
        quoted = _rpm_escape_spec_path(path)
        if stat.S_ISDIR(mode):
            lines.append(f"%dir {quoted}")
        else:
            lines.append(quoted)
    lines.append("")
    return "\n".join(lines)


def _rpm_query_tag(rpm_path: Path, tag: str) -> str | None:
    val = run(["rpm", "-qp", "--qf", f"%{{{tag}}}", str(rpm_path)]).stdout
    if val == RPM_NONE or val == "":
        return None
    return val


def _rpm_query_list(rpm_path: Path, flag: str) -> list[str]:
    return run(["rpm", "-qp", flag, str(rpm_path)]).stdout.splitlines()


def read_rpm_metadata(rpm_path: Path) -> RpmMetadata:
    for script_tag in ("PREIN", "POSTIN", "PREUN", "POSTUN"):
        if _rpm_query_tag(rpm_path, script_tag) is not None:
            raise ValueError(f"{rpm_path.name}: unexpected RPM scriptlet %{script_tag} is not preserved")

    name = _rpm_query_tag(rpm_path, "NAME")
    version = _rpm_query_tag(rpm_path, "VERSION")
    release = _rpm_query_tag(rpm_path, "RELEASE")
    arch = _rpm_query_tag(rpm_path, "ARCH")
    summary = _rpm_query_tag(rpm_path, "SUMMARY") or ""
    license_str = _rpm_query_tag(rpm_path, "LICENSE") or ""
    description = _rpm_query_tag(rpm_path, "DESCRIPTION") or summary
    if not (name and version and release and arch):
        raise ValueError(f"{rpm_path.name}: incomplete RPM header metadata")

    files_raw = run(["rpm", "-qp", "--qf", "[%{FILEMODES:octal}\t%{FILENAMES}\n]", str(rpm_path)]).stdout
    files: list[tuple[int, str]] = []
    for line in files_raw.splitlines():
        if not line:
            continue
        mode_str, path = line.split("\t", 1)
        files.append((int(mode_str, 8), path))

    return RpmMetadata(
        name=name,
        version=version,
        release=release,
        epoch=_rpm_query_tag(rpm_path, "EPOCH"),
        arch=arch,
        summary=summary,
        license=license_str,
        url=_rpm_query_tag(rpm_path, "URL"),
        group=_rpm_query_tag(rpm_path, "GROUP"),
        packager=_rpm_query_tag(rpm_path, "PACKAGER"),
        vendor=_rpm_query_tag(rpm_path, "VENDOR"),
        description=description,
        requires=_filter_rpm_deps(_rpm_query_list(rpm_path, "--requires")),
        provides=_filter_extra_provides(_rpm_query_list(rpm_path, "--provides"), name),
        recommends=_filter_rpm_deps(_rpm_query_list(rpm_path, "--recommends")),
        suggests=_filter_rpm_deps(_rpm_query_list(rpm_path, "--suggests")),
        enhances=_filter_rpm_deps(_rpm_query_list(rpm_path, "--enhances")),
        supplements=_filter_rpm_deps(_rpm_query_list(rpm_path, "--supplements")),
        conflicts=_filter_rpm_deps(_rpm_query_list(rpm_path, "--conflicts")),
        obsoletes=_filter_rpm_deps(_rpm_query_list(rpm_path, "--obsoletes")),
        files=files,
    )


def _extract_rpm_payload(rpm_path: Path, dest: Path) -> None:
    dest.mkdir(parents=True, exist_ok=True)
    rpm2cpio = subprocess.Popen(
        ["rpm2cpio", str(rpm_path)],
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    cpio = subprocess.Popen(
        ["cpio", "--quiet", "-idm", "--no-absolute-filenames"],
        cwd=dest,
        stdin=rpm2cpio.stdout,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    assert rpm2cpio.stdout is not None
    rpm2cpio.stdout.close()
    _, cpio_err = cpio.communicate()
    _, rpm_err = rpm2cpio.communicate()
    if rpm2cpio.returncode != 0 or cpio.returncode != 0:
        raise RuntimeError(
            f"Failed to extract {rpm_path.name}: "
            f"rpm2cpio={rpm2cpio.returncode} ({rpm_err.decode(errors='replace').strip()}), "
            f"cpio={cpio.returncode} ({cpio_err.decode(errors='replace').strip()})"
        )


def verify_rpm(rpm_path: Path, expected: RpmMetadata) -> None:
    actual = read_rpm_metadata(rpm_path)
    actual_paths = [path for _, path in actual.files]
    expected_paths = [path for _, path in expected.files]
    if LEGACY_DESKTOP_ABS in actual_paths:
        raise ValueError(f"{rpm_path.name}: still contains {LEGACY_DESKTOP_ABS}")
    if CANONICAL_DESKTOP_ABS not in actual_paths:
        raise ValueError(f"{rpm_path.name}: missing {CANONICAL_DESKTOP_ABS}")
    if sorted(actual_paths) != sorted(expected_paths):
        raise ValueError(
            f"{rpm_path.name}: file list mismatch after rebuild: "
            f"missing={sorted(set(expected_paths) - set(actual_paths))}, "
            f"extra={sorted(set(actual_paths) - set(expected_paths))}"
        )
    for field_name in ("name", "version", "release", "epoch", "arch", "license", "requires"):
        if getattr(actual, field_name) != getattr(expected, field_name):
            raise ValueError(
                f"{rpm_path.name}: {field_name} mismatch after rebuild: "
                f"{getattr(actual, field_name)!r} != {getattr(expected, field_name)!r}"
            )


def normalize_rpm(rpm_path: Path) -> bool:
    """Normalize an .rpm package in place. Returns True if modified."""
    rpm_path = rpm_path.resolve()
    meta = read_rpm_metadata(rpm_path)
    normalized_files, changed = normalize_rpm_file_entries(meta.files, rpm_path.name)
    meta.files = normalized_files
    if not changed:
        verify_rpm(rpm_path, meta)
        return False

    with tempfile.TemporaryDirectory(prefix="gall-rpm-norm-") as tmp:
        work = Path(tmp)
        payload = work / "payload"
        _extract_rpm_payload(rpm_path, payload)
        normalize_desktop_in_tree(payload, rpm_path.name)

        topdir = work / "rpmbuild"
        for sub in ("BUILD", "BUILDROOT", "RPMS", "SOURCES", "SPECS", "SRPMS"):
            (topdir / sub).mkdir(parents=True, exist_ok=True)
        spec_path = topdir / "SPECS" / f"{meta.name}.spec"
        spec_path.write_text(build_rpm_spec(meta, payload), encoding="utf-8")

        run([
            "rpmbuild",
            "-bb",
            "--target",
            meta.arch,
            "--define",
            f"_topdir {topdir}",
            str(spec_path),
        ])

        built = sorted((topdir / "RPMS").rglob("*.rpm"))
        if len(built) != 1:
            raise RuntimeError(f"Expected 1 rebuilt RPM for {rpm_path.name}, found {len(built)}")

        verify_rpm(built[0], meta)

        rebuilt = rpm_path.with_name(f".{rpm_path.name}.norm-tmp")
        try:
            shutil.copyfile(built[0], rebuilt)
            os.replace(rebuilt, rpm_path)
        finally:
            if rebuilt.exists():
                rebuilt.unlink()
    return True


def normalize_package(path: Path) -> bool:
    if path.suffix == ".deb":
        return normalize_deb(path)
    if path.suffix == ".rpm":
        return normalize_rpm(path)
    raise ValueError(f"Unsupported package format (expected .deb or .rpm): {path}")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("packages", nargs="+", type=Path, help=".deb and/or .rpm packages to normalize")
    args = parser.parse_args(argv)

    for pkg in args.packages:
        if not pkg.is_file():
            raise FileNotFoundError(f"Package not found: {pkg}")
        changed = normalize_package(pkg)
        state = "normalized" if changed else "already normalized"
        print(f"{pkg}: {state} ({CANONICAL_DESKTOP_ABS})")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (ValueError, OSError, RuntimeError) as err:
        sys.exit(f"normalize_linux_packages failed: {err}")
