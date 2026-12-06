#!/usr/bin/env bash
# Build the independent GPL Quick Share service for macOS or Linux (gall-quickshare).
# It is the same program as the Windows service (scripts/build-quickshare.ps1): KuickShare's
# rqs_lib protocol library with Gall's portability patches and a small stdin/stdout front end.
# Needs the Rust toolchain, protoc and git; on Linux also a C compiler, pkg-config and the
# D-Bus development headers (libdbus-1-dev or dbus-devel) for Bluetooth discovery.
# Usage: scripts/build-quickshare.sh [output-directory] [corresponding-source.tar.gz]
# Set CARGO_BUILD_TARGET (for example x86_64-apple-darwin) to build for another target.
# On macOS, set GALL_QUICKSHARE_SIGN_IDENTITY to sign with a Developer ID instead of ad hoc.
set -euo pipefail

case "$(uname -s)" in
  Darwin) platform=macos ;;
  Linux) platform=linux ;;
  *)
    echo "scripts/build-quickshare.sh builds the macOS and Linux service; use scripts/build-quickshare.ps1 on Windows." >&2
    exit 2
    ;;
esac

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
revision=7a0cfc4b206e242144a901b8d6f2c17177544b44 # KuickShare v2.0.0
sha256=869e186c0017e80a036d19fe8987bc5ae1a33bdf3d1e77167207c56bfd766246
default_output="$root/target/quickshare-$platform"
output=$(mkdir -p -- "${1:-"$default_output"}" && cd -- "${1:-"$default_output"}" && pwd)
source_archive=${2:-}
work=$(mktemp -d "$output/.build.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
source="$work/source"

curl --fail --location --retry 2 --silent --show-error \
  "https://codeload.github.com/the-beper/KuickShare/tar.gz/$revision" \
  --output "$work/upstream.tar.gz"
# Compare the digest text: macOS's own sha256sum lacks GNU's --status, so --check differs.
if command -v sha256sum >/dev/null; then
  actual=$(sha256sum "$work/upstream.tar.gz")
else
  actual=$(shasum -a 256 "$work/upstream.tar.gz")
fi
if [ "${actual%% *}" != "$sha256" ]; then
  echo "The downloaded KuickShare source does not match the expected SHA-256." >&2
  exit 1
fi
mkdir "$source"
tar -xzf "$work/upstream.tar.gz" -C "$source" --strip-components=1
# The default output lies inside Gall's checkout, where git apply would find Gall's repository
# and skip every file with only a "Skipped patch" note and exit status 0. The ceiling stops the
# repository search at the build folder, and --directory=. keeps the paths relative to it.
for patch in gall-windows gall-macos gall-hotspot-client gall-receive-screen gall-macos-sync gall-performance; do
  GIT_CEILING_DIRECTORIES="$work" git -C "$source" apply --unsafe-paths --directory=. \
    "$root/packaging/kuickshare/$patch.patch"
done
cp -- "$root/packaging/kuickshare/rqs_lib-windows/safety_windows.rs" "$source/third_party/rqs_lib/src/"
service="$source/gall-service"
cp -R -- "$root/packaging/kuickshare/service" "$service"
cp -- "$source/Cargo.lock" "$service/"

export CARGO_PROFILE_RELEASE_STRIP=symbols
cargo build --manifest-path "$service/Cargo.toml" --target-dir "$output/target" --release
built="$output/target/${CARGO_BUILD_TARGET:+$CARGO_BUILD_TARGET/}release/gall-quickshare"
install -m 755 "$built" "$work/gall-quickshare"
if [ "$platform" = macos ]; then
  # Apple silicon runs only signed code; stripping can leave the linker's signature stale.
  codesign --force --sign "${GALL_QUICKSHARE_SIGN_IDENTITY:--}" --options runtime "$work/gall-quickshare"
fi

{
  printf 'gall-quickshare, bundled by Gall as an independent program (GPL-3.0).\n'
  printf "It is built from KuickShare v2.0.0 (rqs_lib) with Gall's portability patches.\n"
  printf 'Corresponding source is published with Gall releases.\n'
  printf 'https://github.com/GaMa87/gall/releases\n'
  while IFS= read -r notice; do
    case "$notice" in ''|\#*) continue ;; esac
    printf '\n--- %s ---\n' "$notice"
    cat -- "$source/$notice"
    printf '\n'
  done < "$source/build/license-files.txt"
} > "$work/quickshare-licenses.txt"

if [[ -n "$source_archive" ]]; then
  cat > "$service/REBUILD-GALL-COMPANION.md" <<'INSTRUCTIONS'
This is the corresponding source of Gall's bundled Quick Share service.
It is KuickShare 2.0.0 (rqs_lib) with Gall's portability patches applied, plus gall-service/.
Use the Rust toolchain and protoc (on Linux also a C compiler, pkg-config and the D-Bus
development headers), then: cargo build --release --manifest-path gall-service/Cargo.toml
The service is distributed separately under its own GPL terms. See LICENSE and THIRD_PARTY.md.
INSTRUCTIONS
  mkdir -p -- "$(dirname -- "$source_archive")"
  tar -czf "$work/source.tar.gz" -C "$work" source
  mv -f -- "$work/source.tar.gz" "$source_archive"
fi

mv -f -- "$work/quickshare-licenses.txt" "$output/quickshare-licenses.txt"
mv -f -- "$work/gall-quickshare" "$output/gall-quickshare"
echo "Built $output/gall-quickshare"
