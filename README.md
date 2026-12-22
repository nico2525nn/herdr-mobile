# Herdr Mobile

Android client for watching and driving [Herdr](https://herdr.dev) workspaces (coding agents, shells, tabs) from a phone. Herdr on Linux stays the source of truth: Home shows status, and a terminal stream opens only for the pane on screen.

**Latest release:** [v3.0.2](https://github.com/nico2525nn/herdr-mobile/releases/latest)

| Home | Terminal | Settings |
|:---:|:---:|:---:|
| <img src="docs/images/ui-redesign/after/ga-home-dark.png" width="280" alt="Home: workspace cards with tabs and agent status"> | <img src="docs/images/ui-redesign/after/ga-terminal-keys-dark.png" width="280" alt="Terminal with extra keys and CJK input page"> | <img src="docs/images/ui-redesign/after/nav-settings-dark.png" width="280" alt="Appearance, connection and terminal settings"> |

## Data use

For the same terminal output over SSH, the phone receives 10–19% of the bytes plain SSH would send, depending on the workload.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/traffic-dark.svg">
  <img src="docs/images/traffic-light.svg" width="680" alt="Bytes received for the same terminal output over SSH: Herdr Mobile 3.0 needs 10-19% of plain SSH">
</picture>

## Setup

On the host that runs Herdr:

```bash
curl -fsSL https://raw.githubusercontent.com/nico2525nn/herdr-mobile/main/install.sh | sh
```

This installs the daemon to `~/.local/bin` and runs it as a systemd user service on `127.0.0.1:8765`. Then install the APK for your phone's ABI from the release and add an SSH profile in Settings; the app reaches the daemon through the SSH tunnel. Later daemon updates run from Settings. Options and API: [daemon/README.md](daemon/README.md).

## Security

Keys, passwords and tokens live in the Android Keystore. An unknown SSH host key must be approved before the app connects. The daemon binds loopback only unless told otherwise, and neither side logs terminal content or tokens.

## Development

```bash
tools/build-libghostty.sh        # once: build vendored libghostty-vt (not in git)
./gradlew :app:assembleDebug --offline
tools/check.sh                    # JVM tests, native build, JNI, cargo test, clippy
SERIAL=emulator-5556 tools/ci.sh  # isolated device smoke
```

Releases: [docs/release.md](docs/release.md). History: [CHANGELOG.md](CHANGELOG.md).
