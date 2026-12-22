#!/usr/bin/env bash
# Build the Linux x86_64 daemon tarball attached to a GitHub release.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT="${1:-$ROOT/build/herdr-mobile-daemon-linux-x86_64.tar.gz}"
mkdir -p "$(dirname "$OUT")"
# The release the binary reports to the in-app update check.
RELEASE="${HERDR_MOBILE_RELEASE:-$(git -C "$ROOT" describe --tags --exact-match 2>/dev/null || git -C "$ROOT" describe --tags --abbrev=0)}"
"$ROOT/tools/build-libghostty.sh" x86_64-linux-gnu
( cd "$ROOT/daemon" && HERDR_MOBILE_RELEASE="$RELEASE" cargo build --release --offline )
echo "daemon release: $RELEASE"
tar --owner=0 --group=0 --numeric-owner -C "$ROOT/daemon/target/release" -czf "$OUT" herdr-mobile-daemon
sha256sum "$OUT"
