# Contributing to Gall

Thanks for your interest! Bug reports, ideas, docs and code are all welcome.

## Ground rules

1. **Clean-room.** Read [docs/00-clean-room-policy.md](docs/00-clean-room-policy.md). Never paste code,
   assets, strings or screenshots from proprietary file managers, and never decompile them.
2. **Core first.** Behaviour that can be expressed without UI goes into `crates/gall-core`
   with unit tests. Sorting and filter rules exist in Rust *and* `ui/src/core`; change both, with their tests.
3. **Small PRs** with a clear description. Prefer one topic per PR.

## Setup

```sh
npm install && npm install --prefix ui
npm run dev
```

To run the latest checkout as your everyday Gall on Linux or Omarchy, `./scripts/build-omarchy.sh` builds
the release binary with the bundled UI and installs it to `~/.local/bin/gall`, pointing the launcher entry `~/.local/share/applications/gall.desktop`
at it so an AppImage's entry no longer opens an older copy (`--no-install` only builds,
`--dest <file>` installs elsewhere). It first builds the bundled Android Quick Share service with
`scripts/build-quickshare.sh`, which needs `protoc`, `pkg-config` and the D-Bus headers
(`sudo apt install protobuf-compiler pkg-config libdbus-1-dev`); pass `--no-quickshare` to skip it.

On a Mac, `./scripts/build-macos.sh --install` builds Gall.app from the checkout and copies it to
`/Applications` (`--dmg` also builds the disk image). It first builds the bundled Android Quick Share
service with `scripts/build-quickshare.sh`, which needs `protoc` (`brew install protobuf`); pass
`--no-quickshare` to skip it. On Windows, `./scripts/portable.ps1` builds the portable zip the same
way: it builds the service with `scripts/build-quickshare.ps1` (needs `protoc`, `scoop install protobuf`)
and embeds it; pass `-NoQuickShare` to skip it. After a successful build, it also copies the build to
`%LOCALAPPDATA%\Programs\Gall` (or `-InstallDir`), points a Start menu shortcut there, and retargets a
Gall taskbar pin to it; pin the running Gall once yourself the first time. The script closes Gall
instances running from the installation directory before replacing the executable. Use `-NoInstall`
to build the portable zip without updating the installed copy. `-NoBuild` packages and installs the
existing release binary; combine it with `-NoInstall` to package only. The online `install.ps1`
instead installs the latest published release, not the latest local build. For a plain `npx tauri build`, set
`GALL_QUICKSHARE_BIN` to the service executable (`gall-quickshare.exe` on Windows, `gall-quickshare`
on macOS and Linux) first to embed it.

## Before opening a PR

```sh
npm run lint              # cargo fmt --check, clippy -D warnings, TypeScript, oxlint
npm test                  # Rust + UI unit tests
./scripts/selftest.sh     # UI changes: end-to-end self-test (Linux desktop or headless compositor)
cargo test -p gall-core --release --test undo_fuzz -- --ignored   # file operation or undo changes
```

Changes to archive reading, the Drop Portal protocol or the opening of files with other
applications should also run the matching target in [`fuzz/`](fuzz/README.md) for a few minutes.

Run only the updater integration scenarios with `./scripts/selftest.sh --updates` after
building the bundled debug application. This starts a local loopback signed update
server with a disposable test keypair and exercises the real Settings UI and backend end
to end: an initial 503 endpoint error (with collapsible technical details), automatic
background download, Minisign verification, binary probe (`--gall-update-probe`), staged
restart into a verified user-space overlay, post-restart notification and `active.json`
verification, Settings path display, **Revert** availability, keyboard toggle checks, and
screenshots written to the temporary folder printed by the runner.

Run `./scripts/selftest.sh --git-rebase-submodules [binary]` for the focused ordinary-rebase
regression with an initialized submodule, recursive Git configuration, preserved submodule
edits and Vim-key coverage. It also exercises a staged embedded `.worktrees` repository:
visible changes, refusal before moving HEAD, unstage, local exclusion and successful rebase.
It captures screenshots of the affected states.

For the reported `MaybeSometime` → `Dev` case, prefix that focused command with
`GALL_SELFTEST_REBASE_SOURCE=/path/to/repository`. The runner copies the branches and
staged `.worktrees` gitlink into disposable shared clones, leaving the source untouched.
A genuine conflict in that copy is inspected and aborted through the UI rather than
automatically resolved.

The self-test needs a build with the bundled UI (`npm --prefix ui run build`, then
`cargo build -p gall --features tauri/custom-protocol` and pass that binary to the script):
a debug build that loads the Vite dev server runs the test twice at once (React StrictMode).
The randomized undo test uses the real trash and purges its own items afterwards.

Update `CHANGELOG.md` (section *Unreleased*) and, for features, `docs/04-compatibility-matrix.md`.
If you add a dependency, run `python3 scripts/third_party_notices.py`. Licences must pass `deny.toml`.

## Releases (maintainers)

Bump the version in `Cargo.toml`, `package.json`, `ui/package.json` and their
lockfiles. Tauri inherits the Rust package version. Move *Unreleased* in
`CHANGELOG.md` under the new version and update the AppStream metadata.

1. On a clean release candidate, run `npm --prefix ui run build && npm run lint && npm test`.
   Complete the security review in the private release checkout, then run
   `scripts/release-dryrun.sh` locally.
   The dry run measures Git and app performance and builds Linux packages in a container
   with a throwaway signing key. It requires Podman or Docker. Use `--quick` for workflow,
   key-format and version checks. Use `--packages-only` to reproduce a Linux
   packaging failure independently of the benchmark results.
2. On public `main`, run `gh workflow run release.yml --repo GaMa87/gall --ref main`.
   The five platform builds run in parallel with the normal push CI. Wait for both
   workflows to pass on the same commit. The Release workflow verifies the packages,
   updater signatures and complete asset list before keeping the artifacts for 14 days.
   For dedicated hosted benchmarks, run
   `gh workflow run ci.yml --repo GaMa87/gall --ref main -f benchmarks=true`.
3. Create and push an annotated version tag for the verified commit. The tag must match
   the workspace version. The Release workflow rechecks the candidate's checksums
   and uploads those packages to a draft. For a failed upload, rerun the tag workflow
   or dispatch Release on the existing tag. If the candidate expired, rerun all jobs
   from the original main candidate run to rebuild the same commit.

### Updater signing setup (one time)

The public `GaMa87/gall` repository builds signed updates. The development
repository does not run this release workflow. Before the first updater release:

1. Run `npm run tauri signer generate -- -w ~/.tauri/gall.key` locally.
   Keep the private key and password backed up outside the repository. Never
   commit the private key or paste it into an issue, log or chat.
2. In the public repository's **Settings → Secrets and variables → Actions**, add
   the private key's contents as secret `TAURI_SIGNING_PRIVATE_KEY`, and its
   password as secret `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` (omit it if empty).
3. Add the public key's contents as repository variable `GALL_UPDATER_PUBLIC_KEY`.
   This public value is embedded in the application to verify downloaded updates.
   Keep using the same key for later releases so existing installations trust them.

The workflow enables `createUpdaterArtifacts` only for release builds and attaches
signed update packages, signatures and `latest.json`. Ordinary local builds do not
need a signing key. To test a configured local build, export
`GALL_UPDATER_PUBLIC_KEY` before building; an unconfigured build cannot install updates.

### Trusted OS signing setup (one time)

The updater key above only protects in-app updates. macOS Gatekeeper and Windows
SmartScreen trust a download only when it carries a signature from Apple or a
Microsoft-trusted certificate authority. Without one, macOS reports the app as
damaged or unverified and Windows warns before running the installer. The Release
workflow signs automatically once a platform's values below are all present in the
public repository's **Settings → Secrets and variables → Actions**. A platform with
no values builds unsigned with a warning; a partly configured platform fails.
After setup, the workflow fails if a signature, notarisation ticket or timestamp is missing.

**macOS: Developer ID signing and notarisation** (Apple Developer Program, $99 a year).

1. Enrol at <https://developer.apple.com/programs/> as an individual.
2. In Xcode or on the Certificates page, create a **Developer ID Application**
   certificate. Export it with its private key from Keychain Access as a `.p12` with a password.
3. Secret `APPLE_CERTIFICATE`: `base64 -i certificate.p12 | pbcopy`.
   Secret `APPLE_CERTIFICATE_PASSWORD`: the export password.
   Variable `APPLE_SIGNING_IDENTITY`: the full name, such as
   `Developer ID Application: Matej Gajšek (TEAMID1234)` (`security find-identity -v -p codesigning`).
4. In App Store Connect → Users and Access → Integrations → App Store Connect API,
   create a **Team** key with the *Developer* role. Variable `APPLE_API_KEY`: the Key ID.
   Variable `APPLE_API_ISSUER`: the Issuer ID. Secret `APPLE_API_PRIVATE_KEY`: the
   contents of the downloaded `AuthKey_<id>.p8` (it can be downloaded only once).

Tauri signs with the hardened runtime, notarises and staples the ticket to
`Gall.app`, so the disk image, Homebrew and the self-update archive all carry a
notarised app. Without these values the bundle is ad-hoc signed (`signingIdentity: "-"`
in `tauri.conf.json`): macOS then offers *Open Anyway* instead of calling the app damaged.

**Windows: Azure Artifact Signing** (formerly Trusted Signing, about $10 a month,
available to individuals in the US, Canada, the EU and the UK). Alternatively,
[SignPath Foundation](https://signpath.org/) signs open-source projects for free
after an application, through its own GitHub action.

1. In the Azure portal create an **Artifact Signing account** (Basic plan), note
   its endpoint such as `https://weu.codesigning.azure.net`, and complete
   **Identity validation** for an individual.
2. Create a **Public Trust** certificate profile.
3. Create an app registration (Microsoft Entra ID → App registrations) with a client
   secret, and give it the *Artifact Signing Certificate Profile Signer* role on the account.
4. Variables `AZURE_SIGNING_ENDPOINT`, `AZURE_SIGNING_ACCOUNT`, `AZURE_SIGNING_PROFILE`.
   Secrets `AZURE_CLIENT_ID`, `AZURE_CLIENT_SECRET`, `AZURE_TENANT_ID`.

Tauri signs `gall.exe`, the NSIS installer and the MSI with timestamps, so the portable
and update zips reuse the signed executable. A new certificate builds SmartScreen
reputation over the first downloads, so a few users may still see the prompt for a short
time. Two routes skip SmartScreen entirely: winget and the Microsoft Store (see
[packaging/README.md](packaging/README.md#winget)), and the install script below.

**Install scripts.** `scripts/install.sh` (macOS) and `scripts/install.ps1` (Windows)
download with `curl` or PowerShell, which do not mark files as downloaded from the
internet, verify the file against `SHA256SUMS` and install it. Users who run them
see no Gatekeeper or SmartScreen prompt even for unsigned releases. They read
`main` of the public repository, so export changes to them only with a release.

### Publishing and checking an update

Use tags such as `v0.2.0` for stable releases and `v0.2.0-1` for prereleases.
For a named prerelease such as `v0.2.0-beta.1`, set a numeric Windows installer
version in `bundle.windows.wix.version` before preparing the candidate.
The workflow keeps the release as a draft. After the tag workflow succeeds, inspect
its assets, add meaningful release notes and publish it. Verify that
`latest.json` contains all required platform targets (`windows-x86_64`, `linux-x86_64`,
`darwin-aarch64`, `darwin-x86_64`, plus `windows-x86_64-bin`, `linux-x86_64-bin`,
`darwin-aarch64-app`, and `darwin-x86_64-app`), with signatures and download URLs
for the published version. Prereleases are not served through the application's stable
`releases/latest` endpoint.

Existing users on `<= 0.2.2` must install the first hybrid-updater release manually. Test
the next signed stable version from an older installed version: check both startup
notification and **Settings → Updates → Check for updates**, confirm automatic download
and restart (in place for writable installs, and user-space overlay for system-managed
installs), and verify the new version, path cards, **Revert** action, and preserved
settings after restart. Also check no update, unavailable network, failed download,
invalid signature, and active file or Git operation cases. Never publish test releases as
the latest stable release for ordinary users. Portable ZIPs and system packages (`.rpm`,
`.deb`, `.msi`, Scoop) update in-app, while Flatpak and Snap update through their store;
see [packaging](packaging/README.md).

Updater signatures are separate from Windows code signing and Apple signing or
notarization. Cross-platform installation still needs testing on each target OS.

Run `./scripts/selftest.sh --themed-select [binary]` after building the bundled debug
application to check Settings dropdowns in built-in, Gruvbox, Night Owl and file themes,
including light/dark modes, grouped choices, keyboard selection and a narrow window.
The focused runner captures the open dropdowns for visual inspection.

Run focused bug-report scenarios with `./scripts/selftest.sh --bug-report` after
building the bundled debug application. The runner intercepts GitHub opening and
checks compact report preparation, latest-error copying, optional saved-only
diagnostics, encoded-link budget feedback, Escape with Vim keys on/off, completed-draft
reset, non-overwriting ZIP export with finalized images and videos,
flattened screenshot redaction, native Gall capture, actual clip encoding/playback,
responsive review and previous-session recovery without publishing an issue.
Reports and screenshots use the temporary output directory printed by the runner.
On Windows, run `.\scripts\selftest-bug-report.ps1 -Binary .\target\debug\gall.exe`.
Add `-TextOnly` to check just text preparation, clipboard/GitHub handoff and
compact/detailed ZIP exports without repeating capture and recording scenarios.
This copies the bundled debug executable into an isolated temporary portable
installation, preserving your existing Gall session and data. A graphical desktop
and WebView2 are required. Open and inspect the captured PNG files; automated
layout assertions alone are not a visual review. Run both wide/narrow layouts and
dark/light themes when changing the reporter's design.

Run `.\scripts\selftest-preview-shortcuts.ps1 -Binary .\target\debug\gall.exe`
on Windows after building the bundled debug application to check PDF rendering,
selectable text, page/zoom keyboard controls, invalid-file recovery and `.lnk`
activation with Explorer and Vim keys. It creates disposable PDF and shortcut
fixtures in an isolated portable installation and prints the report/screenshot
directory. A graphical desktop and WebView2 are required.

Run `./scripts/selftest.sh --notifications [binary]` after building the bundled
debug application. It checks empty and successful Undo with Vim and Explorer
keys, invalid names, skipped transfers, recovery from a settings backup and
which failures reach the bug reporter. The runner uses disposable files and saves
screenshots to the reported output directory.

Run focused keyboard and tab scenarios with `./scripts/selftest.sh --keyboard` after
building the bundled debug application. This checks basic/Vim help, standard typing,
Commander-style shortcuts, pinning and tab middle-click through the real UI and backend.
It uses isolated disposable folders, exercises move/trash undo, and captures wide/narrow
help and pin/tab states. On Linux, screenshots are captured directly from Gall's WebKitGTK
webview (no KDE Spectacle required; override with `GALL_SELFTEST_CAPTURE=webview|spectacle|grim`),
and `./scripts/selftest.sh` automatically selects a private headless compositor when available
(`kwin_wayland`, `labwc`, `weston`, `sway`, or `Xvfb`) or falls back to the active desktop
(auto-floating test windows on Hyprland/Omarchy; override with `GALL_GUI_BACKEND=...` or
`GALL_SELFTEST_REAL=1`). It does not require the full runner's image/archive fixture tools.

Run `./scripts/selftest.sh --key-help` for help-only layout and notation scenarios:
all three profiles, dark/light themes, wide/narrow windows, filtered and empty searches,
and the next-key picker. This mode does not perform file operations.

Run `./scripts/selftest.sh --key-profiles` for welcome/settings profile selection,
persisted profile and custom-shortcut settings, Explorer function keys, Commander
preview/edit/copy/move/new-folder/trash with copy/move/trash undo, and Vim navigation
and pinning. Like `--keyboard`, it uses disposable data and works on both KDE and
non-KDE Linux desktops (including Hyprland/Omarchy). To verify a second process reloads the selection, launch the same isolated
binary/configuration with `GALL_SELFTEST=key-profiles-reload` after this scenario;
it expects the Commander profile and custom F9 pin shortcut left by the first process.

Run `.\scripts\selftest-mapped-drives.ps1 -Drive X: -Binary .\target\debug\gall.exe`
on Windows after building the bundled debug application to check an existing,
accessible mapped network drive in the current logon session. This uses an isolated
portable installation, checks discovery, sidebar navigation with Explorer and Vim
profiles, and refresh without duplicate rows, and captures screenshots. It does not
create or remove drive mappings or write to the share. A graphical desktop and
WebView2 are required. Inspect the PNG files in the printed artifact directory.
Also check an assigned mapping while its server is unavailable: drive refresh
should still show the letter without waiting for capacity or volume information.
