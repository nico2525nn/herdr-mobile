#!/usr/bin/env bash
# End-to-end smoke for the behaviours that unit tests cannot reach: a real
# TerminalView, a real daemon, a real swipe.
#
# Every check here is one I previously ran by hand with adb + screenshots.
# It creates its own workspace, but that workspace is still created inside the
# daemon it is pointed at. Use tools/ci.sh, which owns a private Herdr session
# and daemon; there is deliberately no live-session default here.
#
#   tools/ci.sh                                   # isolated daemon + smoke
#   BASE_URL=http://127.0.0.1:8799 tools/smoke.sh # a private daemon you own
#   ALLOW_LIVE_DAEMON=1 tools/smoke.sh            # deliberate override (live!)
#
# Requires: adb on PATH, python3 with Pillow, curl, a running herdr daemon.
set -euo pipefail

SERIAL="${SERIAL:-emulator-5554}"
BASE_URL="${BASE_URL:-}"
if [[ -z "$BASE_URL" ]]; then
  cat >&2 <<'EOF'
smoke.sh: BASE_URL is required.
  The old default (http://127.0.0.1:8765) is the developer's live session.
  Use tools/ci.sh for an isolated run, or point BASE_URL at a private daemon.
  Deliberate live override: ALLOW_LIVE_DAEMON=1
EOF
  exit 2
fi
if [[ "${ALLOW_LIVE_DAEMON:-0}" != "1" &&
      "$BASE_URL" =~ ^https?://(127\.0\.0\.1|localhost|\[::1\]):8765(/|$) ]]; then
  cat >&2 <<EOF
smoke.sh: refusing the live daemon at $BASE_URL.
  Use tools/ci.sh (private session + daemon), or set ALLOW_LIVE_DAEMON=1
  if you really mean to create and close a workspace in the live session.
EOF
  exit 2
fi
PKG="${PKG:-dev.herdr.mobile.debug}"
ACTIVITY="$PKG/dev.herdr.mobile.MainActivity"
WORKDIR="$(mktemp -d)"
# Unique per run: cleanup sweeps by label, and a fixed name let two runs
# (or a user workspace) close each other's fixture.
LABEL="${SMOKE_LABEL:-smoke-scroll-$$}"
export SMOKE_LABEL="$LABEL"
ARTIFACTS="${ARTIFACTS:-$(pwd)/build/smoke-artifacts}"
mkdir -p "$ARTIFACTS"
WS=""
FAILED=0
PRIVATE_DAEMON_PID="${PRIVATE_DAEMON_PID:-}"
PRIVATE_DAEMON_BIN="${PRIVATE_DAEMON_BIN:-}"
PRIVATE_SOCK="${PRIVATE_SOCK:-}"
PRIVATE_PORT="${PRIVATE_PORT:-}"
PRIVATE_PIDFILE="${PRIVATE_PIDFILE:-}"

# Minimum changed pixels for "the screen moved". Calibrated on the fixture
# below (dense 90-column lines): a full page is ~200k pixels on a 1080x2400
# screen, a cursor blink is <1k. Sparse text changes far fewer pixels, so the
# fixture is dense on purpose.
SCROLL_THRESHOLD="${SCROLL_THRESHOLD:-60000}"
# The host-scroll fixture uses short `seq` lines; a 10-row move repaints far
# fewer pixels than a full `less` page. 5k is still well above a cursor blink.
HOST_SCROLL_THRESHOLD="${HOST_SCROLL_THRESHOLD:-5000}"

say()   { printf '  %s\n' "$*"; }
pass()  { printf 'PASS  %s\n' "$*"; }
FAIL_N=0
fail()  {
  printf 'FAIL  %s\n' "$*"
  FAILED=1
  # Evidence for a run nobody watched (GitHub runners): the screen and the
  # UI tree at the moment of the failure.
  FAIL_N=$((FAIL_N + 1))
  adb_ exec-out screencap -p > "$WORKDIR/fail-$FAIL_N.png" 2>/dev/null || true
  ui_dump > "$WORKDIR/fail-$FAIL_N.xml" 2>/dev/null || true
  adb_ logcat -d -t 4000 > "$WORKDIR/fail-$FAIL_N.log" 2>/dev/null || true
  cp -f "$WORKDIR/fail-$FAIL_N".* "$ARTIFACTS"/ 2>/dev/null || true
}

adb_() { adb -s "$SERIAL" "$@"; }
api()  { curl -s --max-time 10 "$@"; }

# Waits are conditions, not sleeps: every step polls what it needs (pane
# scroll rows, IME state, a settled screen) and moves on the moment it holds.
# wait_for <seconds> <command...>
wait_for() {
  local timeout="$1"; shift
  local end=$((SECONDS + timeout))
  while :; do
    "$@" && return 0
    (( SECONDS >= end )) && return 1
    sleep 0.15
  done
}

cleanup() {
  if [[ -n "$WS" ]]; then
    api -X POST "$BASE_URL/v1/workspace/$WS/close" >/dev/null 2>&1 || true
  fi
  # A killed run (Ctrl-C, cancelled job) skips the normal path: sweep any
  # leftover fixture workspaces by label so the user's list stays clean.
  for id in $(api "$BASE_URL/v1/snapshot" 2>/dev/null | python3 -c '
import os,sys,json
try:
    d=json.load(sys.stdin)
except Exception:
    raise SystemExit
label=os.environ["SMOKE_LABEL"]
for w in d["workspaces"]:
    if w.get("label") == label:
        print(w["id"])
' 2>/dev/null); do
    api -X POST "$BASE_URL/v1/workspace/$id/close" >/dev/null 2>&1 || true
  done
  cp -f "$WORKDIR"/*.png "$ARTIFACTS"/ 2>/dev/null || true
  say "screenshots: $ARTIFACTS"
  rm -rf "$WORKDIR"
  rm -f /tmp/herdr-smoke-lines.txt
}
trap cleanup EXIT

# ------------------------------------------------------------ image + UI tools
# One helper for every pixel check (a Python start per check, no heredocs in
# loops). Regions are fractions of the screen, except the rails band, whose
# rows are the same physical pixels the smoke has always used.
cat > "$WORKDIR/img.py" <<'IMGPY'
import sys
from PIL import Image, ImageChops

def gray(p):
    return Image.open(p).convert("L")

def diff(a, b):
    hist = ImageChops.difference(gray(a), gray(b)).histogram()
    return sum(hist[31:])

def rails(path):
    im = Image.open(path).convert("RGB")
    band = [im.getpixel((x, y)) for y in range(70, 260, 6) for x in range(0, im.width, 6)]
    common = max(set(band), key=band.count)
    n = sum(1 for p in band if sum(abs(a - b) for a, b in zip(p, common)) > 30)
    return n > 200

def green(path):
    im = Image.open(path).convert("RGB")
    w, h = im.size
    n = 0
    for y in range(int(h * 0.35), int(h * 0.88), 2):
        for x in range(0, w, 2):
            r, g, b = im.getpixel((x, y))
            if g > r + 20 and g > b + 10:
                n += 1
    return n >= 15

cmd, args = sys.argv[1], sys.argv[2:]
if cmd == "diff":
    print(diff(*args))
else:
    raise SystemExit(0 if {"rails": rails, "green": green}[cmd](*args) else 1)
IMGPY
img() { python3 "$WORKDIR/img.py" "$@"; }

shot() { adb_ exec-out screencap -p > "$1"; }
changed() { img diff "$1" "$2"; }
green_prompt() { img green "$1"; }

# A settled screen: two captures ~0.3s apart that differ by less than a
# cursor blink plus anti-aliasing. With BASE, the screen must also have moved
# at least MIN pixels away from BASE first (a tap whose effect starts a frame
# later must not settle on the old screen). On timeout the last capture is
# kept, so the caller's own check reports the real state.
# settle <out.png> [timeout] [base.png] [min-change]
STABLE_PX="${STABLE_PX:-3000}"
settle() {
  local out="$1" timeout="${2:-6}" base="${3:-}" min="${4:-0}"
  local prev="$WORKDIR/.settle-prev.png" cur="$WORKDIR/.settle-cur.png"
  local end=$((SECONDS + timeout))
  shot "$prev"
  while :; do
    sleep 0.15
    shot "$cur"
    if (( $(changed "$prev" "$cur") < STABLE_PX )); then
      if [[ -z "$base" ]] || (( $(changed "$base" "$cur") >= min )); then
        cp -f "$cur" "$out"
        return 0
      fi
    fi
    if (( SECONDS >= end )); then
      cp -f "$cur" "$out"
      return 1
    fi
    mv -f "$cur" "$prev"
  done
}

# The terminal's own text, from the debug build's activity dump: what the
# engine holds, so a wait does not depend on how fast a loaded host paints.
# Pixels are only checked where painting itself is the question.
term_text() { adb_ shell dumpsys activity "$ACTIVITY" 2>/dev/null | tr -d '\r' | sed -n 's/^ *herdr-term|//p'; }
term_has() { grep -qE "$1" <<<"$(term_text)"; }
term_lacks() { ! term_has "$1"; }
# The first LINE-nnnn on screen (tab one's less page), as a number.
first_line() { term_text | sed -n 's/^LINE-0*\([0-9][0-9]*\) .*/\1/p' | head -1; }
# Waits until the page has left line $1 and stopped moving; sets FIRST.
page_moved() {
  local last=""
  FIRST="$(first_line)"
  while [[ "$FIRST" != "$last" ]]; do last="$FIRST"; sleep 0.3; FIRST="$(first_line)"; done
  [[ -n "$FIRST" && "$FIRST" != "$1" ]]
}

# One uiautomator round trip (dump straight to stdout), parsed as often as
# needed. A dump costs ~2s on an emulator; never dump in a tight loop.
ui_dump() { adb_ exec-out uiautomator dump /dev/tty 2>/dev/null || true; }
UI_XML=""
refresh_ui() { UI_XML="$(ui_dump)"; }
ui_bounds() { # <text|content-desc> <value>  (from the last refresh_ui)
  printf '%s' "$UI_XML" | python3 -c '
import re,sys
x=sys.stdin.read()
m=re.search(sys.argv[1] + r"=\"" + re.escape(sys.argv[2]) + r"\"[^>]*bounds=\"\[(\d+),(\d+)\]\[(\d+),(\d+)\]\"", x)
print("" if not m else f"{(int(m.group(1))+int(m.group(3)))//2} {(int(m.group(2))+int(m.group(4)))//2}")' "$1" "$2"
}
ui_has() { refresh_ui; grep -q "$1" <<<"$UI_XML"; }

pane_scroll() {
  # offset / max / viewport rows for one pane, from the authoritative snapshot.
  api "$BASE_URL/v1/snapshot" | PANE="$1" python3 -c '
import json,os,sys
pane=os.environ["PANE"]
for w in json.load(sys.stdin).get("workspaces", []):
    for t in w.get("tabs", []):
        for p in t.get("panes", []):
            if p.get("id") == pane:
                s = p.get("scroll") or {}
                print(s.get("offsetFromBottom", 0), s.get("maxOffsetFromBottom", 0), s.get("viewportRows", 0))
                raise SystemExit(0)
raise SystemExit(1)'
}
snapshot_has() { [[ "$(api "$BASE_URL/v1/snapshot")" == *"\"$1\""* ]]; }

ime_shown() { adb_ shell dumpsys input_method 2>/dev/null | grep -o 'mInputShown=[a-z]*' | head -1; }
ime_is() { [[ "$(ime_shown)" == "mInputShown=$1" ]]; }

# ---------------------------------------------------------------- preconditions
say "device $(adb_ get-serialno)"
api "$BASE_URL/v1/health" | grep -q '"ok":true' || { fail "daemon not reachable at $BASE_URL"; exit 1; }

# ------------------------------------------------------------------ scroll check
say "creating an isolated workspace running less on numbered lines"
# The pane runs on the DAEMON host, not on the phone: the fixture must live
# there. (Pushing it to /data/local/tmp was the first version's bug.)
LINES=/tmp/herdr-smoke-lines.txt
# Random-looking line bodies: identical digits made a whole-page scroll
# differ by only the line numbers, so a working page move looked like a
# dead scroll to the pixel-delta check.
awk 'BEGIN { srand(42); for (i = 1; i <= 400; i++) {
               body = "";
               for (j = 0; j < 60; j++) body = body sprintf("%c", 65 + int(rand() * 26));
               printf "LINE-%04d %s\n", i, body } }' > "$LINES"
FOCUS_BEFORE=$(api "$BASE_URL/v1/snapshot" | python3 -c '
import sys,json
print(",".join(sorted(w["id"] for w in json.load(sys.stdin)["workspaces"] if w.get("focused"))))')
say "focused workspace before: ${FOCUS_BEFORE:-none}"
WS=$(api -X POST "$BASE_URL/v1/workspace" -H 'Content-Type: application/json' \
      -d "{\"cwd\":\"/tmp\",\"label\":\"$LABEL\",\"focus\":false}" | python3 -c 'import sys,json;print(json.load(sys.stdin)["workspaceId"])')
wait_for 10 snapshot_has "$WS:p1" || fail "workspace pane $WS:p1 never appeared"
# The pty buffers input typed before the shell's first prompt.
api -X POST "$BASE_URL/v1/pane/$WS:p1/input" -H 'Content-Type: application/json' \
    -d "{\"text\":\"less $LINES\\n\"}" >/dev/null

# Open the pane the way a notification does (debug-only entry point); the
# Home card tap is checked at the end, once everything else has run.
adb_ shell am force-stop "$PKG"
adb_ shell am start -W -n "$ACTIVITY" >/dev/null
adb_ shell am start -n "$PKG/dev.herdr.mobile.DebugOpenTargetActivity" \
  --es workspace "$WS" --es tab "$WS:t1" --es pane "$WS:p1" >/dev/null
wait_for 30 term_has '^LINE-0001 ' || fail "the pane's text never arrived"
wait_for 6 settle "$WORKDIR/rails.png" 2 || true
# Home also has rails-like ink: only the terminal has the keyboard button.
if ! wait_for 30 ui_has 'content-desc="Terminal keyboard"'; then
  fail "the pane did not open (no terminal keyboard button)"
  exit 1
fi

# Compose rails must be visible above the terminal. The AndroidView interop
# handler does not clip child views; an unclipped terminal background painted
# them black while the semantics tree still listed them.
if img rails "$WORKDIR/rails.png"; then
  pass "tab/workspace rails are visible"
else
  fail "rails are not painted (terminal view clipped?)"
fi

# Tab switching must recreate the terminal view for the new backend. AndroidView
# captures its factory, so a controller swap without a key left the old (closed)
# session on screen. The tab is created without focus so the desktop's focus is
# untouched (the daemon only focuses when the caller asks).
TAB2=$(api -X POST "$BASE_URL/v1/tab" -H 'Content-Type: application/json' \
  -d "{\"workspaceId\":\"$WS\",\"label\":\"two\",\"focus\":false}" 2>/dev/null |
  python3 -c 'import sys,json;print(json.load(sys.stdin).get("tabId",""))' 2>/dev/null)
# One dump for every control the smoke taps: the rails and the key panel do
# not move while the pane content changes.
rail_ready() { refresh_ui; [[ -n "$(ui_bounds text two)" ]]; }
wait_for 12 rail_ready || true
TWO_BOUNDS="$(ui_bounds text two)"
ONE_BOUNDS="$(ui_bounds text 1)"
KEYBOARD_BOUNDS="$(ui_bounds content-desc "Terminal keyboard")"
HOME_BOUNDS="$(ui_bounds text HOME)"

keyboard_tap() {
  if [[ -z "$KEYBOARD_BOUNDS" ]]; then
    refresh_ui
    KEYBOARD_BOUNDS="$(ui_bounds content-desc "Terminal keyboard")"
  fi
  if [[ -z "$KEYBOARD_BOUNDS" ]]; then
    fail "keyboard button not found in the tab rail"
    return 0
  fi
  adb_ shell input tap $KEYBOARD_BOUNDS
}
# tab_tap <cached bounds> <chip text>: re-reads the tree when the cache is empty.
tab_tap() {
  local bounds="$1"
  if [[ -z "$bounds" ]]; then
    refresh_ui
    bounds="$(ui_bounds text "$2")"
  fi
  if [[ -z "$bounds" ]]; then
    fail "tab chip '$2' not found"
    return 0
  fi
  adb_ shell input tap $bounds
}

if [[ -n "$TWO_BOUNDS" && -n "$TAB2" ]]; then
  # Tab two is a plain shell. Give it enough output for real host scrollback
  # (the CLI row count, not a pixel guess) and open it.
  TAB2_PANE=$(api "$BASE_URL/v1/snapshot" | TAB2="$TAB2" python3 -c '
import json,os,sys
tab=os.environ["TAB2"]
for w in json.load(sys.stdin).get("workspaces", []):
    for t in w.get("tabs", []):
        if t.get("id") == tab:
            for p in t.get("panes", []):
                print(p.get("id", ""))
                raise SystemExit(0)
raise SystemExit(1)' 2>/dev/null || true)
  if [[ -n "$TAB2_PANE" ]]; then
    api -X POST "$BASE_URL/v1/pane/$TAB2_PANE/input" -H 'Content-Type: application/json' \
        -d '{"text":"seq 1 320\n"}' >/dev/null
    HOST_MAX=0
    host_ready() {
      read -r HOST_OFF HOST_MAX HOST_VIEW <<< "$(pane_scroll "$TAB2_PANE" || true)"
      (( HOST_MAX > 0 ))
    }
    wait_for 20 host_ready || true
    if (( HOST_MAX <= 0 )); then
      fail "tab two never produced host scrollback (max=$HOST_MAX)"
    fi
  else
    fail "second tab pane id not found"
  fi

  shot "$WORKDIR/tab-one.png"
  adb_ shell input tap $TWO_BOUNDS
  wait_for 30 term_has '^320$' && pass "tab two shows its own output" \
    || fail "tab two never showed its output"
  settle "$WORKDIR/tab-two.png" 6 "$WORKDIR/tab-one.png" 20000 || true

  if [[ -n "${TAB2_PANE:-}" ]] && (( HOST_MAX > 0 )); then
    read -r HOST_BEFORE _ HOST_VIEW <<< "$(pane_scroll "$TAB2_PANE")"
    # Measured direction: finger DOWN moves toward history (offset grows),
    # finger UP returns toward live. Assert row counts, not just pixels.
    adb_ shell input touchscreen swipe 540 1000 540 1400 700
    host_moved() {
      read -r HOST_AFTER HOST_MAX_AFTER HOST_VIEW_AFTER <<< "$(pane_scroll "$TAB2_PANE")"
      (( HOST_AFTER != HOST_BEFORE ))
    }
    wait_for 5 host_moved || true
    settle "$WORKDIR/host-scroll-older.png" 5 "$WORKDIR/tab-two.png" "$HOST_SCROLL_THRESHOLD" || true
    # The scroll is coalesced (40ms) and may land in two steps: read the
    # settled row count, not the first change.
    read -r HOST_AFTER HOST_MAX_AFTER HOST_VIEW_AFTER <<< "$(pane_scroll "$TAB2_PANE")"
    HOST_MOVED=$(( HOST_AFTER - HOST_BEFORE ))
    HOST_PIXELS=$(changed "$WORKDIR/tab-two.png" "$WORKDIR/host-scroll-older.png")
    VIEW=${HOST_VIEW_AFTER:-$HOST_VIEW}
    if (( HOST_MOVED > 0 && HOST_MOVED <= 2 * (VIEW > 0 ? VIEW : 1) && HOST_AFTER <= HOST_MAX_AFTER )); then
      pass "host scroll moved ${HOST_MOVED} rows toward history (bounded, ${HOST_PIXELS} px)"
    else
      fail "host scroll delta ${HOST_MOVED} rows (before=${HOST_BEFORE}, after=${HOST_AFTER}, max=${HOST_MAX_AFTER}, view=${VIEW})"
    fi
    if (( HOST_PIXELS > HOST_SCROLL_THRESHOLD )); then
      pass "host scroll repainted the transcript (${HOST_PIXELS} px)"
    else
      fail "host scroll moved rows but the screen barely changed (${HOST_PIXELS} px)"
    fi

    adb_ shell input touchscreen swipe 540 1400 540 1000 700
    host_back() {
      read -r HOST_BACK _ _ <<< "$(pane_scroll "$TAB2_PANE")"
      (( HOST_BACK < HOST_AFTER ))
    }
    wait_for 5 host_back || true
    settle "$WORKDIR/host-scroll-live.png" 4 || true
    read -r HOST_BACK _ _ <<< "$(pane_scroll "$TAB2_PANE")"
    if (( HOST_BACK < HOST_AFTER )); then
      pass "host scroll returned toward live (${HOST_AFTER} -> ${HOST_BACK})"
    else
      fail "host scroll did not return toward live (${HOST_AFTER} -> ${HOST_BACK})"
    fi
  fi

  tab_tap "$ONE_BOUNDS" 1
  wait_for 30 term_has '^LINE-' && pass "tab one is back" || fail "tab one never came back"
  settle "$WORKDIR/back-to-one.png" 6 "$WORKDIR/tab-two.png" 20000 || true
  TAB_DELTA=$(changed "$WORKDIR/tab-one.png" "$WORKDIR/tab-two.png")
  if (( TAB_DELTA > 20000 )); then
    pass "tab switch replaces the terminal view ($TAB_DELTA px)"
  else
    fail "tab switch did not change the screen ($TAB_DELTA px)"
  fi
else
  fail "second tab chip not found"
fi

settle "$WORKDIR/scroll-before.png" 4 || true
LINE0="$(first_line)"
adb_ shell input touchscreen swipe 540 1400 540 1000 700
if wait_for 15 page_moved "$LINE0"; then
  MOVE1=$((FIRST - LINE0))
  # The drag covers a quarter of the screen: one page, not one per message.
  PAGE_LINES=$(term_text | grep -c '^LINE-')
  if (( MOVE1 <= 2 * PAGE_LINES )); then
    pass "one drag moves the page (${MOVE1} lines, ${PAGE_LINES} on screen)"
  else
    fail "one drag jumped ${MOVE1} lines with ${PAGE_LINES} on screen"
  fi
else
  MOVE1=0
  fail "one drag did not move the page (still at line ${LINE0:-none})"
fi
settle "$WORKDIR/scroll-after.png" 6 "$WORKDIR/scroll-before.png" "$SCROLL_THRESHOLD" || true
DELTA=$(changed "$WORKDIR/scroll-before.png" "$WORKDIR/scroll-after.png")
(( DELTA > SCROLL_THRESHOLD )) && pass "the move is painted (${DELTA} px)" \
  || fail "the page moved but the screen barely changed (${DELTA} px)"

# Repeatability: the same gesture must move a similar amount (the old bug was
# wildly different distances per swipe).
LINE1="$(first_line)"
adb_ shell input touchscreen swipe 540 1400 540 1000 700
wait_for 15 page_moved "$LINE1" || true
MOVE2=$((${FIRST:-$LINE1} - LINE1))
settle "$WORKDIR/scroll-again.png" 6 || true
if (( MOVE1 > 0 && MOVE2 > 0 && 100 * (MOVE1 > MOVE2 ? MOVE1 - MOVE2 : MOVE2 - MOVE1) <= 45 * (MOVE1 > MOVE2 ? MOVE1 : MOVE2) )); then
  pass "the same gesture moves a similar distance (${MOVE1} then ${MOVE2} lines)"
else
  fail "scroll distance is unstable: ${MOVE1} then ${MOVE2} lines"
fi

# ---------------------------------------------------------------- keyboard checks
shot "$WORKDIR/pre-ime.png"
keyboard_tap
wait_for 3 ime_is true && pass "keyboard button raises the IME" \
  || fail "keyboard button did not raise the IME ($(ime_shown))"

# mInputShown flips before the IME window takes key focus: a back sent then
# reaches the app and pops the terminal. Let the IME finish sliding in.
# The first show after boot starts a cold IME process: wait for the window
# itself (it covers ~a third of the screen), not just the flag.
settle "$WORKDIR/ime-open.png" 6 "$WORKDIR/pre-ime.png" 50000 || true
adb_ shell input keyevent 4     # back closes it
wait_for 5 ime_is false && pass "back hides the IME" \
  || fail "back did not hide the IME ($(ime_shown))"

# CJK page: the keyboard button must focus the field (typing lands there) or
# fall back to the shortcut panel with the terminal IME raised. Swipe from the
# middle of a key: the panel must claim horizontal drags over the buttons.
if [[ -n "$HOME_BOUNDS" ]]; then
  read -r HX HY <<< "$HOME_BOUNDS"
  adb_ shell input swipe "$HX" "$HY" "$((HX - 380))" "$HY" 600
  # uiautomator waits for the pager to go idle before it dumps.
  wait_for 6 ui_has 'Type, convert, then send' \
    && pass "a swipe over the keys reaches the CJK field" \
    || fail "CJK field not found after swiping over the keys"
else
  fail "HOME key not found for the panel swipe"
fi
keyboard_tap
wait_for 10 ime_is true && pass "CJK keyboard button raises the IME" \
  || fail "CJK keyboard button did not raise the IME ($(ime_shown))"
# The field focus lands on the next frame; typing before that can go to the
# terminal on a slow emulator. Wait for the EditText node itself.
cjk_focused() {
  refresh_ui
  printf '%s' "$UI_XML" | python3 -c '
import re,sys
x=sys.stdin.read()
for node in re.findall(r"<node[^>]*>", x):
    if "android.widget.EditText" in node and "focused=\"true\"" in node:
        sys.exit(0)
sys.exit(1)'
}
if wait_for 6 cjk_focused; then
  pass "CJK field holds focus"
  adb_ shell input text "zzz"
  wait_for 6 ui_has 'text="zzz"' \
    && pass "CJK keyboard button focuses its field" \
    || fail "typing did not reach the CJK field"
else
  # The documented fallback: an IME that refuses the field switches back to
  # the shortcut panel and raises the terminal IME. The field is gone then.
  # cjk_focused just dumped the current tree.
  if grep -qE 'text="ESC"|content-desc="ESC"' <<<"$UI_XML"; then
    pass "CJK keyboard falls back to the shortcut panel"
  else
    fail "CJK field never took focus and no shortcut panel appeared"
  fi
fi
settle "$WORKDIR/cjk-ime-open.png" 4 || true
adb_ shell input keyevent 4
wait_for 5 ime_is false && pass "back hides the CJK IME" \
  || fail "back did not hide the CJK IME ($(ime_shown))"
adb_ shell input keyevent 3     # home
adb_ shell am start -W -n "$ACTIVITY" >/dev/null
# A negative check: a replayed summon (focus retries plus the IME's own
# delay) can land seconds after resume on a slow emulator. Watch for it.
! wait_for 4 ime_is true && pass "return from background leaves the IME hidden" \
  || fail "keyboard came back by itself ($(ime_shown))"

# ------------------------------------------------------------------- no hijack
# The test owns an unfocused workspace; the user's focused pane must not move.
FOCUS_AFTER=$(api "$BASE_URL/v1/snapshot" | python3 -c '
import sys,json
print(",".join(sorted(w["id"] for w in json.load(sys.stdin)["workspaces"] if w.get("focused"))))')
if [[ "$FOCUS_BEFORE" == "$FOCUS_AFTER" ]]; then
  pass "the user's focused workspace was never taken (${FOCUS_AFTER:-none})"
else
  fail "focus moved from ${FOCUS_BEFORE:-none} to ${FOCUS_AFTER:-none}"
fi

# ------------------------------------------------ terminal reconnect regression
# Only the isolated tools/ci.sh run passes a private daemon to kill. Never run
# this against the developer's live daemon.
if [[ -n "$PRIVATE_DAEMON_PID" && -n "$PRIVATE_DAEMON_BIN" &&
      -n "$PRIVATE_SOCK" && -n "$PRIVATE_PORT" && -n "$PRIVATE_PIDFILE" ]]; then
  say "terminal reconnect regression (private daemon only)"
  PANE="$WS:p1"
  # Leave less, fill the viewport, and leave the shell prompt at the bottom.
  api -X POST "$BASE_URL/v1/pane/$PANE/input" -H 'Content-Type: application/json' -d '{"text":"q"}' >/dev/null 2>&1 || true
  api -X POST "$BASE_URL/v1/pane/$PANE/input" -H 'Content-Type: application/json' -d '{"text":"seq 1 200\n"}' >/dev/null
  prompt_shown() {
    term_has '^200$' && settle "$WORKDIR/reconnect-before.png" 2 && green_prompt "$WORKDIR/reconnect-before.png"
  }
  wait_for 30 prompt_shown || true
  adb_ logcat -c
  if green_prompt "$WORKDIR/reconnect-before.png"; then
    pass "terminal prompt is visible before the reconnect"
  else
    fail "terminal prompt missing before the reconnect"
  fi

  kill "$PRIVATE_DAEMON_PID" 2>/dev/null || true
  # The dump doubles as the wait: the pill is up once it lists "Reconnecting".
  # The terminal underneath stays live and keeps its size.
  if wait_for 30 ui_has "Reconnecting"; then
    ROW_SEEN=1
  else
    ROW_SEEN=0
  fi
  shot "$WORKDIR/reconnect-down.png"
  if green_prompt "$WORKDIR/reconnect-down.png"; then
    pass "bottom prompt survives the outage"
  else
    fail "bottom prompt disappeared during the outage"
  fi
  if (( ROW_SEEN )); then
    pass "reconnect pill is visible"
  else
    fail "reconnect pill is missing"
  fi
  if adb_ logcat -d -s HerdrGrid 2>/dev/null | grep -q "resize"; then
    fail "terminal grid resized while the reconnect pill was visible"
  else
    pass "terminal grid stayed fixed while the reconnect pill was visible"
  fi

  # A tab switch during the outage must not keep showing the old pane.
  if [[ -n "$TWO_BOUNDS" ]]; then
    adb_ shell input tap $TWO_BOUNDS
    wait_for 15 term_lacks '^200$' || true
    settle "$WORKDIR/reconnect-other-tab.png" 6 "$WORKDIR/reconnect-down.png" 20000 || true
    if term_has '^200$' || green_prompt "$WORKDIR/reconnect-other-tab.png"; then
      fail "the old pane stayed on screen across the tab switch"
    else
      pass "tab switch during the outage leaves the old pane"
    fi
    tab_tap "$ONE_BOUNDS" 1
  else
    fail "second tab not found during the reconnect check"
  fi

  "$PRIVATE_DAEMON_BIN" --bind "127.0.0.1:$PRIVATE_PORT" --herdr-socket "$PRIVATE_SOCK" >"$WORKDIR/daemon-restart.log" 2>&1 &
  echo $! > "$PRIVATE_PIDFILE"
  RESTARTED=0
  for _ in $(seq 1 100); do
    if api "$BASE_URL/v1/health" 2>/dev/null | grep -q '"ok":true'; then
      RESTARTED=1
      break
    fi
    sleep 0.2
  done
  if (( RESTARTED )); then
    restored() {
      term_has '^200$' && settle "$WORKDIR/reconnect-restored.png" 2 && green_prompt "$WORKDIR/reconnect-restored.png"
    }
    # Measured 2-6s idle, up to 16s on a loaded host with a software GPU.
    if wait_for 30 restored; then
      pass "prompt returns after the daemon restart"
    else
      fail "prompt did not return after the daemon restart"
    fi
  else
    fail "private daemon did not restart for the reconnect check"
  fi
else
  say "skipping terminal reconnect regression (run via tools/ci.sh for an isolated daemon)"
fi

# --------------------------------------------------------------- Home -> Terminal
# Back to Home, then the workspace card opens its terminal again. The private
# session holds two workspaces, so the card is on screen without scrolling.
adb_ shell input keyevent 4
card_shown() { refresh_ui; [[ -n "$(ui_bounds text "$LABEL")" ]]; }
if wait_for 10 card_shown; then
  adb_ shell input tap $(ui_bounds text "$LABEL")
  wait_for 10 ui_has 'content-desc="Terminal keyboard"' \
    && pass "a Home card tap opens its terminal" \
    || fail "the Home card tap did not open the terminal"
else
  fail "workspace card not found on Home"
fi

# ------------------------------------------------------------------------- verdict
if (( FAILED )); then
  echo "SMOKE FAILED"
  exit 1
fi
echo "SMOKE OK"
