//! When cross-compiling to macOS from another OS there is no SDK to link
//! against, so point the linker at the small `.tbd` stubs in `cross/`.
//! Native macOS builds use the real SDK and skip all of this.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=cross");
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "macos" && !cfg!(target_os = "macos") {
        let root = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
        println!("cargo:rustc-link-search=framework={root}/cross/Frameworks");
    }
}
