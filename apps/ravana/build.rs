//! Exports the Optimus hints, embeds the application manifest and, for a
//! single-file build, the runtime library named by `RAVANA_EMBED_RUNTIME`.

/// Emits the linker arguments for the exports and the embedded manifest,
/// and the switch and path of an embedded runtime library.
fn main() {
    println!("cargo::rustc-check-cfg=cfg(embedded_runtime)");
    println!("cargo::rerun-if-env-changed=RAVANA_EMBED_RUNTIME");
    if let Ok(runtime) = std::env::var("RAVANA_EMBED_RUNTIME") {
        println!("cargo::rerun-if-changed={runtime}");
        println!("cargo::rustc-cfg=embedded_runtime");
        println!("cargo::rustc-env=RAVANA_RUNTIME_PATH={runtime}");
    }
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    let manifest = std::path::Path::new(&manifest_dir).join("ravana.exe.manifest");
    println!("cargo::rerun-if-changed=ravana.exe.manifest");
    println!("cargo::rustc-link-arg-bins=/EXPORT:NvOptimusEnablement,DATA");
    println!("cargo::rustc-link-arg-bins=/EXPORT:AmdPowerXpressRequestHighPerformance,DATA");
    println!("cargo::rustc-link-arg-bins=/MANIFEST:EMBED");
    println!(
        "cargo::rustc-link-arg-bins=/MANIFESTINPUT:{}",
        manifest.display()
    );
}
