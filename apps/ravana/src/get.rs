//! `ravana get`: fetches optional third-party runtime files from their
//! makers into Ravana's data folder; each download adds one option. Every
//! file is checked before it is kept: against a known SHA-256 where one is
//! pinned, and always against its maker's code signature. The BCPack
//! decoder tables, which streamed textures need, are imported from a file
//! the user has, and checked by SHA-256.

use std::fmt::Write as _;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use ravana_core::Config;
use ravana_formats::bcpack::{TABLES_FILE, TABLES_SHA256};
use sha2::{Digest, Sha256};

use crate::cli::Download;
use crate::zip;

/// The Streamline release with DLSS Super Resolution and Frame Generation.
const STREAMLINE_TAG: &str = "v2.14.16";

/// What Streamline's DLSS path loads.
const STREAMLINE_FILES: [&str; 8] = [
    "sl.interposer.dll",
    "sl.common.dll",
    "sl.dlss.dll",
    "sl.dlss_g.dll",
    "sl.reflex.dll",
    "sl.pcl.dll",
    "nvngx_dlss.dll",
    "nvngx_dlssg.dll",
];

/// The FidelityFX SDK release with FSR 3.1.
const FIDELITYFX_TAG: &str = "v2.4.0";

/// FidelityFX files and the SHA-256 of the copies Ravana knows, or `None`
/// where only AMD's signature vouches for the file.
const FIDELITYFX_FILES: [(&str, Option<&str>); 3] = [
    (
        "amd_fidelityfx_loader_dx12.dll",
        Some("E2191D3C0828BE45EB8AFFD4E3EC0378F2293ADC345B772A7170EDCF3B021ECB"),
    ),
    (
        "amd_fidelityfx_framegeneration_dx12.dll",
        Some("E6843252F58B0341A0D80F6A20BC0D840643EE95BC48C22CAC08745344577BB6"),
    ),
    ("amd_fidelityfx_upscaler_dx12.dll", None),
];

/// The Direct3D 12 Agility runtime version.
const AGILITY_VERSION: &str = "1.614.1";

/// SHA-256 of the Agility runtime's package on nuget.org.
const AGILITY_PACKAGE: &str = "9880AA91602DD51DD6CF7911A2BCA7A2323513B15338573CDE014B3356EEAFF2";

/// SHA-256 of `D3D12Core.dll` from that package.
const AGILITY_CORE: &str = "8A23D826B25B4329522FF451CB52B7F2B34D7F2913CFEB878371CE8BD765FE2D";

/// Bytes read from an archive's end to find its directory.
const TAIL: u64 = 2 << 20;

/// Fetches `what` into Ravana's data folder, or imports it from `file`.
///
/// # Errors
///
/// Returns an error when a download or the import fails or a file fails
/// its checks.
pub(crate) fn run(config: &Config, what: Download, file: Option<&Path>) -> Result<()> {
    ensure!(
        file.is_none() || what == Download::Bcpack,
        "only bcpack is imported from a file"
    );
    match what {
        Download::Dlss => dlss(config),
        Download::Fsr => fsr(config),
        Download::D3d12 => agility(config),
        Download::Bcpack => bcpack(config, file),
    }
}

/// Imports Microsoft's BCPack decoder tables from `file` into the data
/// folder, when it is the file Ravana's decoder is written against.
///
/// # Errors
///
/// Returns an error when no file is named, it cannot be read or kept, or
/// it is not the file Ravana knows.
fn bcpack(config: &Config, file: Option<&Path>) -> Result<()> {
    let file = file.context("name the table file: ravana get bcpack FILE")?;
    let bytes = std::fs::read(file).with_context(|| format!("reading {}", file.display()))?;
    let hash = sha256(&bytes);
    ensure!(
        hash == TABLES_SHA256,
        "{} is not the BCPack table file Ravana knows ({} bytes, SHA-256 {hash}); not imported",
        file.display(),
        bytes.len()
    );
    let folder = config.data_dir();
    config.create_dir(&folder)?;
    let target = folder.join(TABLES_FILE);
    let partial = target.with_extension("part");
    std::fs::write(&partial, &bytes).with_context(|| format!("writing {}", partial.display()))?;
    std::fs::rename(&partial, &target).with_context(|| format!("keeping {}", target.display()))?;
    println!("BCPack decoder tables, from {}:", file.display());
    println!(
        "  {TABLES_FILE:<44} {:>6} KB  SHA-256 checked",
        bytes.len() / 1024
    );
    println!("  in {}", folder.display());
    Ok(())
}

/// The folder downloads go into, each in a folder of its own.
pub(crate) fn extras(config: &Config) -> PathBuf {
    config.data_dir().join("redist")
}

/// The folder a download goes into, made if needed.
///
/// # Errors
///
/// Returns an error when the folder cannot be made.
fn folder(config: &Config, name: &str) -> Result<PathBuf> {
    let folder = extras(config).join(name);
    config.create_dir(&folder)?;
    Ok(folder)
}

/// NVIDIA DLSS Super Resolution and Frame Generation through Streamline,
/// taken file by file out of NVIDIA's release archive.
///
/// # Errors
///
/// Returns an error when the archive cannot be read or a file is not
/// signed by NVIDIA.
fn dlss(config: &Config) -> Result<()> {
    let target = folder(config, &format!("nvidia-streamline-{STREAMLINE_TAG}"))?;
    let url = format!(
        "https://github.com/NVIDIA-RTX/Streamline/releases/download/{STREAMLINE_TAG}/streamline-sdk-{STREAMLINE_TAG}.zip"
    );
    println!("NVIDIA DLSS through Streamline {STREAMLINE_TAG}, from NVIDIA's GitHub:");
    let total = ravana_sys::net::get(&url, Some((0, 0)))?.total;
    ensure!(total > 0, "the release archive has no length");
    let tail_start = total.saturating_sub(TAIL);
    let tail = fetch(&url, tail_start, total - 1)?;
    let (offset, size) = zip::directory_span(&tail)?;
    let directory = if offset >= tail_start {
        let start = usize::try_from(offset - tail_start)?;
        tail.get(start..start + usize::try_from(size)?)
            .context("the archive directory is cut short")?
            .to_vec()
    } else {
        fetch(&url, offset, offset + size - 1)?
    };
    let entries = zip::entries(&directory)?;
    for wanted in STREAMLINE_FILES {
        let entry = entries
            .iter()
            .find(|entry| entry.name.ends_with(&format!("bin/x64/{wanted}")))
            .with_context(|| format!("the archive holds no {wanted}"))?;
        let last = (entry.header + zip::span_of(entry)).min(total) - 1;
        let bytes = zip::unpack(entry, &fetch(&url, entry.header, last)?)?;
        keep(&target.join(wanted), &bytes, None, "NVIDIA")?;
    }
    if let Some(license) = entries.iter().find(|entry| {
        entry.name.to_ascii_lowercase().ends_with("license.txt") && !entry.name.contains("bin/")
    }) {
        let last = (license.header + zip::span_of(license)).min(total) - 1;
        let bytes = zip::unpack(license, &fetch(&url, license.header, last)?)?;
        std::fs::write(target.join("nvidia-streamline-license.txt"), bytes)?;
    }
    println!("  in {}", target.display());
    println!("  NVIDIA's licences are saved beside the files; read them before use.");
    Ok(())
}

/// AMD FSR 3.1 upscaling and frame generation from AMD's FidelityFX SDK.
///
/// # Errors
///
/// Returns an error when a file fails to download or its checks.
fn fsr(config: &Config) -> Result<()> {
    let target = folder(config, &format!("amd-fidelityfx-{FIDELITYFX_TAG}"))?;
    let base = format!(
        "https://raw.githubusercontent.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/{FIDELITYFX_TAG}/Kits/FidelityFX"
    );
    println!("AMD FSR 3.1 (FidelityFX SDK {FIDELITYFX_TAG}), from AMD's GitHub:");
    for (name, pinned) in FIDELITYFX_FILES {
        let response = ravana_sys::net::get(&format!("{base}/signedbin/{name}"), None)?;
        if response.status != 200 {
            if pinned.is_none() {
                println!("  {name}: not in this release, skipped");
                continue;
            }
            bail!("{name}: the server answered {}", response.status);
        }
        keep(
            &target.join(name),
            &response.body,
            pinned,
            "Advanced Micro Devices",
        )?;
    }
    let license = ravana_sys::net::get(&format!("{base}/docs/license.md"), None)?;
    if license.status == 200 {
        std::fs::write(target.join("amd-fidelityfx-license.md"), license.body)?;
    }
    println!("  in {}", target.display());
    println!("  AMD's licence is saved beside the files; read it before use.");
    Ok(())
}

/// Microsoft's Direct3D 12 Agility runtime, for Windows builds whose own
/// Direct3D 12 is older than the shader model Ravana's shaders need.
///
/// # Errors
///
/// Returns an error when the package or the runtime fails its checks.
fn agility(config: &Config) -> Result<()> {
    let target = folder(config, &format!("d3d12-agility-{AGILITY_VERSION}"))?;
    let url = format!(
        "https://api.nuget.org/v3-flatcontainer/microsoft.direct3d.d3d12/{AGILITY_VERSION}/microsoft.direct3d.d3d12.{AGILITY_VERSION}.nupkg"
    );
    println!("Microsoft's Direct3D 12 runtime {AGILITY_VERSION}, from nuget.org:");
    let response = ravana_sys::net::get(&url, None)?;
    ensure!(
        response.status == 200,
        "nuget.org answered {}",
        response.status
    );
    let package = response.body;
    ensure!(
        sha256(&package) == AGILITY_PACKAGE,
        "the package is not the one Ravana knows"
    );
    let (offset, size) = zip::directory_span(&package[package.len().saturating_sub(65_536)..])
        .or_else(|_| zip::directory_span(&package))?;
    let start = usize::try_from(offset)?;
    let directory = package
        .get(start..start + usize::try_from(size)?)
        .context("the package directory is cut short")?;
    let entries = zip::entries(directory)?;
    let take = |name: &str| -> Result<Vec<u8>> {
        let entry = entries
            .iter()
            .find(|entry| entry.name == name)
            .with_context(|| format!("the package holds no {name}"))?;
        let header = usize::try_from(entry.header)?;
        zip::unpack(entry, package.get(header..).context("a damaged package")?)
    };
    let core = take("build/native/bin/x64/D3D12Core.dll")?;
    keep(
        &target.join("D3D12Core.dll"),
        &core,
        Some(AGILITY_CORE),
        "Microsoft",
    )?;
    if let Ok(license) = take("LICENSE.txt") {
        std::fs::write(target.join("microsoft-d3d12-license.txt"), license)?;
    }
    println!("  in {}", target.display());
    println!(
        "  Only needed where Windows' own Direct3D 12 is older; Windows 11 has a current one."
    );
    Ok(())
}

/// Fetches bytes `first..=last` of `url`.
///
/// # Errors
///
/// Returns an error when the server does not answer with that part.
fn fetch(url: &str, first: u64, last: u64) -> Result<Vec<u8>> {
    let response = ravana_sys::net::get(url, Some((first, last)))?;
    ensure!(
        response.status == 206 || (response.status == 200 && first == 0),
        "the server answered {} to a part request",
        response.status
    );
    Ok(response.body)
}

/// Writes `bytes` to `path` after checking them: against `pinned` when
/// given, then the written file's signature against `maker`. A file that
/// fails is not kept.
///
/// # Errors
///
/// Returns an error when a check fails or the file cannot be written.
fn keep(path: &Path, bytes: &[u8], pinned: Option<&str>, maker: &str) -> Result<()> {
    let name = path
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    let hash = sha256(bytes);
    if let Some(pinned) = pinned {
        ensure!(
            hash == pinned,
            "{name} is not the file Ravana knows (SHA-256 {hash}); not kept"
        );
    }
    let partial = path.with_extension("part");
    std::fs::write(&partial, bytes).with_context(|| format!("writing {}", partial.display()))?;
    let mut wide: Vec<u16> = partial.as_os_str().encode_wide().collect();
    wide.push(0);
    let signer = ravana_sys::trust::signer(&wide);
    if !signer
        .as_deref()
        .is_some_and(|signer| signer.contains(maker))
    {
        let _ = std::fs::remove_file(&partial);
        bail!(
            "{name} is not validly signed by {maker} ({}); not kept",
            signer.unwrap_or_else(|| String::from("no valid signature"))
        );
    }
    std::fs::rename(&partial, path).with_context(|| format!("keeping {}", path.display()))?;
    let kib = f64::from(u32::try_from(bytes.len() / 1024).unwrap_or(u32::MAX));
    let size = if kib < 1024.0 {
        format!("{kib:.0} KB")
    } else {
        format!("{:.1} MB", kib / 1024.0)
    };
    println!("  {name:<44} {size:>9}  signed by {maker}");
    Ok(())
}

/// The upper-case hex SHA-256 of `bytes`.
fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut text, byte| {
            let _ = write!(text, "{byte:02X}");
            text
        })
}

#[cfg(test)]
mod tests {
    use super::sha256;

    /// Hashes print as upper-case hex.
    #[test]
    fn hashes() {
        assert_eq!(
            sha256(b"abc"),
            "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD"
        );
    }
}
