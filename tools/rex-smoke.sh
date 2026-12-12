#!/usr/bin/env bash
# Rex backend smoke: a private Rex server (temporary HOME/XDG, --restore=false)
# and a Rex-only daemon on its own port, checked over the wire by
# tools/rex-smoke.py. Never touches rex.service, its socket, or Herdr.
#
#   tools/rex-smoke.sh            # builds the daemon, runs the checks
#   SKIP_BUILD=1 tools/rex-smoke.sh
#   PORT=8798 tools/rex-smoke.sh
#
# Needs: rex, python3 >= 3.14 (compression.zstd) or the zstandard module,
# python3-websockets, Pillow.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PORT="${PORT:-8798}"
DAEMON="$ROOT/daemon/target/release/herdr-mobile-daemon"

command -v rex >/dev/null 2>&1 || { echo "rex-smoke: rex is not installed" >&2; exit 2; }
if [[ -z "${SKIP_BUILD:-}" ]]; then
  (cd "$ROOT/daemon" && cargo build --release --offline)
fi
[[ -x "$DAEMON" ]] || { echo "rex-smoke: build the daemon first" >&2; exit 2; }
if ss -ltn 2>/dev/null | grep -q "127.0.0.1:$PORT "; then
  echo "rex-smoke: port $PORT is taken; set PORT" >&2
  exit 2
fi

# Short path: Unix socket paths are limited to ~108 bytes.
TMP="$(mktemp -d /tmp/hm-rex.XXXXXX)"
REX_ENV=(
  "HOME=$TMP/home"
  "XDG_CONFIG_HOME=$TMP/config"
  "XDG_DATA_HOME=$TMP/data"
  "XDG_STATE_HOME=$TMP/state"
  "XDG_CACHE_HOME=$TMP/cache"
  "XDG_RUNTIME_DIR=$TMP/run"
  "REX_RUNTIME_DIR=$TMP/r"
)
mkdir -p "$TMP"/{home,config,data,state,cache,run,r}
chmod 700 "$TMP/run" "$TMP/r"
REX_PID=""
DAEMON_PID=""

cleanup() {
  [[ -n "$DAEMON_PID" ]] && kill "$DAEMON_PID" 2>/dev/null || true
  env "${REX_ENV[@]}" rex server stop >/dev/null 2>&1 || true
  [[ -n "$REX_PID" ]] && kill "$REX_PID" 2>/dev/null || true
  wait 2>/dev/null || true
  rm -rf "$TMP"
}
trap cleanup EXIT

env "${REX_ENV[@]}" rex server run --restore=false >"$TMP/rex.log" 2>&1 &
REX_PID=$!
SOCK=""
for _ in $(seq 1 100); do
  for candidate in "$TMP/r/server.sock" "$TMP/run/rex/server.sock"; do
    [[ -S "$candidate" ]] && SOCK="$candidate"
  done
  [[ -n "$SOCK" ]] && break
  sleep 0.1
done
[[ -n "$SOCK" ]] || { echo "rex-smoke: private Rex server did not start"; cat "$TMP/rex.log"; exit 1; }
case "$SOCK" in
  "$TMP"/*) ;;
  *) echo "rex-smoke: refusing a socket outside $TMP: $SOCK" >&2; exit 1 ;;
esac

env "${REX_ENV[@]}" rex new smoke --shell=none --env "PS1=$ " -- /bin/bash --norc --noprofile >/dev/null

"$DAEMON" --bind "127.0.0.1:$PORT" --backend rex \
  --herdr-socket /nonexistent/herdr.sock --core-socket /nonexistent/core.sock \
  --rex-socket "$SOCK" >"$TMP/daemon.log" 2>&1 &
DAEMON_PID=$!
for _ in $(seq 1 50); do
  curl -fs "http://127.0.0.1:$PORT/v1/health" -H 'X-Herdr-Backend: rex' >/dev/null 2>&1 && break
  sleep 0.1
done

if python3 "$ROOT/tools/rex-smoke.py" --port "$PORT"; then
  echo "rex-smoke: OK"
else
  status=$?
  echo "rex-smoke: FAILED; daemon log tail:"
  tail -20 "$TMP/daemon.log" | sed 's/\x1b\[[0-9;]*m//g'
  exit "$status"
fi
