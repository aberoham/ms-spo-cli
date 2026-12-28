//! Records the target triple for `spo version`. Cargo gives `TARGET` only
//! to build scripts.

fn main() {
    let target = std::env::var("TARGET").unwrap_or_else(|_| "unknown".to_owned());
    println!("cargo:rustc-env=SPO_BUILD_TARGET={target}");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=SPO_BUILD_COMMIT");
}
