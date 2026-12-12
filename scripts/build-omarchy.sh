#!/usr/bin/env bash
# Builds Gall from this checkout (bundled UI, release profile) and installs it for the
# current user, so the latest code runs on this Omarchy/Linux system.
#   ./scripts/build-omarchy.sh                 build, then install to ~/.local/bin/gall
#   ./scripts/build-omarchy.sh --no-install    build only (target/release/gall)
#   ./scripts/build-omarchy.sh --dest <file>   install somewhere else
#   ./scripts/build-omarchy.sh --no-quickshare skip the bundled Android Quick Share service
# The binary is replaced atomically, so a running Gall keeps working until restarted. Installing
# also points ~/.local/share/applications/gall.desktop at the new binary, replacing an entry
# that an AppImage or an earlier install left there.
# Gall embeds the Quick Share service (scripts/build-quickshare.sh, needs protoc, pkg-config and
# the D-Bus headers). It is built once into target/quickshare-linux and reused; set
# GALL_QUICKSHARE_BIN to use another build.
set -euo pipefail
REPO="$(cd "$(dirname "$0")/.." && pwd)"
cd "$REPO"
DEST="${HOME}/.local/bin/gall"
INSTALL=1
QUICKSHARE=1
while [ $# -gt 0 ]; do
  case "$1" in
    --no-install) INSTALL=0 ;;
    --no-quickshare) QUICKSHARE=0 ;;
    --dest) shift; DEST="${1:?--dest needs a file path}" ;;
    -h|--help) sed -n '2,13p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown option: $1 (try --help)" >&2; exit 2 ;;
  esac
  shift
done

for t in node npm cargo; do
  command -v "$t" >/dev/null || { echo "missing: $t" >&2; exit 2; }
done
[ -d ui/node_modules ] || npm --prefix ui install

if [ "$QUICKSHARE" = 1 ] && [ -z "${GALL_QUICKSHARE_BIN:-}" ]; then
  service="$REPO/target/quickshare-linux/gall-quickshare"
  # Rebuild when the service sources or patches are newer than the last build.
  if [ ! -x "$service" ] || [ -n "$(find packaging/kuickshare scripts/build-quickshare.sh -newer "$service" -type f -print -quit)" ]; then
    if ! command -v protoc >/dev/null; then
      echo "Quick Share needs protoc (for example: sudo apt install protobuf-compiler), or pass --no-quickshare." >&2
      exit 1
    fi
    ./scripts/build-quickshare.sh "$REPO/target/quickshare-linux"
  fi
  export GALL_QUICKSHARE_BIN="$service"
fi

echo "Building the UI…"
npm --prefix ui run build
echo "Building Gall (release)…"
# custom-protocol embeds ui/dist; without it the binary would load the Vite dev server.
cargo build -p gall --release --features tauri/custom-protocol

BIN="target/release/gall"
[ -x "$BIN" ] || { echo "$BIN not found after the build" >&2; exit 1; }
VERSION="$(grep -m1 '^version = ' Cargo.toml | cut -d'"' -f2)"
echo "Built Gall $VERSION ($(git rev-parse --short HEAD 2>/dev/null || echo unknown)): $REPO/$BIN"

if [ "$INSTALL" = 1 ]; then
  mkdir -p "$(dirname "$DEST")"
  install -m755 "$BIN" "$DEST.new"
  mv -f "$DEST.new" "$DEST"
  echo "Installed to $DEST"

  # Point the launcher entry at this build. An AppImage or an earlier install may have written
  # ~/.local/share/applications/gall.desktop with its own Exec path; that entry shadows the
  # packaged one, so the launcher and the default file manager would keep opening the old copy.
  apps="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
  entry="$apps/gall.desktop"
  if [ -f "$entry" ]; then
    old_exec="$(sed -n 's/^Exec=\([^ ]*\).*/\1/p' "$entry" | head -n1)"
    if [ -n "$old_exec" ] && [ "$old_exec" != "$DEST" ]; then
      echo "Launcher entry $entry pointed at $old_exec; it now starts $DEST."
    fi
  fi
  mkdir -p "$apps"
  # Absolute Exec paths, because the launcher's PATH may not include ~/.local/bin; TryExec goes
  # after the main Exec line, inside the [Desktop Entry] group.
  awk -v dest="$DEST" '
    /^Exec=gall( |$)/ { sub(/^Exec=gall/, "Exec=" dest); print; if (!done) { print "TryExec=" dest; done = 1 }; next }
    { print }
  ' packaging/linux/gall.desktop >"$entry.new"
  mv -f "$entry.new" "$entry"
  command -v update-desktop-database >/dev/null && update-desktop-database "$apps" 2>/dev/null || true

  # Warn when another gall earlier in PATH would still win in a terminal.
  first="$(command -v gall || true)"
  if [ -n "$first" ] && [ "$(readlink -f "$first")" != "$(readlink -f "$DEST")" ]; then
    echo "Warning: 'gall' in PATH resolves to $first, not $DEST." >&2
  fi

  if pgrep -x gall >/dev/null; then
    echo "Gall is running: close it and start it again to use the new build."
  fi
fi
