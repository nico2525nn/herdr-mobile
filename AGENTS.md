# Repository Guidelines

Android client (Kotlin/Compose, vendored libghostty) plus a Rust daemon (`daemon/`) for [Herdr](https://herdr.dev) and Rex on a remote Linux host. Herdr stays the source of truth. Trust source, `docs/terminal-engine.md`, `docs/rex-backend-design.md` and `CHANGELOG.md` over comments and `docs/plan.md`.

## Non-negotiables

- **Never touch the user's live Herdr session.** Tests create workspaces with `{"focus": false}` and close them. Device smoke goes through `tools/ci.sh`, never `tools/smoke.sh` against the default daemon.
- **Never touch the live Rex server** (`rex.service`, `$XDG_RUNTIME_DIR/rex`). Use a private `rex server run --restore=false` with temp HOME/XDG dirs. If the user allows their live Rex panes, use a Rex-only daemon on its own port (`--backend rex --herdr-socket /nonexistent/h.sock --core-socket /nonexistent/c.sock`), never the service daemon on :8765.
- **Verify on a device**, and measure protocol behaviour before changing it (record it in `docs/` or `CHANGELOG.md`).
- **Releases:** one signed APK per ABI (never universal), plus the daemon tarball, its `.sha256` and `install.sh`. Every published build bumps `versionCode`. Pre-releases are `X.Y.Z-beta.N` / `-rc.N`. Tag before `tools/package-daemon.sh` so the daemon reports the right release.

## Invariants

- Events: fold only contiguous `seq`; any gap, structural event, `snapshot.required` or tick-hash mismatch refetches `/v1/snapshot`. `SessionSnapshot.statusHash` (Kotlin) and `status_hash_of` (Rust) stay byte-identical. `EventBus` is the only sequencer.
- Scroll routing follows the snapshot pane report (`scrollRoutingFor`), not the attach prelude. Read-ack uses `focusPane`, never `tab.focus`.
- Rex bridge: the mirror is always fed; forward-or-re-cut is decided under the same lock. With `compress=zstd` every binary frame after `ready` is a chunk of one stream: compress in the writer, in send order, never drop a compressed frame. One-byte frames stay raw. The phone's zstd and the daemon's `zstd-sys` stay on the same release.
- Kotlin DTOs and Rust models change in lockstep. `SettingsKeys` strings are on-disk names. Secrets live in the Android Keystore only.
- Manual DI in `AppContainer`, one app-wide `HerdrClient`. Use typed errors and `UiMessage`, never raw strings. Stale async work is dropped by generation.
- Never read `inputTick` in composition. Terminal engine calls are main-thread except `feedOutput`/`finish`.
- Never edit `terminal-ghostty/vendor/**`, `core-network/vendor/zstd/**`, generated baseline profiles, or `daemon/target/`. `core-model` stays pure JVM; `:testing` is test-only.

## Commands

```bash
tools/check.sh                    # JVM tests, native build, JNI symbols, cargo test, clippy -D warnings
SERIAL=emulator-5556 tools/ci.sh  # isolated device smoke (private Herdr session, daemon :8799)
tools/rex-smoke.sh                # Rex wire smoke (private Rex server, daemon :8798)
./gradlew :feature-terminal:connectedDebugAndroidTest   # also feature-home, feature-settings, terminal-ghostty

export HERDR_RELEASE_KEYSTORE_PASSWORD=$(cat ~/.config/herdr-mobile/keystore.password)
./gradlew :app:assembleRelease -PrequireSigning --offline                    # arm64-v8a
./gradlew :app:assembleRelease -PrequireSigning -Pabi=armeabi-v7a --offline
tools/package-daemon.sh
tools/deploy-daemon.sh            # service clone + systemd restart
```

Local builds use `--offline`. Before calling a task done: the narrow test, `tools/check.sh`, `tools/ci.sh` for device-facing changes, then `CHANGELOG.md`. Add a regression test for each bug fix where a seam exists.
