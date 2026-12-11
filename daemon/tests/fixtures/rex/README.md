# Rex fixture corpus

Raw Rex wire traces recorded from a private, throwaway server. Control protocol
`rex.control.v1`, data protocol `rex.data.terminal.v1`.

| Item | Value |
| --- | --- |
| Rex version | `rex 1.0.2-preview.3`, commit `b74a3a36ea94fa14b30a6891bec2f6f7016a647d`, built `2026-12-10T20:45:06Z` |
| API revision | 41 (server supports 0 to 41) |
| Recorded | 2026-12-11 |
| Server | `rex server run --restore=false`, temp HOME/XDG dirs and temp runtime dir, stopped with `server stop --discard` afterwards |

## Scenario → files

Every scenario has `<name>.control.jsonl` (each received control message, raw, one JSON per line, in arrival order, welcome first) and `<name>.md`. Terminal scenarios also have `<name>.data.bin` (every binary frame after the WELCOME, concatenated) and `<name>.data.welcome.hex` (the 32-byte WELCOME).

| # | Scenario | Files | Notes |
| --- | --- | --- | --- |
| 1 | `create_session` | `.control.jsonl`, `.data.bin`, `.data.welcome.hex`, `.md` | `block_created` is not delivered: the control connection attaches after creation. |
| 2 | `split_and_close` | same four | A split without an owner sends no `size_changed` and no extra resize APC. |
| 3 | `new_window_rename_move_close` | `.control.jsonl`, `.data.bin`, `.data.welcome.hex`, `.md` | `window_created`, `window_label_changed`, `window_closed`. |
| 4 | `rename_session_close_session` | same four | Data socket closes with 4000 `block closed`. |
| 5 | `shell_seq_5000` | same four | Data stream after `seq 1 5000`. |
| 6 | `less_alt_screen` | same four, plus `.data.open.bin` | `.data.open.bin` is the stream while `less` is open; `.data.bin` is after `q`. |
| 7 | `vim_alt_screen` | same four, plus `.data.open.bin` | `vim` is not installed; `vim.tiny -u NONE` was run. `.data.open.bin` is taken with vim open. |
| 8 | `resize_owner` | `.control.jsonl` (client A), `.control.B.jsonl` (client B), `.data.bin`, `.data.welcome.hex`, `.md` | Data stream is A's connection; it carries 3 resize APCs. |
| 9 | `child_exit` | same four | `child_exited` event, `child_exited` APC, data closes 4000. |
| 10 | `osc7501_statuses` | same four | Program status: working, blocked (permission, `Approve?`), done, error (`Failed`), clear. |
| 11 | `osc133_prompt_clears_working` | same four | `program_status_removed` with reason `prompt`. |
| 12 | `bell_and_desktop_notification` | same four | `bell`, two `desktop_notification` events (OSC 9 and OSC 777). |
| 13 | `title_and_pwd` | same four | `title_changed`; `pwd_changed` came from the explicit OSC 7. |
| 14 | `input_events` | same four | `block.event` key/paste/mouse/wheel; `cat -v` output is in the data stream. |
| 15 | `process_changed` | same four | `sleep 30`, then Ctrl-C. |
| 16 | `large_burst` | `.control.jsonl`, `.data.bin` (truncated), `.data.welcome.hex`, `.md` | Full stream was 1,490,869 bytes; `.data.bin` keeps the first 1 MiB (1,048,576 bytes). |
| 17 | `resume` | same four, plus `.data.resume-welcome.hex` | `.data.bin` is the first part plus the resumed part, 17,412 bytes; `.data.welcome.hex` is the first WELCOME. |

## Method

- Client: `rexc.py` from the probe scratchpad with `SOCK` pointed at the private server socket. The recorder asserts that the socket path starts with `/tmp/rexf.`.
- Each scenario opens a control connection with `hello` (`api_revision` 41) and `session.bootstrap` with `event_scope: all` before any action.
- Shell blocks use the default shell with `options: {"cwd": "/"}`.
- The resize APC nonce is taken from WELCOME bytes 24..31.
- `reconnect_token` values in control logs are replaced with `<redacted>`, following the spec's rule to never log a token. `data.welcome.hex` keeps the raw WELCOME bytes, which include the data reconnect token of a server that was stopped and discarded.

## Deviations and findings

1. **`resume` needs an exact count.** A close frame (status 1000) ends the stream, so the first attempt used `transport.abort()` instead. Reading for 1 s and then dropping was REJECTed (`0x82`) because the server counted bytes that were still in flight and unread. The recorded run pauses output with Ctrl-S (0x13), drains until quiet, counts the bytes read, aborts the transport, sends RESUME with that count (accepted, WELCOME `0x81`, same nonce), then resumes output with Ctrl-Q (0x11). The combined stream has 1500 `line N` rows, each present once, with no gap.
2. **`vim` is not installed.** The first attempt ran `vim -u NONE`, which failed with `command not found` (exit 127). The recorded run uses `vim.tiny -u NONE`, which emits `ESC[?1049h` and `ESC[?1049l`.
3. **OSC 7501 format.** The spec in `llms-rev41.txt` names the `program_status` method but not the sequence syntax. The syntax came from the Program Status docs in the probe transcripts (`OSC 7501 ; pairs ST`, `state=clear` for clear).
4. **Mouse and wheel payloads are not in the spec.** `block.event` with `type: mouse` or `wheel` was accepted with payload `{}`, but `cat -v` showed no bytes for either. The real payload shape remains unmeasured.
5. **Key payload shape.** `block.event` with `type: key` took the bare key object (the `client.key` shape) with no wrapper; the recorder retries a wrapped `{key: ...}` form if refused.
6. **Terminal size.** A split does not resize the pty without an owner. Resize APCs and `size_changed` appear only for `com.superlogical.terminal.resize` or owner changes.
7. **Expected error in one log.** `rename_session_close_session.control.jsonl` has one `session_not_found` response. It comes from the recorder's post-scenario cleanup `session.destroy`, which ran after the session was already destroyed.
