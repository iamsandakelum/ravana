//! Prepares an executable in memory and prints what changed. Nothing is written.

#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "command line tool"
)]

use ravana_pe::Image;

/// Prepares the executable named on the command line and prints a summary.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .ok_or("usage: check_prepare <exe>")?;
    let original = std::fs::read(&path)?;
    let (prepared, boot) = ravana_loader::prepare_executable(
        &original,
        "game.exe",
        ravana_loader::Runtime::Old,
        None,
    )?;
    let image = Image::parse(&prepared)?;
    println!(
        "original {} bytes, prepared {} bytes",
        original.len(),
        prepared.len()
    );
    println!("boot record: {boot:x?}");
    println!("entry point now {:#x}", image.headers().entry_point);
    for module in image.imports()? {
        println!(
            "imports {} ({} functions)",
            module.name,
            module.symbols.len()
        );
    }
    for export in image.exports()? {
        println!("exports {:?}", export.name);
    }
    println!(
        "tls callbacks now {:?}",
        image.tls()?.map(|tls| tls.callbacks)
    );
    Ok(())
}
