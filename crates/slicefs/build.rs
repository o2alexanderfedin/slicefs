//! Build script for slicefs (the library).
//!
//! On macOS, emits a linker flag so the test and example programs of the
//! library find `libfuse-t.dylib` at runtime without a manual
//! `install_name_tool` step. A link argument applies only to the programs of
//! its own package, so `slicefs-cli` has the same build script for its binary.
//! On other platforms (Linux, etc.) nothing is emitted — the system FUSE
//! library is in standard linker search paths.

fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "macos" {
        // rpath so a program resolves libfuse-t.dylib from the FUSE-T
        // default install location (/usr/local/lib) at runtime.
        println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/local/lib");
    }
}
