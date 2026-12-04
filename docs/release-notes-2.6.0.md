# v2.6.0: UI redesign — Herdr palette + M3 Expressive

UI/theme release. No terminal protocol, scroll, IME, connection or
state-contract changes.

- **Herdr palette.** Catppuccin Mocha/Latte neutrals and one lavender accent
  replace Material's baseline purple neutrals. Light, Dark and Midnight are
  supported; Dynamic color remains available in Settings.
- **M3 Expressive.** Expressive motion, the 8-step shape scale, segmented
  Settings groups, an 80dp bottom bar and press-morphing controls. No new
  screens, settings or navigation.
- **Terminal chrome follows the terminal.** Rails, the status row, keys, menus
  and dialogs derive from the selected terminal scheme, so a light app around
  a dark terminal is one surface.
- **Accessibility.** Light status dots meet WCAG 3:1; the reconnecting Home
  list stays at full contrast; the Midnight reorder handle is 6.83:1; the
  Keys/Input switch is announced as tabs. Host-profile tiles activate on a
  full-tile tap.
- **Corners.** Key caps, tab chips and the CJK field are 12dp at rest and 8dp
  pressed; a latched CTRL/ALT and the selected rail chip are pills.
- The startup baseline profile was regenerated against the new UI.

Verification: `tools/check.sh` (JVM, native, JNI, 72 daemon tests); lint;
connected Home 5 / Settings 3 / Terminal 20 / terminal-ghostty 7; isolated
smoke 24/24. The signed R8 release launched on x86_64.

arm64 APK **3,455,152 bytes** (v2.5.4: 3,412,884; +42,268 / +1.24%);
armeabi-v7a **3,492,158 bytes**. Same certificate, 23 license notices. Daemon
tarball SHA-256 `17706de49022047e1572562db65d479824cba65dc0d4be64d078b8bda983bfe1`.

Screenshots: [after gallery](https://github.com/nico2525nn/herdr-mobile/tree/v2.6.0/docs/images/ui-redesign/after).
Assets: arm64-v8a APK, armeabi-v7a APK, Linux x86_64 daemon tarball and
SHA-256, `install.sh`.
