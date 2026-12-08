//! Exports the Optimus hints, embeds the application manifest, the icon and
//! the version details Windows shows for the program, and, for a
//! single-file build, the runtime library named by `RAVANA_EMBED_RUNTIME`
//! and the BCPack tables named by `RAVANA_EMBED_TABLES`. The icon and
//! version details go into a resource file written here, so no resource
//! compiler is needed.

use std::path::Path;

/// `RT_ICON`.
const ICON: u16 = 3;

/// `RT_GROUP_ICON`.
const ICON_GROUP: u16 = 14;

/// `RT_VERSION`.
const VERSION: u16 = 16;

/// U.S. English, the language the resources are filed under.
const LANGUAGE: u16 = 0x0409;

/// The string table's language and code page (UTF-16) as one key.
const STRING_TABLE: &str = "040904B0";

/// Emits the linker arguments and the switches and paths of an embedded
/// runtime library and embedded BCPack tables.
///
/// # Errors
///
/// Returns a message when the icon cannot be read or the resource file
/// cannot be written.
fn main() -> Result<(), String> {
    println!("cargo::rustc-check-cfg=cfg(embedded_runtime)");
    println!("cargo::rustc-check-cfg=cfg(embedded_tables)");
    println!("cargo::rerun-if-env-changed=RAVANA_EMBED_RUNTIME");
    println!("cargo::rerun-if-env-changed=RAVANA_EMBED_TABLES");
    if let Ok(runtime) = std::env::var("RAVANA_EMBED_RUNTIME") {
        println!("cargo::rerun-if-changed={runtime}");
        println!("cargo::rustc-cfg=embedded_runtime");
        println!("cargo::rustc-env=RAVANA_RUNTIME_PATH={runtime}");
    }
    if let Ok(tables) = std::env::var("RAVANA_EMBED_TABLES") {
        println!("cargo::rerun-if-changed={tables}");
        println!("cargo::rustc-cfg=embedded_tables");
        println!("cargo::rustc-env=RAVANA_TABLES_PATH={tables}");
    }
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    let manifest = Path::new(&manifest_dir).join("ravana.exe.manifest");
    println!("cargo::rerun-if-changed=ravana.exe.manifest");
    println!("cargo::rerun-if-changed=ravana.ico");
    println!("cargo::rustc-link-arg-bins=/EXPORT:NvOptimusEnablement,DATA");
    println!("cargo::rustc-link-arg-bins=/EXPORT:AmdPowerXpressRequestHighPerformance,DATA");
    println!("cargo::rustc-link-arg-bins=/MANIFEST:EMBED");
    println!(
        "cargo::rustc-link-arg-bins=/MANIFESTINPUT:{}",
        manifest.display()
    );
    let icon = std::fs::read(Path::new(&manifest_dir).join("ravana.ico"))
        .map_err(|error| format!("reading the icon: {error}"))?;
    let resources = resource_file(&icon)?;
    let out_dir = std::env::var("OUT_DIR").map_err(|error| error.to_string())?;
    let path = Path::new(&out_dir).join("ravana.res");
    std::fs::write(&path, resources).map_err(|error| format!("writing the resources: {error}"))?;
    println!("cargo::rustc-link-arg-bins={}", path.display());
    Ok(())
}

/// A `.res` file holding the icon's images, its group and the version
/// details.
///
/// # Errors
///
/// Returns a message when the icon is not a Windows icon.
fn resource_file(icon: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = vec![0_u8; 32];
    out[4] = 32;
    out[8..10].copy_from_slice(&[0xFF, 0xFF]);
    out[12..14].copy_from_slice(&[0xFF, 0xFF]);
    let images = icon_images(icon)?;
    let mut group = Vec::new();
    group.extend(0_u16.to_le_bytes());
    group.extend(1_u16.to_le_bytes());
    group.extend(u16::try_from(images.len()).unwrap_or(0).to_le_bytes());
    for (index, (directory, image)) in (1_u16..).zip(&images) {
        out.extend(entry(ICON, index, 0x1010, image));
        group.extend(directory.get(..12).unwrap_or_default());
        group.extend(index.to_le_bytes());
    }
    out.extend(entry(ICON_GROUP, 1, 0x1030, &group));
    out.extend(entry(VERSION, 1, 0x0030, &version_info()));
    Ok(out)
}

/// An icon image: its directory entry and its bytes.
type Image<'a> = (&'a [u8], &'a [u8]);

/// Each image of an icon file with the first 12 bytes of its directory
/// entry (size, colours, planes, bits and length).
///
/// # Errors
///
/// Returns a message when the file is not a Windows icon.
fn icon_images(icon: &[u8]) -> Result<Vec<Image<'_>>, String> {
    let word = |at: usize| {
        icon.get(at..at + 2)
            .map(|bytes| u16::from_le_bytes([bytes[0], bytes[1]]))
    };
    let long = |at: usize| {
        icon.get(at..at + 4)
            .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
            .map(u32::from_le_bytes)
    };
    if word(0) != Some(0) || word(2) != Some(1) {
        return Err(String::from("ravana.ico is not a Windows icon"));
    }
    let count = usize::from(word(4).unwrap_or(0));
    (0..count)
        .map(|index| {
            let at = 6 + 16 * index;
            let directory = icon
                .get(at..at + 16)
                .ok_or("the icon's directory is cut short")?;
            let length = long(at + 8).ok_or("the icon's directory is cut short")? as usize;
            let offset = long(at + 12).ok_or("the icon's directory is cut short")? as usize;
            let image = icon
                .get(offset..offset + length)
                .ok_or("an icon image is cut short")?;
            Ok((directory, image))
        })
        .collect()
}

/// One resource of type `kind` and id `name` with memory `flags`, padded to
/// four bytes.
fn entry(kind: u16, name: u16, flags: u16, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(32 + data.len() + 3);
    out.extend(u32::try_from(data.len()).unwrap_or(u32::MAX).to_le_bytes());
    out.extend(32_u32.to_le_bytes());
    out.extend([0xFF, 0xFF]);
    out.extend(kind.to_le_bytes());
    out.extend([0xFF, 0xFF]);
    out.extend(name.to_le_bytes());
    out.extend(0_u32.to_le_bytes());
    out.extend(flags.to_le_bytes());
    out.extend(LANGUAGE.to_le_bytes());
    out.extend(0_u32.to_le_bytes());
    out.extend(0_u32.to_le_bytes());
    out.extend(data);
    pad(&mut out);
    out
}

/// Pads `bytes` with zeros to a multiple of four.
fn pad(bytes: &mut Vec<u8>) {
    while !bytes.len().is_multiple_of(4) {
        bytes.push(0);
    }
}

/// `text` as NUL-terminated UTF-16 bytes.
fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// A node of the version details: its key, value and children, as Windows
/// lays them out. `text` values count their length in characters, binary
/// ones in bytes.
fn node(key: &str, text: bool, value: &[u8], children: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![0_u8; 6];
    out.extend(wide(key));
    pad(&mut out);
    out.extend(value);
    for child in children {
        pad(&mut out);
        out.extend(child);
    }
    let length = u16::try_from(out.len()).unwrap_or(u16::MAX);
    let value_length = if text { value.len() / 2 } else { value.len() };
    out[0..2].copy_from_slice(&length.to_le_bytes());
    out[2..4].copy_from_slice(&u16::try_from(value_length).unwrap_or(0).to_le_bytes());
    out[4..6].copy_from_slice(&u16::from(text).to_le_bytes());
    out
}

/// The package version as the four numbers Windows shows.
fn version_numbers() -> [u16; 4] {
    let version = env!("CARGO_PKG_VERSION");
    let mut numbers = [0_u16; 4];
    for (slot, part) in numbers.iter_mut().zip(version.split(['.', '-', '+'])) {
        *slot = part.parse().unwrap_or(0);
    }
    numbers
}

/// The version details: the fixed numbers, the strings Explorer's Details
/// tab and Task Manager show, and the language they are in.
fn version_info() -> Vec<u8> {
    let [major, minor, patch, build] = version_numbers();
    let high = u32::from(major) << 16 | u32::from(minor);
    let low = u32::from(patch) << 16 | u32::from(build);
    let fixed: Vec<u8> = [
        0xFEEF_04BD_u32,
        0x0001_0000,
        high,
        low,
        high,
        low,
        0x3F,
        0,
        0x0004_0004,
        0x1,
        0,
        0,
        0,
    ]
    .iter()
    .flat_map(|word| word.to_le_bytes())
    .collect();
    let version = env!("CARGO_PKG_VERSION");
    let strings: Vec<Vec<u8>> = [
        ("CompanyName", "Ravana PC Porting Project"),
        ("FileDescription", "Ravana Launcher"),
        ("FileVersion", version),
        ("InternalName", "ravana"),
        (
            "LegalCopyright",
            "Copyright (C) 2026 Sandakelum. GPL-3.0-or-later.",
        ),
        ("OriginalFilename", "ravana.exe"),
        ("ProductName", "Ravana PC Porting Project"),
        ("ProductVersion", version),
        (
            "Comments",
            "Runs your own console game dump natively on Windows.",
        ),
    ]
    .iter()
    .map(|(key, value)| node(key, true, &wide(value), &[]))
    .collect();
    let table = node(STRING_TABLE, true, &[], &strings);
    let string_info = node("StringFileInfo", true, &[], &[table]);
    let translation: Vec<u8> = [LANGUAGE, 0x04B0]
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect();
    let var = node("Translation", false, &translation, &[]);
    let var_info = node("VarFileInfo", true, &[], &[var]);
    node("VS_VERSION_INFO", false, &fixed, &[string_info, var_info])
}
