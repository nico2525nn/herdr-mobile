# Rex backend design

Status: beta (2.8.0-beta.5). Measured against Rex 1.0.2-preview.3 (API
revision 41, libghostty-vt 1.1.0) on this host, with private servers only.
See "Implementation status" at the end for what the beta ships.

## Principle

Rex already solved the problems this app has fought for two years: the server
owns terminal state, clients run libghostty, input is semantic, size has an
owner, and both planes have a resync story. The design follows Rex's model
instead of re-deriving Herdr's. Three rules:

1. **State flows as state.** Terminal content reaches the phone as a terminal
   state plus the raw byte stream that follows it, never as reconstructed text.
2. **Encoding happens at the authority.** The server knows the program's live
   modes; the phone sends key, paste, mouse and wheel *events* and never
   encodes escape sequences for a Rex pane.
3. **The phone is a polite, temporary owner.** It takes a block's size only
   while the user is interacting with it, and hands it back when it leaves.

## Topology

```text
phone ──(SSH tunnel / Direct + token, unchanged)──> herdr-mobile-daemon ──unix socket──> rex server
          /v1 REST + /v1/events + /v1/terminal                    rex.control.v1 (1 conn)
                                                                  rex.data.terminal.v1 (per viewed block)
```

The phone never talks to Rex directly:

- Rex has no authentication beyond the transport. TCP needs
  `--allow-anonymous`, and Tailscale is not a given. The existing tunnel and
  token are the auth.
- **Backpressure.** Rex pauses a terminal's output for a client that stops
  reading. A backgrounded phone must never stall the program for every other
  device, so the daemon always drains Rex and absorbs the slow consumer itself.
- The daemon is always connected, so it owns status transitions, read marks
  and notification ordering, as it does for Herdr today.
- Phone networks drop for longer than Rex's 60 s data-resume window. The
  daemon keeps the Rex side alive and re-serves the phone from its own state.

The daemon speaks to Rex over the user's Unix socket (peer uid, full access).
It pins `api_revision: 41`. The server advertises support for revisions
0..41 and translates for older clients, so the pin stays valid as Rex moves.

## Control plane: Rex → /v1

The daemon holds one `rex.control.v1` connection:

- `session.attach_all`, or `session.bootstrap` with `event_scope: "all"`.
- Reconnects with `reconnect_token`.
- Treats a changed `instance_id` (server restart) as `snapshot.required`.

Rex's `seq` is per connection and gapless, so the daemon folds it and
re-sequences into the existing `EventBus`. The phone keeps today's `/v1`
contract, with additive fields:

| /v1 | Rex source |
|---|---|
| workspace | session (`session_id`, label) |
| tab | window (`window_id`, label, order from `session.view`) |
| pane | block (`block_id`), plus the layout `rect` from the window's layout tree |
| pane status | OSC 7501 record: `idle / working / blocked{kind,msg} / done / error` |
| pane agent | `process_changed.foreground.name`; no heuristics, no stale labels |
| pane size | `size_changed {columns, rows, owner}`, plus `owner == this daemon client` |
| bell, desktop notification | `bell`, `desktop_notification` (OSC 9/777) block events |
| structural change | `session_view_changed {revision}` → re-read `session.view`, diff, emit |

Rules:

- **Structure is pulled, not patched.** Any `session_view_changed` triggers a
  `session.view` read. It is local and sub-millisecond, and is diffed against
  the previous view by revision. A revision lower than the one already applied
  is dropped. This is the same discipline as today's `/v1/events`, with a
  source that is gapless by construction.
- **Status.** `working`/`blocked` clear at the next prompt (OSC 133), while
  `done`/`error` persist. Rex has no API to clear a `done`, so read state stays
  in the daemon:
  - keyed by `(block_id, record.updated_at)`;
  - persisted;
  - acknowledged by the visible-pane rule we use for core today;
  - never by moving focus.

  `blocked` becomes a new high-priority alert class (permission prompts), which
  Herdr could never report.
- **Focus.** A read-ack does not touch focus. `session.focus_block` is sent
  only on explicit user navigation, and only if the user enables "follow
  phone" (off by default).

## Data plane: terminal stream

For each block the phone opens, the daemon opens `data.connect` and then
`/api/data` HELLO, and keeps a **mirror**: a libghostty-vt 1.1 `Terminal` fed
by the stream.

- The first payload is `GHOSTSNP`; decode it with
  `ghostty_snapshot_decoder_*`, with tracking enabled so mid-parse states stay
  encodable.
- Raw VT follows and is written to the mirror.
- `rex1` APCs are verified against the WELCOME nonce, stripped, and turned into
  JSON text frames (`resize`, `theme`, `child_exited`).

What the phone receives on `/v1/terminal/{paneId}`:

1. **Prelude: a trimmed state, not the whole history.**
   - The visible screen, the modes, and the last *N* history rows. N defaults
     to about 2,000 rows (tens of KB). Measured: 5,000 rows of shell are 35 KB
     as a snapshot.
   - The daemon produces it from the mirror. Two encodings are possible; spike
     S1 picks the default.
     - **A. VT prelude (version-independent).** libghostty's formatter with
       every `extra_*` (modes, cursor, palette, kitty keyboard, scrolling
       region, tab stops, charsets, hyperlink, pwd), over the trimmed range. The
       phone feeds it through `feedOutput` like any bytes, so the phone's engine
       version does not have to match Rex's. This client does not render inline
       images, so the formatter's lack of them costs nothing.
     - **B. GHOSTSNP pass-through.** Decode, trim scrollback, and re-encode with
       `ghostty_snapshot_encode`. Used only when the phone's libghostty version
       matches the daemon's, negotiated in the attach request.
2. **Live bytes**, relayed verbatim after the prelude, at the exact mirror
   position the prelude was cut from. Mirror and phone therefore stay
   byte-identical.
3. **More history on demand.** When local scroll reaches the top of the trimmed
   history, the phone asks for more. The daemon answers with a larger prelude
   (twice N, then the full mirror) at the current stream position. The phone
   swaps its terminal for the new one, keeping the same offset from the bottom.
   The swap is one frame and needs no reattach. A per-page `format` read
   (`area.history`) remains available, but prepending rows into a live
   libghostty terminal is not supported, so a swap is the honest operation.
4. **Backpressure.** The phone's outbound queue is bounded. On overflow the
   daemon drops the queue and sends a fresh prelude from the mirror (resync in
   place). `lagged_resync` reattaches disappear.
5. **Compression (2.8.0-beta.6).** With `compress=zstd` in the attach query
   the daemon says `"compression":"zstd"` in `ready`; every binary frame after
   it is one flushed chunk of a single zstd stream (level 3) per connection,
   snapshots included. A one-byte frame is raw: a compressed chunk is never
   one byte, and zstd loses its match history after a flushed one-byte block.
   Measured on recorded live streams (bytes on the wire incl. WebSocket
   headers, share of raw):

   | Stream | per-frame zlib ≥1 KB | zlib stream | zstd-3 stream |
   |---|---|---|---|
   | Codex answer (927 frames, 890 KB) | 49.2% | 29.1% | 12.0% |
   | Claude Code answer (93 frames) | 53.8% | 14.1% | 13.3% |
   | Shell session (`top`, `ls`, `git log`) | 27.3% | 20.6% | 8.6% |

   Worst frame 0.6 ms to compress. The OMP snapshot: zlib-1 99 KB in 10 ms,
   zstd-3 52 KB in 2 ms. Queued output is merged before compressing (never
   waited for).
6. **Images beside the snapshot.** A cut keeps only images visible in the
   viewport (the render state's drawn images, which covers virtual
   placements, plus direct placements overlapping the viewport); images only
   in scrollback are deleted on the copy and unplaced ones go to the storage
   limit. With `images=webp` too, visible images are lifted: a Kitty
   root-frame edit (`a=f,r=1,X=1`, zlib zeros) blanks their pixels and keeps
   their placements (a re-transmit deletes placements; the default frame
   edit alpha-blends, so `X=1`). The snapshot is followed by
   `{"type":"images","items":[{"id","hash","width","height"}]}`; the phone
   fills cached hashes and sends `images_want` for the rest; each answer is
   `{"type":"image",...,"format","bytes"}` and one frame with a WebP (q80) or
   the program's original PNG, whichever is smaller. Measured (wire bytes):

   | Image | RGBA | zstd of pixels | original PNG | WebP q80 |
   |---|---|---|---|---|
   | Photo 800x450 | 1.44 MB | 755 KB | 420 KB | 14 KB |
   | Photo 480x270 | 518 KB | — | 168 KB | 7.6 KB |
   | UI screenshot 360x800 | 1.15 MB | 54 KB | 74 KB | 14 KB |
   | UI screenshot 300 wide | 162 KB | — | 21 KB | 4.0 KB |

   The daemon's libghostty gets a PNG decoder (`png` crate) and files each
   original by the hash of its pixels; without a decoder Kitty `f=100`
   images never reached the mirror.
7. **Reconnect.** A phone reconnect within the mirror's lifetime is served
   instantly from the mirror. Mirrors live while a phone views the block, plus
   a TTL (default 10 min), and are then closed. The daemon-to-Rex side uses
   RESUME, which needs the same principal; the daemon is the principal.

## Input

- Keys go to `block.event key` with semantic fields (`key`, `mods`,
  `consumed_mods`, `text`, `unshifted_codepoint`, `composing`, `action`).
  Rex encodes them for the program's live modes: DECCKM, Kitty keyboard,
  modifyOtherKeys and win32 input.
- Text, paste and committed IME text go to `block.event paste`. Bracketed paste
  and newline handling are decided by the server. The `AgentMatrix` paste table
  does not apply.
- Mouse and wheel go to `block.event mouse` / `wheel` with cell coordinates.
  They are forwarded only when the program enabled mouse reporting; the server
  decides.
- Ordering: `block.event` is an ordered method on the daemon's control
  connection. The existing pending-input queue and flush-before-teardown still
  apply phone-side.

## Scrolling

- Primary screen: local scrolling in the phone's libghostty viewport over the
  received history. There are no round trips, no host offset, no coupling with
  the desktop's view, and no fling caps. `scrollRoutingFor`, `host_scroll` and
  the scroll half of `AgentMatrix` are not used for Rex panes.
- Alternate screen with mouse reporting: wheel events go to the server
  (`block.event wheel`).
- Alternate screen without mouse reporting (`less` and similar): Rex does not
  translate the wheel (measured). The phone applies alternate-scroll (DEC 1007)
  semantics itself and sends arrow *key events*, which the engine already gates
  on 1007.
- Full-screen agent TUIs are the hard case, covered in the next section.

## Full-screen TUIs: closed-loop scrolling

The agents we fought with (Pi, OMP, OpenCode, Codex, Claude Code, Gemini and
the other `AgentMatrix` entries) keep their transcript inside the app. Rex does
not change that: the alternate screen has no scrollback, and the server has no
history to give us. What Rex does change is that the phone's terminal is a
**cell-exact copy of the server's screen**. It is no longer a re-rendered
frame. So the phone can observe what each scroll input actually did, instead
of predicting it from a hand-measured table. `AgentMatrix` was open loop:
route and stride guessed per `--kind`, 19 of 24 entries "low confidence". This
replaces it with a loop.

### 1. Capability from modes, not names

The engine's live modes say which channels the app *can* receive:

- `alt screen` (1049/47);
- mouse reporting (1000/1002/1003) and its encoding (1006 SGR, 1016 SGR-pixels);
- alternate scroll (1007);
- Kitty keyboard flags.

The channels are wheel events, page keys, arrow keys and app keys. Modes do not
say which channel moves the transcript, or by how much; step 2 measures that.

### 2. Shift detector: what did that input do?

Keep a hash of every row of the screen (cells plus style). After a scroll input,
find the vertical shift `k` and the band `[top, bottom)` where
`row_now[i] == row_before[i + k]` holds for the longest run.

- The band is the app's scrolling viewport. Header, input box and status line
  are the rows outside it.
- `k` is rows moved; 0 means the channel did nothing.
- This works on cells, not pixels, so a shift is exact.

The pre-2.0 runtime probe failed because it misread repaints. Two guards
address that:

- **Measure only when the app is quiet.** Use OSC 7501 `idle`/`done`/`blocked`,
  or no output for 150 ms. Herdr never gave us status; Rex does.
- **Require agreement.** A channel and stride are accepted after two consistent
  observations. A streaming repaint cannot produce a consistent band shift
  twice.

### 3. Learn the channel and stride once, share it

- **First scroll in an unknown app.** Try the channels the modes allow, in
  order:
  1. one wheel notch, if mouse reporting is on;
  2. one PgUp;
  3. one Up, under 1007 or as an app key.

  Keep the first channel that moves the band, and record rows per input.
- **Storage.**
  - Profiles are keyed by the foreground process from `process_changed`:
    `name` and `path`, plus a version if the binary reports one.
  - They are stored in the daemon, so every device and session benefits.
  - A profile is re-verified silently: any scroll whose observed `k` disagrees
    with it twice triggers a re-learn, which covers config changes such as
    OpenCode's `scroll.speed`.
- **Seed.** Current `AgentMatrix` values seed the first try (the prior), so a
  known agent scrolls correctly from the first gesture.

### 4. Optimistic scrolling: the finger never waits for the network

The detector also gives the band, so the phone can scroll *the pixels of that
band* immediately under the finger, the way mosh predicts echo.

- Rows that are already known slide in at once.
- Unknown rows show the background until the app's frame arrives. Then the
  detector reports the true shift, and the visual offset snaps to the remaining
  delta. If predicted and actual agree there is no visible correction; if the
  app ignored the input, the band springs back.
- Header and input box stay fixed, because they are outside the band.
- Frames are presented on synchronized-output (2026) boundaries only, so a
  redraw split across network chunks never tears.

### 5. Flow-controlled fling

- Fling physics run on the phone and emit inputs at the learned stride.
- At most one viewport of *unobserved* inputs may be in flight: sent but not
  yet seen as a band shift. That window caps overshoot and stops a fling from
  queueing thousands of notches. The 9k-row OMP fling that jumped to the top
  cannot happen.
- When the user lifts and the window drains, the result is exactly where the
  app is. There is no carryover arithmetic.

### 6. Harvested transcript: local scroll after one pass

Every band shift exposes rows that leave the band, and the phone records them
in order. That builds a local copy of the TUI's transcript, keyed to the band.

- Scrolling back over harvested rows is local and runs at display rate; inputs
  still go to the app so its state follows.
- Selection and copy work across the whole harvested transcript, not only the
  visible screen.
- The harvest is invalidated by any change inside the band that is not a
  shift: new output, or a resize. It is then rebuilt lazily.

### 7. No resize thrash

The size rules above matter most for TUIs, because every SIGWINCH makes them
replay their whole transcript:

- viewing never resizes, because the phone renders the owner's grid;
- the keyboard resizes once per open or close, after the height settles
  (pre1 never resized for it; the top rows hid behind the keyboard);
- an attach never resizes from its query, and each pane opens one stream;
- ownership changes only on interaction.

### 8. Inline modes where the agent offers them

An agent that renders on the primary screen puts its history in real
scrollback, and everything above applies without any of it: scrolling is fully
local. Where an agent has an inline or no-alt-screen option, the docs recommend
it. The daemon does not edit agent configs.

## Size: owner model

Rex applies the owner's size; other viewers render the owner's grid.

- **Opening a pane** sends `session.own_block request`. If nobody owns it, the
  phone's size applies. If a desktop owns it, the phone renders the owner's
  grid: fit to width, with horizontal pan if needed. A small chip shows "sized
  by <client label>".
- **Interacting** (the first key, paste or tap-to-type) takes ownership
  (`take`). This matches Rex's own clients: the device you use owns the size.
  A "Fit to phone" action takes ownership explicitly.
- **Leaving** (background, screen off, pane switch) sends
  `session.disown_block`. Ownership returns to the previous claimant, and the
  server restores that client's size. The viewport-restore machinery goes
  away.
- **The keyboard resizes the PTY once it settles**, to the rows above it, as a
  local terminal would. Leaving the size alone (pre1) hid the top rows behind
  the keyboard; the view pans to the cursor row until the new grid arrives.
- **Font size** changes resize only while the phone owns the block, coalesced
  as today.

## Coexistence with Herdr

- The daemon gets `--backend rex` beside `tui` and `core`, and reports it in
  `/v1/health` as capability flags: `scroll: local`, `size: owner`,
  `input: semantic`, `status: osc7501`, `history: paged`.
- The app switches behaviour on these flags, not on backend names. Herdr code
  paths stay as they are.
- IDs are Rex UUIDs (`block:…`). They are globally unique, which removes the
  cross-host id reuse that generations currently guard against; the
  generations stay anyway.

## Removed or not, compared with the issue catalog

**Removed for Rex panes:**
- scroll routing and probes;
- host scroll coalescing and fling caps;
- prelude reconstruction;
- the 1.5 s attach wait;
- the NDJSON controller;
- the viewport restore;
- SIGWINCH on the IME;
- the paste table;
- read-by-focus;
- per-pane resubscription and the drift reconcile.

**Replaced by measurement instead of a table:** the per-app scroll channel and
stride, learned in closed loop and shared through the daemon.

**Kept (not backend problems):**
- input queued during disconnects;
- the Android IME and the CJK panel;
- notification ordering on the phone;
- generations;
- SSH.

## Validation spikes, before any app code

Each spike has a pass condition. All run against a private Rex server
(temporary `HOME`/`XDG_*` directories, short `REX_RUNTIME_DIR`,
`--restore=false`).

| # | Question | Pass |
|---|---|---|
| S1 | VT prelude fidelity: formatter with all extras, over primary history plus the alt screen, fed into a fresh terminal | Cell-for-cell equal to the decoded snapshot (screen, cursor, modes, palette) in shell, `less`, `vim`, Claude Code |
| S2 | Trimmed GHOSTSNP: decode into a terminal with a smaller scrollback cap, then encode | Phone-side decode equals the mirror's last N rows plus the screen |
| S3 | Stream-position cut: prelude from the mirror at byte offset X, then live bytes from X | Phone and mirror equal after 10 MB of random output |
| S4 | Backpressure: daemon drains while the phone stalls 60 s | Another Rex client keeps receiving output; the phone resyncs with one prelude |
| S5 | Owner flow: `request` / `take` / `disown`, with a second API client standing in for a desktop | Sizes follow the table above; the desktop's size comes back after `disown` |
| S6 | Status: Claude Code, Codex and OpenCode in Rex blocks | `working → blocked → done` events with no hook installed; list which agents need `rex skill` |
| S7 | Semantic input: keys in vim, Kitty-keyboard apps, Japanese paste, wheel in Claude Code and `less` | Same bytes the native Rex clients produce (`mouselog`-style capture) |
| S8 | Rex restart: `instance_id` change, session restore | Daemon emits `snapshot.required`; mirrors close; the phone re-attaches cleanly |
| T1 | Shift detector on recorded Rex streams of Pi, OMP, OpenCode, Codex, Claude Code and Gemini (idle and streaming) | Band and `k` exact on every idle scroll; no accepted profile from streaming repaints |
| T2 | Channel and stride learning with no seed | Learns the same route and stride `AgentMatrix` records for Pi (wheel, 2), OpenCode (wheel, 3) and Codex (wheel, 1), and a working channel for the PAGE_KEY entries |
| T3 | Optimistic band scroll over a 100 ms RTT link | Finger-to-pixel at display rate; no visible correction when the profile is right |
| T4 | Flow-controlled fling over a 9k-row transcript | Never more than one viewport of unobserved inputs; stops where the app is |
| T5 | Harvest | Scrolling back over harvested rows matches the app's own redraw cell for cell |

## Testing

- **Daemon:**
  - recorded Rex fixtures (control JSON, GHOSTSNP plus VT captures) for the
    fold, the diff and the APC parser;
  - property tests for S3 (mirror and prelude equality);
  - the libghostty-vt host static library is built from the same signed 1.1.0
    tarball as the Android ABIs.
- **Wire:** `tools/rex-smoke.sh` owns a private Rex server and a Rex-only
  daemon and checks compression, echo, history re-cut, resize and side
  images over the protocol.
- **Device:** live Rex panes only through a Rex-only daemon on its own port
  (AGENTS.md).

## Implementation status (2.8.0-beta.6)

Shipped:

- Daemon `--backend rex` / `--rex-socket`, or per request with
  `X-Herdr-Backend: rex` (the hub starts on the first Rex request, so a Rex
  server started after the daemon is picked up). Sessions, windows and blocks
  map to workspaces, tabs and panes; create, rename, close and reorder work.
- Event stream with its own sequencer; structural bursts coalesce into one
  `snapshot.required` (80 ms); OSC 7501 records drive pane status; read-ack is
  a daemon-side read mark, focus never moves; one refetch per lost hub link.
- Terminal bridge: libghostty mirror in the daemon (static libghostty-vt 1.1.0
  for x86_64 and aarch64 Linux, with a PNG decoder) with 64 MiB of Kitty
  images per screen, trimmed snapshot prelude (150 rows; the smallest
  page-aligned trim that keeps at least the rows asked for, found by peeling
  pages off an image-free copy), only visible images, zstd stream
  compression, visible images sent beside the snapshot as WebP or their
  original PNG, history requests re-cut from the mirror, backpressure re-cut that keeps the rows the phone already has. Size
  frame before every snapshot. No resize from the attach query.
- Ownership: `request` on view, `take` on first input, `disown` on leave. Rex
  keeps the claimant stack, so a desktop releasing hands the size back to the
  phone without a reclaim.
- App: Rex (beta) backend choice; snapshot replace; local scrollback with a
  history ladder (150 → 1000 → 4000 → 16000 → all); zstd decoder (JNI,
  vendored 1.5.7); side images from a day-long disk cache; AUTO scroll routing from the
  engine's modes (`less` scrolls 1:1 with the finger; programs that own their
  scrolling fling up to two screens and send one wheel notch per finger row,
  corrected per agent from what the program moved: a lower bound mid-gesture,
  the exact stride when the gesture settles; Codex tracks 1:1, OpenCode lands
  on the nearest multiple of three); remote grid rendering; the keyboard
  resizes the PTY to the visible rows and the view pans to keep the cursor
  row visible while it settles; a remote grid wider than the view (another
  client owns it) is drawn scaled to fit.

Measured on the API 37 emulator against a private Rex server: snapshot cut
24-47 ms for 3279-3654 history rows (28-31 KB); 8000-row request kept 15604
rows (121 KB) in 45 ms; echo round trip about 42 ms. Live OMP pane: attach
snapshot 19.5 MB (18.4 MB Kitty images, 54 KB text) before the image budget,
1.6-1.8 MB after. beta.6: OMP cut 167 ms (was about 700 ms), 248 KB raw
(its 8 MB of images were no longer on screen), 23 KB on the wire; a 1000-row
history re-cut of a shell pane 896 B on the wire.

Not yet: the closed-loop TUI pieces beyond AUTO routing and the learned
wheel stride (optimistic scroll, flow-controlled fling, harvested
transcript), the "sized by" chip and horizontal pan, inline agent modes.

