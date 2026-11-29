//! Exports the Optimus hints and embeds the application manifest.

/// Emits the linker arguments for the exports and the embedded manifest.
fn main() {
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
