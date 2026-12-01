//! The console GPU's shader programs: the archives and containers the game
//! ships them in, their RDNA2 machine code, and its translation for the PC.

pub mod archive;
pub mod container;
pub mod dxil;
pub mod isa;
pub mod kept;
pub mod native;
pub mod pack;
pub mod signature;
pub mod translate;

use zlib_rs::{InflateConfig, ReturnCode, decompress_slice};

/// A fingerprint of this crate's sources, in hexadecimal: translations
/// made by builds with different fingerprints may differ.
pub const FINGERPRINT: &str = env!("RAVANA_TRANSLATOR_FINGERPRINT");

/// Whether rays meet the game's ray-tracing structures: only while the
/// console's structure builder runs (`RAVANA_RT_BUILDER=1`). Otherwise the
/// structures are never built, a walk of what lies in their memory brings
/// back garbage light and may not end, and every node test misses instead.
/// Translations follow it, so they are kept by [`fingerprint`].
#[must_use]
pub fn rays_meet_structures() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_RT_BUILDER").is_some_and(|value| value == "1"))
}

/// What translations are kept by: the translator's sources, and whether
/// rays meet the structures.
#[must_use]
pub fn fingerprint() -> String {
    if rays_meet_structures() {
        format!("{FINGERPRINT}+rays")
    } else {
        FINGERPRINT.to_owned()
    }
}

/// Why shader data could not be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ShaderError {
    /// Not a shader container.
    #[error("not a shader container")]
    NotContainer,
    /// The data contradicts its own layout.
    #[error("malformed shader data: {0}")]
    Malformed(&'static str),
    /// A packed stream is damaged or does not unpack to its stated size.
    #[error("a packed stream is damaged or not of its stated size")]
    Unpacking,
    /// A format version Ravana does not know.
    #[error("unknown {what} version {version:#x}")]
    Version {
        /// Which format.
        what: &'static str,
        /// The version found.
        version: u32,
    },
    /// Machine code does not decode.
    #[error(transparent)]
    Isa(#[from] isa::IsaError),
}

/// The largest stream Ravana unpacks: containers and programs are a few
/// MiB at most.
const LARGEST_UNPACKED: usize = 64 << 20;

/// `len` bytes of `data` from `at`, or `None` past its end.
pub(crate) fn span(data: &[u8], at: usize, len: usize) -> Option<&[u8]> {
    data.get(at..at.checked_add(len)?)
}

/// `len` bytes of `data` from `at`, both read from the data and so
/// untrusted, or `None` past its end.
pub(crate) fn span64(data: &[u8], at: u64, len: u64) -> Option<&[u8]> {
    span(data, usize::try_from(at).ok()?, usize::try_from(len).ok()?)
}

/// The `N` bytes of `data` from `at`.
fn array<const N: usize>(data: &[u8], at: usize) -> Result<[u8; N], ShaderError> {
    span(data, at, N)
        .and_then(|bytes| bytes.first_chunk::<N>())
        .copied()
        .ok_or(ShaderError::Malformed("a field runs past the data"))
}

/// The little-endian `u16` of `data` at `at`.
pub(crate) fn u16_at(data: &[u8], at: usize) -> Result<u16, ShaderError> {
    array(data, at).map(u16::from_le_bytes)
}

/// The little-endian `u32` of `data` at `at`.
pub(crate) fn u32_at(data: &[u8], at: usize) -> Result<u32, ShaderError> {
    array(data, at).map(u32::from_le_bytes)
}

/// The little-endian `u64` of `data` at `at`.
pub(crate) fn u64_at(data: &[u8], at: usize) -> Result<u64, ShaderError> {
    array(data, at).map(u64::from_le_bytes)
}

/// Unpacks a deflate stream, zlib-wrapped unless `raw`, that must unpack to
/// exactly `size` bytes.
pub(crate) fn inflate(stream: &[u8], size: usize, raw: bool) -> Result<Vec<u8>, ShaderError> {
    if size > LARGEST_UNPACKED {
        return Err(ShaderError::Malformed(
            "a packed stream claims to be too large",
        ));
    }
    let mut out = vec![0; size + 1];
    let config = InflateConfig {
        window_bits: if raw { -15 } else { 15 },
    };
    let (written, code) = decompress_slice(&mut out, stream, config);
    if code != ReturnCode::Ok || written.len() != size {
        return Err(ShaderError::Unpacking);
    }
    out.truncate(size);
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use zlib_rs::{DeflateConfig, ReturnCode, compress_bound, compress_slice};

    use super::{ShaderError, inflate};

    /// `data` packed as a zlib stream, or raw deflate when `raw`.
    pub(crate) fn pack(data: &[u8], raw: bool) -> Vec<u8> {
        let mut out = vec![0; compress_bound(data.len())];
        let mut config = DeflateConfig::new(6);
        if raw {
            config.window_bits = -15;
        }
        let (stream, code) = compress_slice(&mut out, data, config);
        assert_eq!(code, ReturnCode::Ok);
        stream.to_vec()
    }

    /// Streams unpack to their stated size and no other.
    #[test]
    fn unpacks_exactly() {
        let data: Vec<u8> = (0..4000_u32).map(|value| (value % 251) as u8).collect();
        for raw in [false, true] {
            let stream = pack(&data, raw);
            assert_eq!(inflate(&stream, data.len(), raw), Ok(data.clone()));
            assert_eq!(
                inflate(&stream, data.len() - 1, raw),
                Err(ShaderError::Unpacking)
            );
            assert_eq!(
                inflate(&stream, data.len() + 1, raw),
                Err(ShaderError::Unpacking)
            );
            assert_eq!(
                inflate(&stream[..stream.len() / 2], data.len(), raw),
                Err(ShaderError::Unpacking)
            );
        }
    }
}
