# v2.6.0: UI redesign — Herdr palette + M3 Expressive

A UI/theme release. No terminal protocol, scroll, IME, connection or
state-contract changes.

## Highlights

- **One palette family.** Home and Settings use Catppuccin Mocha / Latte
  neutrals and a single lavender accent — the family the Herdr TUI status
  colours already came from — instead of Material's baseline purple neutrals.
  Light primary is `#3F51C7` (5.4:1 on its surfaces). Midnight keeps a black
  page and gives containers one near-black step, so cards, menus and dialogs
  group by fill instead of doubled hairlines.
- **Terminal chrome follows the terminal.** Rails, the status row, keys, menus
  and dialogs on the Terminal screen derive from the selected terminal scheme.
  A Light app around a dark terminal no longer shows a black slab in a pale
  frame.
- **M3 Expressive.** Expressive motion, the 8-step shape scale,
  `ShortNavigationBar`, segmented Settings groups, `LoadingIndicator`, and
  press-morphing buttons — applied to existing elements, not new ones.
- **Subtraction.** No new screens, settings or navigation. Removed the
  workspace chevron, per-row dividers, the key outline grid and per-theme
  special cases.
- **Accessibility.** Light `working`, `idle` and `unknown` status dots were
  darkened to meet WCAG's 3:1 non-text contrast on the light page, card and
  chip surfaces. The change is dot-only; Dark values remain the Herdr TUI
  palette. A reconnecting Home keeps its list at full contrast (the header
  says it is reconnecting), the reorder handle meets contrast on Midnight, and
  the Keys/Input switch is announced as tabs.
- **A roomier bottom bar.** Home/Settings navigation is 80dp tall (was 64dp).
- **Softer, consistent corners.** Key caps, tab chips and the CJK field follow
  Material3's small square button: 12dp at rest, 8dp pressed; a latched
  CTRL/ALT and the selected rail chip are pills.

## Behavior changes

- Host-profile tiles activate on a full-tile tap; the radio remains the
  explicit control.

## Screenshots (before / after)

![Home · Dark](https://github.com/nico2525nn/herdr-mobile/blob/v2.6.0/docs/images/ui-redesign/compare/home-dark.png?raw=true)

![Settings · Dark](https://github.com/nico2525nn/herdr-mobile/blob/v2.6.0/docs/images/ui-redesign/compare/settings-dark.png?raw=true)

![Terminal · Dark](https://github.com/nico2525nn/herdr-mobile/blob/v2.6.0/docs/images/ui-redesign/compare/terminal-dark.png?raw=true)

![Home · Light](https://github.com/nico2525nn/herdr-mobile/blob/v2.6.0/docs/images/ui-redesign/compare/home-light.png?raw=true)

![Terminal · Light app × dark terminal](https://github.com/nico2525nn/herdr-mobile/blob/v2.6.0/docs/images/ui-redesign/compare/terminal-light.png?raw=true)

![Home · Midnight](https://github.com/nico2525nn/herdr-mobile/blob/v2.6.0/docs/images/ui-redesign/compare/home-midnight.png?raw=true)

![Key caps and CTRL latch · pre1 → GA](https://github.com/nico2525nn/herdr-mobile/blob/v2.6.0/docs/images/ui-redesign/compare/ga-detail-keys.png?raw=true)

Full gallery: [Home / Settings / Terminal, light / dark / Midnight, dialogs, offline and large text](https://github.com/nico2525nn/herdr-mobile/tree/v2.6.0/docs/images/ui-redesign/compare).

## Verification

- `tools/check.sh`: JVM tests, native build, JNI symbols and 72 daemon tests.
- `./gradlew test`, `:app:lintDebug`, `assembleDebugAndroidTest`.
- Connected: Home 5, Settings 3, Terminal 20, terminal-ghostty 7 — 0 failures.
- `tools/ci.sh` on a clean API 37 AVD: 24/24 smoke checks, live session
  unchanged.
- Signed arm64-v8a and armeabi-v7a APKs, same certificate as v2.5.4, 23
  bundled license notices. arm64-v8a is 3,455,152 bytes (v2.5.4: 3,412,884;
  +42,268 / +1.24%); armeabi-v7a is 3,492,158 bytes.
- Daemon tarball SHA-256: `17706de49022047e1572562db65d479824cba65dc0d4be64d078b8bda983bfe1`.
- JVM contrast tests cover status dots and secondary text/handles on the Dark,
  Light and Midnight page, card and chip surfaces.
- Startup baseline profile regenerated against the new UI and merged into the
  release (new Material3/Home/Terminal paths; removed widgets dropped).

## Install

Download the APK for the device ABI. The daemon tarball, SHA-256 and
`install.sh` are attached for host updates.
