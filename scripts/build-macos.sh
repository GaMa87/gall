#!/usr/bin/env bash
# Build Gall.app from the current checkout for this Mac (release, ad-hoc signed).
#
# Usage:
#   ./scripts/build-macos.sh            # build Gall.app
#   ./scripts/build-macos.sh --dmg      # also build the .dmg
#   ./scripts/build-macos.sh --install  # build, then copy Gall.app to /Applications
#   ./scripts/build-macos.sh --no-quickshare  # skip the bundled Android Quick Share service
#
# Gall.app embeds the Quick Share service (scripts/build-quickshare.sh, needs protoc:
# brew install protobuf). It is built once into target/quickshare-macos and reused;
# set GALL_QUICKSHARE_BIN to use another build.
set -euo pipefail

if [ "$(uname -s)" != "Darwin" ]; then
  echo "scripts/build-macos.sh is for macOS (Darwin)." >&2
  exit 2
fi

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$REPO_ROOT"

BUNDLES="app"
INSTALL=0
QUICKSHARE=1
for arg in "$@"; do
  case "$arg" in
    --dmg) BUNDLES="app,dmg" ;;
    --install) INSTALL=1 ;;
    --no-quickshare) QUICKSHARE=0 ;;
    -h|--help) sed -n '2,12p' "$0"; exit 0 ;;
    *) echo "Unknown option: $arg" >&2; exit 2 ;;
  esac
done

if [ "$QUICKSHARE" = 1 ] && [ -z "${GALL_QUICKSHARE_BIN:-}" ]; then
  service="$REPO_ROOT/target/quickshare-macos/gall-quickshare"
  # Rebuild when the service sources or patches are newer than the last build.
  if [ ! -x "$service" ] || [ -n "$(find packaging/kuickshare scripts/build-quickshare.sh -newer "$service" -type f -print -quit)" ]; then
    if ! command -v protoc >/dev/null; then
      echo "Quick Share needs protoc: brew install protobuf (or pass --no-quickshare)." >&2
      exit 1
    fi
    ./scripts/build-quickshare.sh "$REPO_ROOT/target/quickshare-macos"
  fi
  export GALL_QUICKSHARE_BIN="$service"
fi

# Install JS dependencies when they are missing or older than the lockfile.
need_ci() { [ ! -d "$1/node_modules" ] || [ "$1/package-lock.json" -nt "$1/node_modules" ]; }
if need_ci .; then npm ci; fi
if need_ci ui; then npm --prefix ui ci; fi

# tauri build runs beforeBuildCommand (npm --prefix ui run build) first.
npx tauri build --bundles "$BUNDLES"

APP="$REPO_ROOT/target/release/bundle/macos/Gall.app"
echo
echo "Built: $APP"
[ "$BUNDLES" = "app,dmg" ] && ls "$REPO_ROOT"/target/release/bundle/dmg/*.dmg

if [ "$INSTALL" = 1 ]; then
  if pgrep -xq gall; then
    echo "Gall is running; quit it before installing." >&2
    exit 1
  fi
  rm -rf /Applications/Gall.app
  cp -R "$APP" /Applications/
  echo "Installed: /Applications/Gall.app"
fi
