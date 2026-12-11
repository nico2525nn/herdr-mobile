// Links the vendored libghostty-vt static library (the same signed 1.1.0
// source as the Android ABIs) when one exists for the build target. Without
// it the daemon still builds; the Rex backend then reports itself
// unavailable instead of failing to link.
use std::path::PathBuf;

fn main() {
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
