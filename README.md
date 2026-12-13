# Herdr Mobile

Android client for watching and operating [Herdr](https://herdr.dev) terminal workspaces —
coding agents, tmux sessions and tabs — from a phone.

> **Home for semantic overview; Terminal for deep interaction only when needed.**

Herdr on Linux is the single source of truth. This app never reimplements session state:
it shows state, opens a terminal stream only on demand, and sends input back.

**Latest release:** [v3.0.1](https://github.com/nico2525nn/herdr-mobile/releases/tag/v3.0.1) —
Rex backend (beta), compressed terminal streams, in-app daemon update.

## Screenshots

| Home | Terminal | Settings |
|:---:|:---:|:---:|
| <img src="docs/images/ui-redesign/after/ga-home-dark.png" width="280" alt="Home: workspace cards with tabs and agent status"> | <img src="docs/images/ui-redesign/after/ga-terminal-keys-dark.png" width="280" alt="Terminal with extra keys and CJK input page"> | <img src="docs/images/ui-redesign/after/nav-settings-dark.png" width="280" alt="Appearance, connection and terminal settings"> |

Light, Dark and Midnight are supported; Dynamic color can be enabled in
Settings. With Dynamic color off, the app keeps a single lavender accent
outside the terminal, and the Terminal chrome follows the selected terminal
scheme.

## Data use

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/traffic-dark.svg">
  <img src="docs/images/traffic-light.svg" width="680" alt="Bytes received for the same terminal output over SSH: Herdr Mobile 3.0 needs 10-19% of plain SSH">
</picture>

A terminal stream opens only for the pane on screen, so real use costs less still.

## Highlights

- **Semantic first.** Workspaces, tabs, panes and agent status come from
  `/v1/snapshot` and `/v1/events`; a terminal stream opens only for the visible
  pane.
- **M3 Expressive.** Material3 1.5.0 with the expressive motion scheme, the
  8-step shape scale, segmented Settings groups, an 80dp bottom bar and
  press-morphing controls.
- **Herdr palette.** Catppuccin Mocha/Latte neutrals and one lavender accent,
  with the status dots and terminal chrome kept in the same family.
- **Accessible.** Light status dots meet WCAG 3:1 on the app surfaces, the
  reconnecting list stays at full contrast, profile tiles are fully tappable,
  and the Keys/Input switch is announced as tabs.
- **One signed APK per ABI.** Releases carry arm64-v8a and armeabi-v7a APKs,
  the daemon tarball, its SHA-256 and `install.sh`.

## Modules

```text
app/                 shell: nav, DI, DataStore+Keystore settings, notifications relay
core-model/          shared model + wire DTOs + SnapshotReducer (+tests)
core-network/        OkHttp REST/WS, HerdrClient reconnect + seq-gap policy
core-designsystem/   M3 Expressive theme, Herdr palette, status tokens, shared chrome
feature-home/        semantic overview: workspace cards, peer tab chips
feature-terminal/    rails + terminal surface + extra-keys/CJK bottom panel
feature-settings/    segmented settings (appearance/connection/terminal/notifications)
terminal-ghostty/    libghostty-vt 1.1.0 JNI, Android view/session, key + scroll handling
connection-ssh/      JSch tunnel provider (key auth, host-key verification, port forward)
connection-direct/   tailnet/LAN direct provider
notifications/       channels + semantic filters + deep-link intents
baselineprofile/     macrobenchmark generator for the committed startup profile
testing/             shared test fakes (test-only)
daemon/              Rust bridge: Herdr socket -> /v1 HTTP+WS (see daemon/README.md)
```

## Toolchain

AGP 9.5.1 (built-in Kotlin), Gradle 9.8.1, Kotlin 2.2.21, Compose BOM
2026.09.00, Material3 1.5.0. Compile/target SDK 37, min SDK 26, JDK 21 for the
build.

## Daemon

```bash
cd daemon && cargo build --release
./target/release/herdr-mobile-daemon --bind 127.0.0.1:8765
```

Full install, token, systemd and API docs: [`daemon/README.md`](daemon/README.md).

## Install the daemon

On the host that runs Herdr:

```bash
curl -fsSL https://raw.githubusercontent.com/nico2525nn/herdr-mobile/main/install.sh | sh
```

The installer downloads the matching GitHub release binary (or builds from the
tag when no prebuilt asset exists), installs it under `~/.local/bin`, and enables
a user systemd unit on `127.0.0.1:8765`. Options: `HERDR_MOBILE_VERSION`,
`HERDR_MOBILE_PREFIX`, `HERDR_MOBILE_NO_SERVICE=1`, `HERDR_MOBILE_TOKEN`.
SSH tunneling remains the recommended phone -> daemon path.

## App development (emulator)

Prerequisites: Android SDK 37, JDK 21, KVM, and an API 37 AVD.

```bash
./gradlew :app:assembleDebug --offline
adb reverse tcp:8766 tcp:8765   # debug Direct URL

./gradlew test --offline        # JVM tests
tools/check.sh                  # JVM + native + JNI + Rust tests
SERIAL=emulator-5554 tools/ci.sh # isolated device smoke; private Herdr session
```

The daemon runs on the host. Debug builds default Direct to
`http://127.0.0.1:8766`; the `adb reverse` above lets the emulator reach the
host daemon. Release Direct defaults to `127.0.0.1:8765`. Release builds use
the SSH tunnel by default (loopback forward); the daemon speaks plain HTTP by
design and there is no TLS terminator yet, so Direct-over-https is not
currently available.

`tools/ci.sh` creates a throwaway `herdr-ci` session and daemon, refuses to
touch the live session, and verifies that the live workspace/focus signature
did not change. Use it instead of pointing `tools/smoke.sh` at the default
daemon.

## Release APK

```bash
export HERDR_RELEASE_KEYSTORE_PASSWORD=$(cat ~/.config/herdr-mobile/keystore.password)
VERSION=2.6.0
mkdir -p build/release

# Default arm64 artifact; copy it before the next build overwrites the output.
./gradlew :app:assembleRelease -PrequireSigning --offline
cp app/build/outputs/apk/release/app-release.apk \
  build/release/herdr-mobile-$VERSION-arm64-v8a.apk

# 32-bit device artifact.
./gradlew :app:assembleRelease -PrequireSigning -Pabi=armeabi-v7a --offline
cp app/build/outputs/apk/release/app-release.apk \
  build/release/herdr-mobile-$VERSION-armeabi-v7a.apk

APKSIGNER=$(ls -d ~/Android/Sdk/build-tools/* | sort -V | tail -1)/apksigner
"$APKSIGNER" verify --print-certs \
  build/release/herdr-mobile-$VERSION-arm64-v8a.apk

bash tools/package-daemon.sh build/release/herdr-mobile-daemon-linux-x86_64.tar.gz
```

`-PrequireSigning` fails the build instead of silently producing an unsigned
APK. Production releases use `~/.config/herdr-mobile/release.keystore`, never the
debug key. Attach one signed APK per ABI; never a universal APK.

Full checklist (tag before build, checksum, installer, `gh release create`):
[docs/release.md](docs/release.md).

## Protocol (v1)

- `GET /v1/health /v1/snapshot /v1/workspaces /v1/panes`
- `WS /v1/events` — `stream.ready` then strictly increasing `seq` semantic events;
  any gap or `snapshot.required` forces a snapshot refetch, never a patch.
- `WS /v1/terminal/{paneId}` — binary frames are raw ANSI/input bytes both ways;
  JSON text frames carry `ready`/`closed`/`error` and `resize`/`scroll`/`mouse`/`release`.
  `scroll` is `{"direction":"up"|"down","lines":N}` in ROWS; panes with host
  scrollback move by absolute `pane.scroll` offset, the rest convert to whole pages.
- `POST /v1/pane/{id}/input|interrupt|resize`, `/v1/agent/report`, `/v1/tab`

## Security

- Private keys and bearer tokens live in the Android Keystore (AES-256-GCM), referenced
  by alias from DataStore profiles. Raw secrets never appear in UI or logs.
- Host keys are verified; unknown keys never pass silently.
- The daemon binds loopback by default and refuses remote binds without an explicit flag.
- Terminal content and tokens are never logged on either side.

## Status

v3.0.1 is the current stable release: the Rex backend (beta), zstd-compressed
Rex streams with on-screen images sent as WebP and cached for a day, and
daemon updates from Settings; 3.0.1 shows link trouble as a pill over the
terminal. See [CHANGELOG.md](CHANGELOG.md). The English-UI design screenshots are in
[docs/images/ui-redesign/after](docs/images/ui-redesign/after).
