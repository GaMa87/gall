#!/bin/sh
# Installs or updates Gall on macOS from GitHub Releases:
#   curl -fsSL https://raw.githubusercontent.com/GaMa87/gall/main/scripts/install.sh | sh
# The disk image is checked against the release's SHA256SUMS before anything is
# copied. Set GALL_VERSION=0.4.0 to install a specific version, and
# GALL_INSTALL_DIR to choose the folder (default /Applications, else ~/Applications).
set -eu

repo="GaMa87/gall"
fail() { printf 'gall-install: %s\n' "$1" >&2; exit 1; }

[ "$(uname -s)" = Darwin ] || fail "this script is for macOS. Linux packages: https://github.com/$repo#install"

case "$(uname -m)" in
  arm64) arch=aarch64 ;;
  x86_64)
    # A shell under Rosetta reports x86_64 on Apple silicon; prefer the native build.
    if [ "$(sysctl -in hw.optional.arm64 2>/dev/null)" = 1 ]; then arch=aarch64; else arch=x64; fi ;;
  *) fail "unsupported processor: $(uname -m)" ;;
esac

version="${GALL_VERSION:-}"
if [ -z "$version" ]; then
  latest=$(curl -fsSLI -o /dev/null -w '%{url_effective}' "https://github.com/$repo/releases/latest") ||
    fail "could not reach GitHub"
  version="${latest##*/tag/}"
fi
version="${version#v}"
case "$version" in
  ''|*/*|*' '*) fail "could not determine the latest version" ;;
esac

base="https://github.com/$repo/releases/download/v$version"
dmg="Gall_${version}_${arch}.dmg"
tmp=$(mktemp -d)
mnt="$tmp/mount"
cleanup() {
  hdiutil detach -quiet "$mnt" 2>/dev/null || true
  rm -rf "$tmp"
}
trap cleanup EXIT INT TERM

printf 'Downloading Gall %s for %s...\n' "$version" "$arch"
curl -fL --progress-bar -o "$tmp/$dmg" "$base/$dmg" || fail "download failed: $base/$dmg"
curl -fsSL -o "$tmp/SHA256SUMS" "$base/SHA256SUMS" || fail "could not download SHA256SUMS"

expected=$(awk -v f="$dmg" '$2 == f { print $1 }' "$tmp/SHA256SUMS")
actual=$(shasum -a 256 "$tmp/$dmg" | awk '{ print $1 }')
[ -n "$expected" ] || fail "$dmg is not listed in SHA256SUMS"
[ "$expected" = "$actual" ] || fail "checksum mismatch for $dmg; nothing was installed"

dest="${GALL_INSTALL_DIR:-}"
if [ -z "$dest" ]; then
  if [ -w /Applications ]; then dest=/Applications; else dest="$HOME/Applications"; fi
fi
mkdir -p "$dest"

mkdir -p "$mnt"
# The disk image shows Gall's MIT licence before mounting; answer it so the
# install runs unattended. Read it at https://github.com/$repo/blob/main/LICENSE.
yes | hdiutil attach -nobrowse -readonly -mountpoint "$mnt" "$tmp/$dmg" >/dev/null 2>&1 ||
  fail "could not open $dmg"
[ -d "$mnt/Gall.app" ] || fail "Gall.app is missing from $dmg"

if pgrep -xq gall 2>/dev/null; then
  printf 'Gall is running; the new version is used after you quit and reopen it.\n'
fi
rm -rf "$dest/Gall.app.new"
ditto "$mnt/Gall.app" "$dest/Gall.app.new"
rm -rf "$dest/Gall.app"
mv "$dest/Gall.app.new" "$dest/Gall.app"

printf 'Installed Gall %s in %s. Open it from Launchpad or run: open "%s/Gall.app"\n' \
  "$version" "$dest" "$dest"
