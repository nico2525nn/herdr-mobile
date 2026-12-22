# herdr-mobile-daemon

Thin bridge between a running [Herdr](https://herdr.dev) server and the Herdr Mobile
Android client. Herdr stays the single source of truth: this daemon caches Herdr state only
to answer the phone quickly, and rebuilds everything from Herdr on every reconnect and on
every structural change.

## Install (release)

On the host that runs Herdr:

```bash
curl -fsSL https://raw.githubusercontent.com/nico2525nn/herdr-mobile/main/install.sh | sh
```

This installs `~/.local/bin/herdr-mobile-daemon`, writes/enables
`herdr-mobile-daemon.service` (loopback `127.0.0.1:8765`), and preserves an
existing unit. Environment overrides: `HERDR_MOBILE_VERSION`,
`HERDR_MOBILE_PREFIX`, `HERDR_MOBILE_NO_SERVICE=1`, `HERDR_MOBILE_TOKEN`.
A source build fallback requires `cargo`; on Linux it also builds libghostty-vt,
which takes several minutes. On other platforms the daemon has no Rex backend.

## Build

```bash
tools/build-libghostty.sh x86_64-linux-gnu   # once; aarch64-linux-gnu on ARM
cd daemon
cargo build --release
# binary: target/release/herdr-mobile-daemon
```

Without the library the build stops. `HERDR_MOBILE_WITHOUT_REX=1` builds a daemon
without the Rex backend on purpose.

No TLS in this binary by design: it speaks plain HTTP on loopback and is meant to sit
behind an SSH tunnel (recommended) or a tailnet.

## Run

```bash
./target/release/herdr-mobile-daemon --bind 127.0.0.1:8765
```

Options:

| Flag | Default | Meaning |
|---|---|---|
| `--bind <ADDR>` | `127.0.0.1:8765` | Listen address |
| `--allow-remote-bind` | off | Required to bind a non-loopback address |
| `--token <TOKEN>` | `$HERDR_MOBILE_TOKEN` | Bearer token; omit for loopback-only dev use |
| `--herdr-socket <PATH>` | `$HERDR_SOCKET_PATH` → `~/.config/herdr/herdr.sock` | Herdr Unix socket |
| `--herdr-bin <PATH>` | `herdr` on `PATH` | Herdr CLI used for terminal attach |
| `--print-token` | — | Print a fresh random token and exit |

Generate a token once and store it in the phone's secure storage (never in a file next
to the binary):

```bash
./target/release/herdr-mobile-daemon --print-token
# HERDR_MOBILE_TOKEN=<output> ./target/release/herdr-mobile-daemon
```

## Install as a systemd user unit

```ini
# ~/.config/systemd/user/herdr-mobile-daemon.service
[Unit]
Description=Herdr Mobile bridge daemon
After=network-online.target
Wants=network-online.target

[Service]
ExecStart=%h/path/to/herdr-mobile-daemon --bind 127.0.0.1:8765
Environment=HERDR_MOBILE_TOKEN=replace-with-print-token-output
Restart=always
RestartSec=2

[Install]
WantedBy=default.target
```

```bash
systemctl --user daemon-reload
systemctl --user enable --now herdr-mobile-daemon
systemctl --user status herdr-mobile-daemon
journalctl --user -u herdr-mobile-daemon -f
```

## Phone → daemon paths

SSH tunnel (recommended):

```text
Android (SSH key) → Linux sshd → 127.0.0.1:8765
```

Direct tailnet (bind the tailnet address explicitly):

```bash
./target/release/herdr-mobile-daemon --bind 100.x.y.z:8765 --allow-remote-bind --token <secret>
```

## API (all under `/v1`)

| Method | Path | Notes |
|---|---|---|
| `GET` | `/v1/health` | `ok` only when Herdr is reachable and primed |
| `GET` | `/v1/snapshot` | Full camelCase session snapshot; 503 while Herdr is down (cached data is not authoritative) |
| `GET` | `/v1/workspaces` | Workspaces with tabs |
| `GET` | `/v1/panes` | Flat pane list |
| `WS` | `/v1/events` | `stream.ready` then `seq`-ordered semantic events |
| `WS` | `/v1/terminal/{paneId}?cols=&rows=` | `ready` text frame, raw ANSI binary frames, `closed`/`error` |
| `POST` | `/v1/pane/{id}/input` | `{"encoding":"utf-8"\|"base64","text":"…"}` |
| `POST` | `/v1/pane/{id}/interrupt` | Sends `ctrl+c` |
| `POST` | `/v1/pane/{id}/resize` | `{"cols":n,"rows":n}` via a short-lived control child |
| `POST` | `/v1/pane/{id}/focus` | Focus/read-ack that exact pane |
| `POST` | `/v1/agent/report` | `{"paneId","status","agent","message?","source?"}` → `pane.report_agent` |
| `POST` | `/v1/tab` | `{"workspaceId","label?"}` → `{"ok":true,"tabId"}` |

Terminal socket client→daemon frames: binary = raw input bytes; text = `resize`, `scroll`,
`host_scroll`, `mouse`, `release` control records. Unknown text frames are ignored, never fatal.

`scroll` carries `{"direction":"up"|"down","lines":N}` with `N` counted in terminal
ROWS (not pages). Per backend:

- Herdr TUI + pane has host scrollback → absolute `pane.scroll {pane_id,
  offset_from_bottom}`, `target = clamp(current ± N, 0, max)`. The base offset is
  seeded from `pane.get` (cache fallback) and then kept from each response, so
  consecutive gestures accumulate exactly. A target equal to the current offset
  is skipped.
- Herdr TUI + no host scrollback, or the RPC fails → `terminal.scroll`
  `source=page_key` with `lines` = whole pages (`ceil(N / attach rows)`, min 1,
  capped at 3).
- herdr-core → PgUp/PgDn bytes, same rows→pages conversion with the attachment
  height.

The `/v1/snapshot` pane object exposes Herdr's scroll state when reported:
`"scroll":{"offsetFromBottom":N,"maxOffsetFromBottom":M,"viewportRows":R}`
(omitted otherwise).

Semantic event types: `stream.ready`, `snapshot.required`, `workspace.created|closed|
renamed|status_changed`, `tab.created|closed|renamed|status_changed`,
`pane.created|closed|status_changed|scroll_changed`. `seq` is global and strictly increasing; a gap means
the client must refetch `/v1/snapshot`. A refetch during a Herdr outage returns
503 `daemon_unavailable`, so the client keeps its last frame marked stale rather
than treating the pre-outage cache as fresh.

## Herdr subscription notes

Two behaviours discovered against Herdr 0.9.1 and encoded here:

- `pane.agent_status_changed` requires a concrete `pane_id`; the daemon subscribes
  per known pane and resubscribes with the fresh pane set after every structural change.
- High-frequency passive subscriptions (`pane.updated` etc.) flood the retained history
  and get slow readers disconnected, so the daemon subscribes narrowly (structure +
  renames + per-pane status) and heals the rest via snapshot refetch.
- The event-stream write half is kept open for the life of the subscription; dropping it
  half-closes the socket and Herdr hangs up.

## Logging

Event types and pane ids at `debug`; connection lifecycle at `info`. Bearer tokens and
terminal content are never logged. `RUST_LOG=herdr_mobile_daemon=debug` for subscribe
tracing.
