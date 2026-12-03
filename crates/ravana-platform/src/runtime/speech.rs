//! The accessibility area's speech synthesis, for the game's narration.
//! No voice is installed, and every stream is a valid WAVE file of no
//! length, so narration is silent.

use std::ffi::{c_char, c_void};

use super::{Interface, Methods, Object, add_ref, methods, missing, put, text};
use crate::com::{E_NOT_SUFFICIENT_BUFFER, Guid, S_OK};

/// The area's provider.
const PROVIDER: Guid = Guid::new(
    0x3e24_1977,
    0x6237,
    0x41e9,
    [0x85, 0x59, 0x10, 0x2c, 0x2d, 0x99, 0x83, 0xf1],
);

/// The area's interface id.
const IID: Guid = Guid::new(
    0xd722_b373,
    0x8c4d,
    0x4692,
    [0x9e, 0x51, 0xd6, 0xad, 0x9b, 0x37, 0xaa, 0x7d],
);

/// The sample rate of the streams.
const RATE: u32 = 16_000;

/// The byte whose address is every synthesizer: they hold nothing.
static SYNTHESIZER: u8 = 0;

/// The byte whose address is every stream: they are all the same silence.
static STREAM: u8 = 0;

/// An empty WAVE file: a RIFF header, a format chunk for 16-bit mono PCM at
/// [`RATE`], and a data chunk with no samples.
fn silence() -> Vec<u8> {
    let mut out = Vec::with_capacity(44);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&36_u32.to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2_u16.to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&0_u32.to_le_bytes());
    out
}

/// `XSpeechSynthesizerEnumerateInstalledVoices(context, callback)`: no
/// voice is installed, so the callback never runs.
extern "system" fn enumerate_voices(
    _this: *const Object,
    _context: *mut c_void,
    _callback: *const c_void,
) -> i32 {
    S_OK
}

/// `XSpeechSynthesizerCreate(synthesizer out)`.
///
/// # Safety
///
/// `out` is null or room for a handle.
unsafe extern "system" fn create(_this: *const Object, out: *mut *const u8) -> i32 {
    unsafe { put(out, &raw const SYNTHESIZER) }
}

/// Closing a synthesizer or a stream, and choosing a voice: nothing to do.
extern "system" fn accept(_this: *const Object, _handle: *const u8) -> i32 {
    S_OK
}

/// `XSpeechSynthesizerSetCustomVoice(synthesizer, voice)`.
extern "system" fn set_custom_voice(
    _this: *const Object,
    _synthesizer: *const u8,
    _voice: *const c_char,
) -> i32 {
    S_OK
}

/// `XSpeechSynthesizerCreateStreamFromText` and `...FromSsml(synthesizer,
/// text, stream out)`: silence, with the text in the debug log.
///
/// # Safety
///
/// `words` is null or a NUL-terminated string; `out` is null or room for a
/// handle.
unsafe extern "system" fn create_stream(
    _this: *const Object,
    _synthesizer: *const u8,
    words: *const c_char,
    out: *mut *const u8,
) -> i32 {
    let words = unsafe { text(words) }.unwrap_or_default();
    tracing::debug!(target: "runtime", words, "narration, silent");
    unsafe { put(out, &raw const STREAM) }
}

/// `XSpeechSynthesizerGetStreamDataSize(stream, size out)`.
///
/// # Safety
///
/// `out` is null or room for a size.
unsafe extern "system" fn stream_size(
    _this: *const Object,
    _stream: *const u8,
    out: *mut usize,
) -> i32 {
    unsafe { put(out, silence().len()) }
}

/// `XSpeechSynthesizerGetStreamData(stream, size, buffer, used out)`.
///
/// # Safety
///
/// `buffer` is null or `size` bytes; `used` is null or room for a size.
unsafe extern "system" fn stream_data(
    _this: *const Object,
    _stream: *const u8,
    size: usize,
    buffer: *mut u8,
    used: *mut usize,
) -> i32 {
    let wave = silence();
    if buffer.is_null() || size < wave.len() {
        return E_NOT_SUFFICIENT_BUFFER;
    }
    unsafe { buffer.copy_from_nonoverlapping(wave.as_ptr(), wave.len()) };
    if !used.is_null() {
        unsafe { used.write_unaligned(wave.len()) };
    }
    S_OK
}

/// The area's methods.
static METHODS: Methods = methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    missing::<3> as *const (),
    missing::<4> as *const (),
    missing::<5> as *const (),
    missing::<6> as *const (),
    missing::<7> as *const (),
    enumerate_voices as *const (),
    create as *const (),
    accept as *const (),
    accept as *const (),
    set_custom_voice as *const (),
    create_stream as *const (),
    accept as *const (),
    stream_size as *const (),
    stream_data as *const (),
    missing::<17> as *const (),
    missing::<18> as *const (),
    missing::<19> as *const (),
    missing::<20> as *const (),
    create_stream as *const (),
]);

/// The area's object.
static OBJECT: Object = Object::new("speech", &METHODS);

/// The area's interfaces.
pub(super) static INTERFACES: &[Interface] = &[(PROVIDER, IID, &OBJECT)];

#[cfg(test)]
mod tests {
    use super::{RATE, create, create_stream, stream_data, stream_size};
    use crate::com::S_OK;

    /// Streams are empty WAVE files.
    #[test]
    fn streams_are_silent() {
        let this = std::ptr::null();
        let (mut synthesizer, mut stream, mut size) = (std::ptr::null(), std::ptr::null(), 0);
        assert_eq!(unsafe { create(this, &raw mut synthesizer) }, S_OK);
        assert_eq!(
            unsafe { create_stream(this, synthesizer, c"Hello".as_ptr(), &raw mut stream) },
            S_OK
        );
        assert_eq!(unsafe { stream_size(this, stream, &raw mut size) }, S_OK);
        let mut wave = vec![0_u8; size];
        let mut used = 0;
        assert_eq!(
            unsafe { stream_data(this, stream, size, wave.as_mut_ptr(), &raw mut used) },
            S_OK
        );
        assert_eq!(
            (&wave[..4], &wave[8..16], &wave[36..40]),
            (&b"RIFF"[..], &b"WAVEfmt "[..], &b"data"[..])
        );
        assert_eq!(u32::from_le_bytes(wave[24..28].try_into().unwrap()), RATE);
        assert_eq!(used, 44);
    }
}
