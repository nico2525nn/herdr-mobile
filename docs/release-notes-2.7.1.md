# v2.7.1

- **Terminal engine: libghostty-vt 1.1.0** (from 1.0.2), the engine Rex
  1.0.2 embeds. Built from the signed upstream source; no behaviour change
  expected on Herdr.
- Faster on-device smoke and a fast GitHub CI gate (test infrastructure only).

Verification: `tools/check.sh`, lint, connected Home / Settings / Terminal /
terminal-ghostty suites (0 failures), on-device smoke (details in
`CHANGELOG.md`).

Assets: `arm64-v8a` APK, `armeabi-v7a` APK, Linux x86_64 daemon tarball and
SHA-256, `install.sh`.
