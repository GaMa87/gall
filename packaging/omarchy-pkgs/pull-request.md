# Pull request for `omacom/omarchy-pkgs`

Submitted on 2026-12-02 as <https://github.com/omacom/omarchy-pkgs/pull/4430> (branch `gall` of the fork `GaMa87/omarchy-pkgs`). Base branch: `master`. Files: `pkgbuilds/gall/PKGBUILD`, `pkgbuilds/gall/.omarchy/package.json` and the `gall` line in `release/owners.json`. `scripts/omarchy-pkg.sh release 0.3.7` prepares that checkout and runs the checks listed below. Run it again just before submitting, and keep this text to what that run shows.

## Title

gall: add 0.3.7

## Description

[Gall 0.3.7](https://github.com/GaMa87/gall/releases/tag/v0.3.7) is a feature-rich dual-pane / Miller-column GUI file manager written in Rust and Tauri 2 (MIT licensed), built in the Omarchy style: everything is reachable from the keyboard, with live Omarchy theme & language sync, fuzzy quick-open and content search, file/folder compare, a built-in Git workspace, archive browsing, and undo for file operations. I am its author.

The recipe builds from the tagged source tarball for `x86_64` and `aarch64`. The upstream watch follows GitHub Releases so future versions can sync automatically.

### Omarchy & system integration

- Follows the active Omarchy theme (dark/light, colours, rounding, glassy, language) live and installs context-menu actions for Omarchy tools in `/usr/share/gall/actions.d/`.
- Built with `GALL_PACKAGE_MANAGED=1` and ships a marker file, so Gall never downloads or installs its own updates — `omarchy update` / `pacman` own updates. (At startup it only checks `latest.json` to show a notice when a newer release exists.)
- Does not take over as the default file manager (no `org.freedesktop.FileManager1` D-Bus activation file; registers the name only while running so "Show in folder" can open in Gall).
- Ships an optional `xdg-desktop-portal-gall` FileChooser backend, used only if selected in `portals.conf`.
- Conflicts with `gall-bin` (binary package name).

### Tested on `x86_64` (`v0.3.7` published tarball)

- `bin/build --package gall` succeeds; `check()` runs `gall-core` library tests (**1214 passed, 0 failed, 12 ignored**).
- `bin/release-owners gall` and `bin/release-owners --check --base origin/master` pass (434 directories, 66 approvals).
- `helpers/upstream-watch.py check pkgbuilds/gall` reports `already current` (`0.3.7`).
- `tests/run-self-tests.py` passes in an Arch container (**117/117 passed, 1 skipped**).
- `namcap -i pkgbuilds/gall/PKGBUILD` reports 0 errors and 0 warnings (only info `Missing Contributor tag`).
- Clean Arch container verification: `pacman -U` installs `gall 0.3.7-1`, `ldd -r` finds no missing library or symbol on `/usr/bin/gall` or `/usr/bin/xdg-desktop-portal-gall`, `desktop-file-validate` passes, `gall --version` prints `gall 0.3.7`, and `pacman -R` removes it cleanly. (Headless check; does not open a window.)

`aarch64` was not built locally.
