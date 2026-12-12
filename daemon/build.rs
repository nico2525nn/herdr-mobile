// Links the vendored libghostty-vt static library (the same signed 1.1.0
// source as the Android ABIs) when one exists for the build target. Without
// it the daemon still builds; the Rex backend then reports itself
// unavailable instead of failing to link.
use std::path::PathBuf;

fn main() {
    release_tag();
    println!("cargo::rustc-check-cfg=cfg(has_ghostty)");
    println!("cargo:rerun-if-changed=vendor/libghostty-vt");
    let target = std::env::var("TARGET").unwrap_or_default();
    let dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap())
        .join("vendor/libghostty-vt")
        .join(&target);
    if dir.join("libghostty-vt.a").exists() {
        println!("cargo:rustc-link-search=native={}", dir.display());
        println!("cargo:rustc-link-lib=static=ghostty-vt");
        println!("cargo:rustc-cfg=has_ghostty");
    }
}

/// The release this daemon is built from, for the self-updater: an explicit
/// `HERDR_MOBILE_RELEASE`, else the newest tag reachable from HEAD, else
/// "unknown" (a source tarball without git), which may always update.
fn release_tag() {
    println!("cargo:rerun-if-env-changed=HERDR_MOBILE_RELEASE");
    println!("cargo:rerun-if-changed=../.git/HEAD");
    println!("cargo:rerun-if-changed=../.git/refs/tags");
    let tag = std::env::var("HERDR_MOBILE_RELEASE").ok().filter(|tag| !tag.is_empty()).or_else(|| {
        let out = std::process::Command::new("git").args(["describe", "--tags", "--abbrev=0"]).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
    });
    println!("cargo:rustc-env=DAEMON_RELEASE={}", tag.unwrap_or_else(|| "unknown".to_owned()));
}
