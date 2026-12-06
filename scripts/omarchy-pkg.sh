#!/usr/bin/env bash
# Prepares and checks the `gall` package for omacom/omarchy-pkgs.
#
#   scripts/omarchy-pkg.sh candidate          before tagging: build the recipe from the committed HEAD
#   scripts/omarchy-pkg.sh release <version>  after publishing: pin packaging/arch/gall to the public
#                                             release, then build exactly what a pull request would hold
#
# It builds x86_64, runs the package repository's recipe checks and self-tests, and installs the
# package in a throwaway container. It never starts the Gall window and never pushes anything.
# Needs: Arch Linux (makepkg), Docker or Podman, git, curl, jq, python3.
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
recipe=$root/packaging/arch/gall
mode=${1:-}
case $mode in
  candidate) [[ $# -eq 1 ]] ;;
  release) [[ $# -eq 2 && $2 =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] ;;
  *) false ;;
esac || { echo "usage: $0 candidate | release <version>" >&2; exit 2; }
engine=$(command -v docker || command -v podman) || { echo "Docker or Podman is required" >&2; exit 1; }

step() { printf '\n==> %s\n' "$*"; }

# The commit in the checkout is what a pull request would carry: it needs the maintainer's identity.
author_name=$(git -C "$root" config user.name) && author_email=$(git -C "$root" config user.email) ||
  { echo "set git user.name and user.email first" >&2; exit 1; }

mkdir -p "$root/target/omarchy-pkg"
work=$(mktemp -d "$root/target/omarchy-pkg/$mode.XXXXXX")

# Container builds leave files of other users behind, which would make `cargo clean` fail.
restore_ownership() {
  [[ -n $(find "$work" ! -user "$(id -u)" -print -quit 2>/dev/null) ]] || return 0
  "$engine" run --rm -v "$work:/w" ghcr.io/archlinux/archlinux:base-devel \
    chown -R -h "$(id -u):$(id -g)" /w ||
    echo "some files under $work belong to another user" >&2
}
trap restore_ownership EXIT

if [[ $mode == release ]]; then
  version=$2
  step "Pinning the recipe to the public v$version tarball"
  tarball=$work/gall-$version.tar.gz
  curl -fsSL -o "$tarball" "https://github.com/GaMa87/gall/archive/refs/tags/v$version.tar.gz"
else
  version=$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version *= *"\(.*\)"/\1/p' "$root/Cargo.toml")
  [[ -n $version ]] || { echo "no workspace version in Cargo.toml" >&2; exit 1; }
  step "Packing the committed HEAD as gall $version"
  tarball=$work/gall-$version.tar.gz
  git -C "$root" archive --format=tar.gz --prefix="gall-$version/" -o "$tarball" HEAD
fi
sum=$(sha256sum "$tarball" | cut -d' ' -f1)

pin() { # <PKGBUILD>
  if ! grep -qx "pkgver=$version" "$1"; then
    sed -i -e "s/^pkgver=.*/pkgver=$version/" -e 's/^pkgrel=.*/pkgrel=1/' "$1"
  fi
  sed -i "s/^sha256sums=.*/sha256sums=('$sum')/" "$1"
}

if [[ $mode == release ]]; then
  pin "$recipe/PKGBUILD"
  (cd "$recipe" && makepkg --printsrcinfo > .SRCINFO)
fi

step "Cloning omacom/omarchy-pkgs"
pkgs=$work/omarchy-pkgs
git clone -q --depth 1 https://github.com/omacom/omarchy-pkgs "$pkgs"
cd "$pkgs"
git switch -qc gall
if [[ -d pkgbuilds/gall ]]; then
  title="gall: update to $version"
  step "Recipe differences from their master (their bot carries only the version and checksums)"
  diff -u <(grep -Ev '^(pkgver|pkgrel|sha256sums)=' pkgbuilds/gall/PKGBUILD) \
    <(grep -Ev '^(pkgver|pkgrel|sha256sums)=' "$recipe/PKGBUILD") && echo "none" || true
else
  title="gall: add $version"
fi
mkdir -p pkgbuilds/gall/.omarchy
cp "$recipe/PKGBUILD" pkgbuilds/gall/PKGBUILD
cp "$root/packaging/omarchy-pkgs/package.json" pkgbuilds/gall/.omarchy/package.json
[[ $mode == candidate ]] && pin pkgbuilds/gall/PKGBUILD

step "Recipe checks"
bin/release-owners gall
git add pkgbuilds/gall release/owners.json
if git diff --cached --quiet; then
  echo "their master already holds this recipe"
else
  git -c user.name="$author_name" -c user.email="$author_email" commit -qm "$title"
fi
bin/release-owners --check --base origin/master
if [[ $mode == release ]]; then
  watch=$(python3 helpers/upstream-watch.py check pkgbuilds/gall)
  echo "$watch"
  [[ $(jq -r .reason <<< "$watch") == "already current" ]] ||
    { echo "v$version is not the latest public release" >&2; exit 1; }
fi

step "namcap on the recipe (their 'recipes' job)"
"$engine" run --rm -v "$pkgs:/w:ro" -w /w ghcr.io/archlinux/archlinux:base-devel bash -c '
  set -euo pipefail
  pacman -Sy --noconfirm namcap >/dev/null
  out=$(namcap -i pkgbuilds/gall/PKGBUILD 2>&1)
  echo "${out:-no findings}"
  ! grep -q " E: " <<< "$out"'

step "Repository self-tests (their 'self-tests' job)"
base=origin/master
"$engine" run --rm -e BASE="$base" -v "$pkgs:/workspace:ro" -w /workspace \
  ghcr.io/archlinux/archlinux:base-devel bash -c '
  set -euo pipefail
  pacman -Syu --noconfirm git jq python python-yaml libarchive neovim tmux rclone sbsigntools >/dev/null
  python tests/run-self-tests.py' > "$work/self-tests.log" 2>&1 ||
  { tail -n 40 "$work/self-tests.log"; echo "self-tests failed: $work/self-tests.log" >&2; exit 1; }
tail -n 5 "$work/self-tests.log"

step "Building x86_64"
# The local tarball stands in for the download until the tag is public.
[[ $mode == candidate ]] && cp "$tarball" pkgbuilds/gall/
# An empty URL builds the version even when their channel already has it.
OMARCHY_PUBLISHED_REPO_URL='' bin/build --package gall > "$work/build.log" 2>&1 ||
  { tail -n 40 "$work/build.log"; echo "build failed: $work/build.log" >&2; exit 1; }
grep 'test result:' "$work/build.log" | tail -n 1
out=$pkgs/build-output/edge/x86_64
[[ $mode == candidate ]] && rm "pkgbuilds/gall/gall-$version.tar.gz"

step "Installing the package in a clean Arch container"
"$engine" run --rm -e VERSION="$version" -e MODE="$mode" -v "$out:/p:ro" ghcr.io/archlinux/archlinux:base-devel bash -c '
  set -euo pipefail
  pacman -Syu --noconfirm desktop-file-utils >/dev/null
  pacman -U --noconfirm /p/gall-"$VERSION"-*-x86_64.pkg.tar.zst >/dev/null
  pacman -Q gall
  for bin in /usr/bin/gall /usr/bin/xdg-desktop-portal-gall; do
    missing=$(ldd -r "$bin" 2>&1 | grep -E "not found|undefined symbol" || true)
    [[ -z $missing ]] || { echo "$missing"; exit 1; }
  done
  echo "libraries and symbols: ok"
  desktop-file-validate /usr/share/applications/gall.desktop
  echo "desktop file: ok"
  # The 0.3.2 release opens a window for --version; later sources print it and exit.
  if [[ $MODE == candidate || $VERSION != 0.3.2 ]]; then
    got=$(timeout 20 gall --version)
    echo "$got"
    [[ $got == "gall $VERSION" ]]
  fi
  pacman -R --noconfirm gall >/dev/null
  echo "removal: ok"'

step "All checks passed"
echo "Package repository checkout (branch gall): $pkgs"
echo "Nothing was pushed."
[[ $mode == release ]] && git -C "$root" status --short -- packaging/arch/gall
exit 0
