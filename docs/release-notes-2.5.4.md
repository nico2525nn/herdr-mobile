# v2.5.4: Material3 1.5.0 / AGP 9 build migration

Build-only release on top of v2.5.3. The app's feature code is unchanged.

- **Material3 1.5.0** with Compose BOM **2026.09.00** (Compose UI 1.12.1,
  material-icons 1.7.8).
- **AGP 9.5.1 built-in Kotlin**, Gradle **9.8.1**, Kotlin **2.2.21**. All
  Android modules dropped `org.jetbrains.kotlin.android`; `:core-model` keeps
  `org.jetbrains.kotlin.jvm`. Compose and serialization compiler plugins remain.
- `activity-compose` aligned at **1.11.0**.
- NDK **27.0.12077973** pinned in `app` and `terminal-ghostty`; release native
  libraries are stripped and 16 KB aligned. Without the app pin AGP 9.5 left
  `libghostty_android.so` unstripped (6.22 MB).
- Android unit-test coverage follows the built-in Kotlin output; the JaCoCo
  task now fails on an empty report instead of uploading one silently.
- Device smoke uses a real IME when the host's default is T3's
  `TestInputMethodService`, then restores the original IME.
- arm64 release APK **3,412,884 bytes** vs 3,463,115 for 2.5.3 (−50,231 bytes,
  −1.45%). Both APKs carry the 23 license notices from 2.5.3.

Assets: `arm64-v8a` APK, `armeabi-v7a` APK, Linux x86_64 daemon tarball and
SHA-256, `install.sh`.
