# Pull request for `omacom/omarchy-pkgs`

Not submitted yet. Base branch: `master`. Files: `pkgbuilds/gall/PKGBUILD`, `pkgbuilds/gall/.omarchy/package.json` and the `gall` line in `release/owners.json`. `scripts/omarchy-pkg.sh release 0.3.2` prepares that checkout and runs the checks listed below. Run it again just before submitting, and keep this text to what that run shows.

## Title

gall: add 0.3.2

## Description

Gall 0.3.2 (https://github.com/GaMa87/gall/releases/tag/v0.3.2) is a keyboard-first file manager written in Rust and Tauri 2, MIT licensed. I am its author. It has dual panes and Miller columns, fuzzy file name search, content search, file and folder compare, a Git workspace and undo for file operations, and it follows the current Omarchy theme.

The recipe builds from the tagged source tarball for x86_64 and aarch64. The watch follows GitHub Releases.

What the package does on a system:

- It is built with `GALL_PACKAGE_MANAGED=1` and ships a marker file, so Gall does not download or install its own updates. At startup it still reads `latest.json` from its latest GitHub release to see whether a newer version exists. If one does, it shows a notice, and Settings → Updates says that updates are installed through the package manager.
- It does not make Gall the default file manager. It installs no `org.freedesktop.FileManager1` activation file, but while Gall is running it registers that name on the session bus, so "Show in folder" requests can open in Gall.
- It ships a FileChooser portal backend, which is used only if a `portals.conf` selects it.
- It adds context menu actions for Omarchy tools in `/usr/share/gall/actions.d/`.
- It conflicts with `gall-bin`, the name for a binary package of the same app.

In 0.3.2, `gall --help` and `gall --version` open a window instead of printing. This is fixed for the next release, which is not published yet.

Tested on x86_64:

- `bin/build --package gall` builds. In `check()`, the `gall-core` library tests report 1017 passed, 0 failed and 11 ignored.
- `bin/release-owners gall` and `--check --base origin/master` pass, and `helpers/upstream-watch.py check pkgbuilds/gall` reports "already current".
- `tests/run-self-tests.py` passes in an Arch container (92 of 92).
- `namcap -i` on the PKGBUILD reports no errors or warnings.
- In a clean Arch container, `pacman -U` installs the package and `pacman -R` removes it, `ldd -r` finds no missing library or symbol in either binary, and `desktop-file-validate` accepts the desktop file. This test does not start the app.

I did not build aarch64 locally.
