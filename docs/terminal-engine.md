# Terminal engine (libghostty-vt 1.1.0)

The terminal is **libghostty-vt 1.1.0**, the VT engine Rex 1.0.2 embeds on the
server. The Android view, session, theme and selection code is the vendored MIT
library `SagerNet/libghostty-android`, ported to the 1.0 C API
(`terminal-ghostty/`).

## Why

- One parser on both ends: no Termux fork, no reflection into private fields, no
  scroll probe guessing DECSET state.
- Modes are authoritative: alt screen, mouse tracking, keypad/cursor keys and
  bracketed paste are queried through the C API, so scrolling, key encoding and
  paste routing are decisions, not heuristics.
- ABI-stable C library: `libghostty-vt.a` per ABI (arm64-v8a,
  armeabi-v7a, x86, x86_64) built by `tools/build-libghostty.sh`, headers in git; upgrades are a header swap plus a script version bump and the drift fixes
  documented below.

## Attach model (important)

The daemon's attach prelude is **one text capture**, not the original byte
stream: a single `pane.read recent` (up to ~1000 rows) that already ends at the
visible screen. History and screen are never fetched separately and stitched by
line content. The prelude does not replay the app's DECSET history: measured on
Herdr 0.9.5, neither `pane.read` nor the first `terminal session control` frame
emits 1049 (alt screen), 1000/1002/1006 (mouse) or 2004 (bracketed paste). A
fresh engine therefore starts on the primary screen with no mouse mode even
when the pane is a running TUI. Consequences:

- Gesture routing comes from the **snapshot** (`Pane.scroll`, `hostScrollable`,
  `agent`), not from the engine, until the app repaints. See
  `scrollRoutingFor` in `feature-terminal`.
- The single capture is fed verbatim, so the local VT has a shallow scrollback
  from the first frame and the transcript can never be spliced at two different
  instants. Deeper history is the host's (`pane.scroll`). A blank or failed
  transcript falls back to `pane.read visible` alone (prefixed with a clear).
- Rendering is correct immediately (prelude text paints the screen); modes
  converge as soon as the app writes again (any key press or output).

Routing policy (`ScrollMode.AUTO`):

| Pane report | Route |
|---|---|
| `pane.scroll` present, `maxOffsetFromBottom > 0` | `REMOTE_HOST`: row deltas to `pane.scroll` (server owns full history), coalesced every 40 ms |
| `pane.scroll` present, no scrollback | wheel agents (`AgentMatrix.useWheelScroll`) → raw SGR wheel reports; other full-screen apps → one PageUp/PageDown per gesture |
| no `pane.scroll`, agent unknown, no host scrollback | `REMOTE_SERVER`: rows go to the daemon, which checks `pane.process_info`; shells never get PgUp/PgDn, full-screen apps do |
| no `pane.scroll` (core backend) | `AUTO`: raw bytes give the engine real modes and local scrollback; OMP and shells scroll locally, alt-screen apps use wheel/1007 |

Core focus lives in the daemon: `terminal.attach` and `tab.focus` update a
process-wide focused pane, and `translate_snapshot` fills workspace/tab/pane
`focused`, `activeTabId` and the top-level focus block. It is not persisted and
is shared by clients of the same daemon.

Core snapshot ordering has no native RPC: workspaces/tabs are reordered by
`herdr.space_order` / `herdr.tab_order` labels, written on every terminal in the
group and sorted when translating the core snapshot.

Wheel agents differ in transcript rows per SGR notch, so the client sends one
notch per measured stride: Codex 1, Pi 2, OpenCode 3, Qwen 3. OpenCode's TUI
defaults to `scroll.speed = 3` (`packages/tui/src/util/scroll.ts`), but the
daemon reads its global `cli.json` (XDG/`OPENCODE_CONFIG_DIR`, JSONC allowed)
and stamps the effective value onto each OpenCode pane as `wheelRowsPerEvent`;
the client prefers that over the matrix. A missing/malformed file or
`scroll.acceleration` falls back to the table default. `Mouse wheel`/`Page keys`
remain the escape hatch when the value cannot be inferred.

Explicit settings (`Local`, `Mouse wheel`, `Page keys`) override the table,
except that a pane with host scrollback keeps the host's row-accurate scroll.

In `AUTO`, alternate-screen wheel handling follows DEC mode **1007**
(alternate scroll): arrows are sent only when the program enabled it, so vim
does not get cursor keys from a scroll gesture. Core backend attaches request
`history=2000` and report the server's `historyRows` in `ready`.

### Pane-switch latency and transition

Measured 2026-12-05 (API 37 emulator, private TUI daemon on the host, 63-col
grid): `openTarget` → `ConnectionTerminalBackend` published (`Attached`)
**220–320ms**, first byte frame +6–40ms, engine draw on the next vsync. The
TUI attach (`herdr terminal session control`) dominates; the old session is
released ~230ms after the new one attaches.

`PaneSessionController` clears the backend on a pane switch before the new
attach, so the old view is disposed on the tap frame. `TerminalScreen`
records its last frame (`GhosttyTerminalView.captureFramePicture()`, a
`Picture` over the grid bitmap, which stops changing once the session is
detached) and draws it as a sliding, dimming overlay; the new surface stays at
alpha 0 until `TerminalSurface.onPainted` (first bytes fed + one frame). The
overlay is read in the draw phase: composing it on demand arrived one frame
late, and the terminal flashed empty on every switch.

## Input

- Hardware/IME keys: the engine's key encoder (`ghostty_key_encoder_*`), synced
  from terminal state before every encode (DECCKM, keypad, Kitty flags).
- Paste: `ghostty_paste_encode` (control-byte strip + bracketed-paste wrap from
  the real mode).
- Extra-keys panel: our own `TerminalKeyEncoder` tables (tested, app-specific);
  bytes go over the same transport.
- Selection: long-press selects a word, drag extends; the ActionMode copies
  through the engine's formatter.

## Vendor + upgrade notes

- The prebuilt `libghostty-vt.a` files are **not tracked in git**. Run
  `tools/build-libghostty.sh` once after cloning (and after a version bump):
  it downloads the **release tarball** `libghostty-vt-1.1.0.tar.gz` and
  `libghostty-vt-1.1.0-deps.tar.gz` from `release.files.ghostty.org`,
  verifies `SHA256SUMS` (and minisign against Ghostty's published key when
  minisign is installed), and builds all six targets (the four Android ABIs
  `aarch64-linux-android`, `arm-linux-androideabi`, `x86-linux-android`,
  `x86_64-linux-android`, plus `aarch64-linux-gnu` and `x86_64-linux-gnu`
  for the daemon) with Zig 0.17.1, offline, each target in a fresh empty
  `ZIG_GLOBAL_CACHE_DIR`. Name targets to build only those; CI builds one per
  job and caches it until the script changes:
  `zig build --system ../libghostty-vt-1.1.0-deps -Doptimize=ReleaseFast -Dtarget=<target> -Dcpu=baseline`.
  Zig itself is fetched from ziglang.org (checksum from the official
  `index.json`) when no matching zig is on PATH. `terminal-ghostty/vendor/include`
  stays in git; it is the tarball's `include/`, which also carries `ghostty.h`
  and `module.modulemap`. Android requires 16 KB page alignment; CMake
  passes `-Wl,-z,max-page-size=16384`.
- 1.1.0 is additive for this client: win32 input mode (`GHOSTTY_MODE_WIN32_INPUT`,
  `GhosttyKeyEventWin32`, `GHOSTTY_KEY_ENCODER_OPT_WIN32_INPUT`) and two terminal
  data keys (`MOUSE_SHIFT_CAPTURE`, `MODIFY_OTHER_KEYS_STATE_2`). No JNI or
  wrapper change. It decodes Rex 1.0.2-preview.3 terminal snapshots (`GHOSTSNP`,
  the first payload of `/api/data` `rex.data.terminal.v1`): measured on a host
  build, a 5000-line shell decodes with 4978 primary history rows and the live
  VT tail replays to the same screen; with `less` running, the alternate screen
  and 4979 primary history rows both survive.
- 1.0.2 is an ABI-compatible patch. Header changes cover the mouse encoder's
  last-cell tracking and grapheme width; the library fixes IL/DL soft wraps,
  semantic prompt marks with margins, Kitty Unicode placeholders, and snapshot
  pending wrap. Rebuilt all four ABIs with Zig 0.17.1.
- 1.0 drift that had to be fixed (a future bump will hit the same shape):
  `*_setopt*` → `*_set*`; selection formatting moved to `GhosttyFormatter`;
  `GhosttyStyle.size/bold/...` → `flags` + colors; `GraphemesBuf` takes a sized
  `GhosttyCodepointBuffer`; `GridRef`/`Selection` lost `size`; row selection is
  a **sized** struct (`GHOSTTY_INIT_SIZED`); Kitty graphics API was redesigned
  (inline images are not supported by this client); mode names drift
  (`SYNC_OUTPUT` → `SYNCHRONIZED_OUTPUT`, `COLOR_SCHEME_REPORT` →
  `REPORT_COLOR_SCHEME`).

## Verification

- `tools/ci.sh` — isolated session smoke: drag scroll, IME summon/hide,
  background/restore, live session untouched.
- `terminal-ghostty` instrumented test: canned bytes → screen text → pixels →
  key reaches the transport.
- `feature-terminal` tests: routing policy, theme mapping, view-model behaviour.
