#!/usr/bin/env bash
# Build the vendored libghostty-vt static libraries from the official
# release tarball. The prebuilt .a files are not tracked in git; run this
# once after cloning (and after a version bump) before building the app
# or the daemon.
#
#   tools/build-libghostty.sh [--force]
#
# Downloads libghostty-vt and its deps tarball from
# release.files.ghostty.org, verifies SHA256SUMS (and minisign when
# available), and builds all six targets with Zig 0.17.1, offline,
# each in a fresh ZIG_GLOBAL_CACHE_DIR. Zig is fetched from ziglang.org
# (checksum from the official index.json) when no matching zig is on PATH.
# Already-built libraries for the pinned version are left alone unless
# --force is given.
set -euo pipefail

VERSION="1.1.0"
ZIG_VERSION="0.17.1"
MINISIGN_PUBKEY="RWQlAjJC23149WL2sEpT/l0QKy7hMIFhYdQOFy0Z7z7PbneUgvlsnYcV"
BASE_URL="https://release.files.ghostty.org/libghostty-vt/${VERSION}"

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CACHE="${XDG_CACHE_HOME:-$HOME/.cache}/herdr-mobile/libghostty-vt-${VERSION}"
FORCE=0
[[ "${1:-}" == "--force" ]] && FORCE=1

# destination path (relative to repo root) : zig target
TARGETS=(
  "terminal-ghostty/vendor/arm64-v8a/libghostty-vt.a:aarch64-linux-android"
  "terminal-ghostty/vendor/armeabi-v7a/libghostty-vt.a:arm-linux-androideabi"
  "terminal-ghostty/vendor/x86/libghostty-vt.a:x86-linux-android"
  "terminal-ghostty/vendor/x86_64/libghostty-vt.a:x86_64-linux-android"
  "daemon/vendor/libghostty-vt/aarch64-unknown-linux-gnu/libghostty-vt.a:aarch64-linux-gnu"
  "daemon/vendor/libghostty-vt/x86_64-unknown-linux-gnu/libghostty-vt.a:x86_64-linux-gnu"
)
STAMP="${ROOT}/.libghostty-vt-${VERSION}.stamp"

if [[ $FORCE -eq 0 && -f "$STAMP" ]]; then
  missing=0
  for entry in "${TARGETS[@]}"; do
    [[ -f "${ROOT}/${entry%%:*}" ]] || missing=1
  done
  if [[ $missing -eq 0 ]]; then
    echo "libghostty-vt ${VERSION} already built (use --force to rebuild)"
    exit 0
  fi
fi

mkdir -p "$CACHE"
cd "$CACHE"

fetch() { # url file
  if [[ ! -f "$2" ]]; then
    echo "== downloading $2"
    curl -fsSL -o "$2.tmp" "$1"
    mv "$2.tmp" "$2"
  fi
}

fetch "${BASE_URL}/libghostty-vt-${VERSION}.tar.gz" "libghostty-vt-${VERSION}.tar.gz"
fetch "${BASE_URL}/libghostty-vt-${VERSION}-deps.tar.gz" "libghostty-vt-${VERSION}-deps.tar.gz"
curl -fsSL -o SHA256SUMS "${BASE_URL}/SHA256SUMS"
grep -E "libghostty-vt-${VERSION}(-deps)?\.tar\.gz$" SHA256SUMS | sha256sum -c -

if command -v minisign >/dev/null; then
  for f in "libghostty-vt-${VERSION}.tar.gz" "libghostty-vt-${VERSION}-deps.tar.gz"; do
    fetch "${BASE_URL}/${f}.minisig" "${f}.minisig"
    minisign -Vm "$f" -P "$MINISIGN_PUBKEY" >/dev/null
    echo "minisign OK: $f"
  done
else
  echo "note: minisign not found, SHA256SUMS verification only"
fi

# Zig: use a matching zig from PATH, else fetch the official tarball.
ZIG=""
if command -v zig >/dev/null && [[ "$(zig version)" == "$ZIG_VERSION" ]]; then
  ZIG="$(command -v zig)"
else
  case "$(uname -m)" in
    x86_64)  ZIG_ARCH="x86_64" ;;
    aarch64) ZIG_ARCH="aarch64" ;;
    *) echo "unsupported host arch $(uname -m); install Zig ${ZIG_VERSION} manually" >&2; exit 1 ;;
  esac
  ZIG_DIR="zig-${ZIG_ARCH}-linux-${ZIG_VERSION}"
  if [[ ! -x "${CACHE}/${ZIG_DIR}/zig" ]]; then
    curl -fsSL -o zig-index.json https://ziglang.org/download/index.json
    read -r ZIG_URL ZIG_SHA < <(python3 - "$ZIG_VERSION" "${ZIG_ARCH}-linux" <<'PY'
import json, sys
d = json.load(open("zig-index.json"))[sys.argv[1]][sys.argv[2]]
print(d["tarball"], d["shasum"])
PY
)
    fetch "$ZIG_URL" "${ZIG_DIR}.tar.xz"
    echo "${ZIG_SHA}  ${ZIG_DIR}.tar.xz" | sha256sum -c -
    tar xf "${ZIG_DIR}.tar.xz"
  fi
  ZIG="${CACHE}/${ZIG_DIR}/zig"
fi
echo "== using $("$ZIG" version) ($ZIG)"

[[ -d "libghostty-vt-${VERSION}" ]] || tar xzf "libghostty-vt-${VERSION}.tar.gz"
[[ -d "libghostty-vt-${VERSION}-deps" ]] || tar xzf "libghostty-vt-${VERSION}-deps.tar.gz"

for entry in "${TARGETS[@]}"; do
  dest="${ROOT}/${entry%%:*}"
  target="${entry##*:}"
  out="${CACHE}/out-${target}"
  echo "== building libghostty-vt ${VERSION} for ${target}"
  rm -rf "$out" "${CACHE}/zig-cache-${target}"
  (
    cd "libghostty-vt-${VERSION}"
    ZIG_GLOBAL_CACHE_DIR="${CACHE}/zig-cache-${target}" \
      "$ZIG" build --system "../libghostty-vt-${VERSION}-deps" \
        -Doptimize=ReleaseFast -Dtarget="$target" -Dcpu=baseline \
        --prefix "$out"
  )
  built="$(find "$out" -name 'libghostty-vt.a' | head -1)"
  [[ -n "$built" ]] || { echo "no libghostty-vt.a produced for ${target}" >&2; exit 1; }
  mkdir -p "$(dirname "$dest")"
  cp "$built" "$dest"
  echo "   -> ${entry%%:*} ($(stat -c%s "$dest") bytes)"
done

touch "$STAMP"
echo "libghostty-vt ${VERSION} built for all targets"
