//! The system's UI for the game: a player's profile card, shown and closed
//! at once, and the text entry, which until there is an overlay to type in
//! completes as if the player accepted the game's suggested text.

use std::ffi::{c_char, c_void};

use super::calls::{self, AsyncBlock, Payload};
use super::{Interface, Methods, Object, add_ref, identity, methods, missing, text};
use crate::com::{E_INVALIDARG, Guid};

/// The area's provider.
const PROVIDER: Guid = Guid::new(
    0xdfcd_4649,
    0x4ff8,
    0x4043,
    [0xba, 0x07, 0x35, 0xd6, 0x07, 0xdf, 0x98, 0xb0],
);

/// The area's interface id.
const IID: Guid = Guid::new(
    0xeaf6_69df,
    0x5542,
    0x4590,
    [0x99, 0xa3, 0x8d, 0xc0, 0x61, 0xf8, 0x37, 0xcc],
);

/// The identity of profile cards.
static PROFILE: u8 = 0;

/// The identity of text entries.
static TEXT_ENTRY: u8 = 0;

/// `XGameUiTextEntryInputScope::Password`.
const PASSWORD: u32 = 31;

/// The most characters a text entry takes.
const LONGEST: u32 = 1_024;

/// How many characters a text entry of input scope `scope` asked for at
/// most `longest` takes, as the console applies it: 1,024 for 0 or a
/// password, else the asked number up to 1,024.
fn limit(scope: u32, longest: u32) -> usize {
    let limit = if longest == 0 || scope == PASSWORD {
        LONGEST
    } else {
        longest.min(LONGEST)
    };
    usize::try_from(limit).unwrap_or(usize::MAX)
}

/// `text`, at most `limit` characters, with its NUL.
fn entered(text: &str, limit: usize) -> Payload {
    let mut kept: Vec<u8> = text.chars().take(limit).collect::<String>().into_bytes();
    kept.push(0);
    calls::bytes(&kept)
}

/// `XGameUiShowPlayerProfileCardAsync(block, user, player)`.
extern "system" fn profile_card_async(
    _this: *const Object,
    block: *mut AsyncBlock,
    _user: *const c_void,
    _player: u64,
) -> i32 {
    calls::finish(block, identity(&PROFILE), Ok(Payload::default()))
}

/// `XGameUiShowPlayerProfileCardResult(block)`.
///
/// # Safety
///
/// `block` is null or an async block.
unsafe extern "system" fn profile_card_result(_this: *const Object, block: *mut AsyncBlock) -> i32 {
    unsafe { calls::take(block, identity(&PROFILE), std::ptr::null_mut::<()>()) }
}

/// `XGameUiShowTextEntryAsync(block, title, description, suggestion,
/// input scope, longest)`: the suggestion, as if accepted.
///
/// # Safety
///
/// The strings are null or NUL-terminated.
unsafe extern "system" fn text_entry_async(
    _this: *const Object,
    block: *mut AsyncBlock,
    title: *const c_char,
    _description: *const c_char,
    suggestion: *const c_char,
    scope: u32,
    longest: u32,
) -> i32 {
    let title = unsafe { text(title) }.unwrap_or_default();
    let suggestion = unsafe { text(suggestion) }.unwrap_or_default();
    tracing::info!(target: "runtime", title, suggestion, "the game asked for text; its suggestion is taken");
    calls::finish(
        block,
        identity(&TEXT_ENTRY),
        Ok(entered(&suggestion, limit(scope, longest))),
    )
}

/// `XGameUiShowTextEntryResultSize(block, size out)`.
///
/// # Safety
///
/// `block` is null or an async block; `out` is null or room for a size.
unsafe extern "system" fn text_entry_size(
    _this: *const Object,
    block: *mut AsyncBlock,
    out: *mut u32,
) -> i32 {
    if out.is_null() {
        return E_INVALIDARG;
    }
    let mut size = 0_usize;
    let status = unsafe { calls::result_size(std::ptr::null(), block, &raw mut size) };
    if status >= 0 {
        unsafe { out.write_unaligned(u32::try_from(size).unwrap_or(u32::MAX)) };
    }
    status
}

/// `XGameUiShowTextEntryResult(block, size, buffer, used out)`.
///
/// # Safety
///
/// `block` is null or an async block; `buffer` is null or `size` bytes;
/// `used` is null or room for a size.
unsafe extern "system" fn text_entry_result(
    _this: *const Object,
    block: *mut AsyncBlock,
    size: u32,
    buffer: *mut c_char,
    used: *mut u32,
) -> i32 {
    let identity = std::ptr::without_provenance(identity(&TEXT_ENTRY));
    let size = usize::try_from(size).unwrap_or(0);
    let mut written = 0_usize;
    let status = unsafe {
        calls::result(
            std::ptr::null(),
            block,
            identity,
            size,
            buffer.cast(),
            &raw mut written,
        )
    };
    if status >= 0 && !used.is_null() {
        unsafe { used.write_unaligned(u32::try_from(written).unwrap_or(u32::MAX)) };
    }
    status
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
    profile_card_async as *const (),
    profile_card_result as *const (),
    missing::<9> as *const (),
    missing::<10> as *const (),
    missing::<11> as *const (),
    missing::<12> as *const (),
    missing::<13> as *const (),
    missing::<14> as *const (),
    missing::<15> as *const (),
    missing::<16> as *const (),
    text_entry_async as *const (),
    text_entry_size as *const (),
    text_entry_result as *const (),
]);

/// The area's object.
static OBJECT: Object = Object::new("game ui", &METHODS);

/// The area's interfaces.
pub(super) static INTERFACES: &[Interface] = &[(PROVIDER, IID, &OBJECT)];

#[cfg(test)]
mod tests {
    use super::super::calls::AsyncBlock;
    use super::{entered, limit, text_entry_async, text_entry_result, text_entry_size};
    use crate::com::S_OK;

    /// Case 8.6.10, limits: characters are counted, not bytes, and the
    /// most a text entry takes is 1,024 for none or a password, else the
    /// asked number up to 1,024.
    #[test]
    fn text_entry_limits() {
        let cut = entered("étés", 3);
        let bytes: Vec<u8> = cut
            .iter()
            .map(|byte| unsafe { byte.assume_init() })
            .collect();
        assert_eq!(bytes, "été\0".as_bytes());
        assert_eq!(limit(0, 0), 1_024);
        assert_eq!(limit(0, 5_000), 1_024);
        assert_eq!(limit(0, 16), 16);
        assert_eq!(limit(31, 8), 1_024);
    }

    /// The suggestion comes back as typed, cut to the longest allowed.
    #[test]
    fn text_entry_takes_the_suggestion() {
        let this = std::ptr::null();
        let mut block = AsyncBlock::blank();
        let block = &raw mut block;
        let none = std::ptr::null();
        assert_eq!(
            unsafe {
                text_entry_async(
                    this,
                    block,
                    c"Name".as_ptr(),
                    none,
                    c"Sunshine".as_ptr(),
                    0,
                    3,
                )
            },
            S_OK
        );
        let mut size = 0;
        assert_eq!(unsafe { text_entry_size(this, block, &raw mut size) }, S_OK);
        assert_eq!(size, 4);
        let mut buffer = [0_u8; 8];
        let mut used = 0;
        assert_eq!(
            unsafe { text_entry_result(this, block, 8, buffer.as_mut_ptr().cast(), &raw mut used) },
            S_OK
        );
        assert_eq!((&buffer[..4], used), (&b"Sun\0"[..], 4));
    }
}
