# v2.7.0

Motion release on top of v2.6.0. No terminal protocol, scroll, IME, connection
or state-contract change.

- **Sliding selection pill.** Workspace, tab and pane rails share one pill
  that slides to the selected chip on the M3 Expressive spatial springs,
  stretching toward the target and settling. It tracks scrolling in the same
  frame, glides with reorders, stays under a dragged chip, and the selected
  chip is scrolled into view.
- **Shared-axis pane switch.** The leaving pane slides out and dims while the
  new one attaches; the new pane slides in from the side of its chip as soon
  as it has painted. The "Opening …" line no longer flashes on every switch
  (it appears only after 600ms).
- **Home -> Terminal container transform.** The tapped tab chip flies from
  its card into the terminal's tab rail and becomes the selection pill;
  Home recedes and the terminal fades in, its first pane once painted. Back
  reverses the depth, and the bottom bar slides away.
- **Workspace switch** slides the whole tab row with the terminal.
- Chip labels cross-fade their colour with the pill.
- The leaving frame is recorded as a `Picture` (no full-screen bitmap copy on
  the tap frame).
- Startup baseline profile regenerated on this source.

Verification: `tools/check.sh`, lint, connected Home 5 / Settings 3 /
Terminal 20 / terminal-ghostty 7 (0 failures), `tools/ci.sh` 23/23 with the
live session unchanged; signed R8 release exercised on an API 37 emulator.

Assets: `arm64-v8a` APK, `armeabi-v7a` APK, Linux x86_64 daemon tarball and
SHA-256, `install.sh`.
