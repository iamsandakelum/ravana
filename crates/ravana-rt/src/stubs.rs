//! Stand-ins for imports nobody implements yet. Each is a small generated
//! thunk that passes its import's name to a handler, which logs it the first
//! time and returns zero to the game, or the object for a C++ constructor,
//! as constructors return it.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::System::Memory::{
    MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_PROTECTION_FLAGS, PAGE_READWRITE,
    VirtualAlloc, VirtualProtect,
};

use crate::bind::Symbol;

/// Bytes per thunk.
const THUNK_SIZE: usize = 32;

/// Thunks per block of executable memory.
const THUNKS_PER_BLOCK: usize = 2048;

/// The `mov` opcode byte that loads `rcx`, the first argument.
const LOAD_RCX: u8 = 0xB9;

/// The `mov` opcode byte that loads `rdx`, the second argument.
const LOAD_RDX: u8 = 0xBA;

/// One import a thunk stands in for.
#[derive(Debug)]
struct StubInfo {
    /// `dll!name` or `dll!#ordinal`.
    name: String,
    /// Whether the first call has been logged.
    reported: AtomicBool,
}

/// The block thunks are written into, and how much of it is used.
#[derive(Debug)]
struct Block {
    /// First byte of the block.
    base: usize,
    /// Thunks written so far.
    used: usize,
    /// Whether the block is executable, and so not writable.
    sealed: bool,
}

/// The current block, if any.
static BLOCK: Mutex<Option<Block>> = Mutex::new(None);

/// Makes a thunk for `symbol` of `dll` and returns its address.
///
/// # Errors
///
/// Returns a message when no executable memory can be allocated or the
/// block is full.
pub(crate) fn make(dll: &str, symbol: &Symbol) -> Result<usize, String> {
    let name = match symbol {
        Symbol::Name(name) => format!("{dll}!{name}"),
        Symbol::Ordinal(ordinal) => format!("{dll}!#{ordinal}"),
    };
    let info: &'static StubInfo = Box::leak(Box::new(StubInfo {
        name,
        reported: AtomicBool::new(false),
    }));
    let mut guard = BLOCK.lock().map_err(|_| "the stub block is poisoned")?;
    let block = match guard.as_mut() {
        Some(block) => block,
        None => guard.insert(Block {
            base: allocate_block()?,
            used: 0,
            sealed: false,
        }),
    };
    if block.used == THUNKS_PER_BLOCK {
        return Err(String::from(
            "too many unimplemented imports for one stub block",
        ));
    }
    if block.sealed {
        protect(block.base, PAGE_READWRITE)?;
    }
    let address = block.base + block.used * THUNK_SIZE;
    let constructor = matches!(symbol, Symbol::Name(name) if name.starts_with("??0"));
    let (register, handler) = if constructor {
        (LOAD_RDX, unimplemented_constructor as *const () as usize)
    } else {
        (LOAD_RCX, unimplemented_import as *const () as usize)
    };
    write_thunk(
        address,
        register,
        std::ptr::from_ref(info) as usize,
        handler,
    );
    block.used += 1;
    if block.sealed {
        protect(block.base, PAGE_EXECUTE_READ)?;
    }
    Ok(address)
}

/// Makes the stub block executable and read-only.
///
/// # Errors
///
/// Returns a message when the protection cannot be changed.
pub(crate) fn seal() -> Result<(), String> {
    let mut guard = BLOCK.lock().map_err(|_| "the stub block is poisoned")?;
    let Some(block) = guard.as_mut() else {
        return Ok(());
    };
    if !block.sealed {
        protect(block.base, PAGE_EXECUTE_READ)?;
        block.sealed = true;
    }
    Ok(())
}

/// Gives the stub block at `base` the protection `protection`.
///
/// # Errors
///
/// Returns a message when the protection cannot be changed.
fn protect(base: usize, protection: PAGE_PROTECTION_FLAGS) -> Result<(), String> {
    let mut previous = PAGE_PROTECTION_FLAGS(0);
    unsafe {
        VirtualProtect(
            base as *const c_void,
            THUNK_SIZE * THUNKS_PER_BLOCK,
            protection,
            &raw mut previous,
        )
    }
    .map_err(|error| format!("protecting the stub block: {error}"))
}

/// Allocates a writable block for thunks.
///
/// # Errors
///
/// Returns a message when the allocation fails.
fn allocate_block() -> Result<usize, String> {
    let base = unsafe {
        VirtualAlloc(
            None,
            THUNK_SIZE * THUNKS_PER_BLOCK,
            MEM_COMMIT | MEM_RESERVE,
            PAGE_READWRITE,
        )
    };
    if base.is_null() {
        return Err(String::from("no memory for import stubs"));
    }
    Ok(base as usize)
}

/// Writes `mov <register>, info; mov rax, handler; jmp rax` at `address`,
/// `register` being the `mov` opcode byte of the register to load.
///
/// # Safety
///
/// `address` is a free, writable thunk slot in the current block.
fn write_thunk(address: usize, register: u8, info: usize, handler: usize) {
    let mut code = [0xCC_u8; THUNK_SIZE];
    code[0] = 0x48;
    code[1] = register;
    code[2..10].copy_from_slice(&info.to_le_bytes());
    code[10] = 0x48;
    code[11] = 0xB8;
    code[12..20].copy_from_slice(&handler.to_le_bytes());
    code[20] = 0xFF;
    code[21] = 0xE0;
    unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), address as *mut u8, THUNK_SIZE) };
}

/// What every stub but a constructor's calls: logs the import the first
/// time and returns zero.
extern "system" fn unimplemented_import(info: &'static StubInfo) -> u64 {
    report(info);
    0
}

/// What a constructor's stub calls: logs the import the first time and
/// returns the object it was given.
extern "system" fn unimplemented_constructor(this: usize, info: &'static StubInfo) -> usize {
    report(info);
    this
}

/// Logs an unimplemented import the first time it is called.
fn report(info: &StubInfo) {
    if !info.reported.swap(true, Ordering::Relaxed) {
        tracing::warn!(import = info.name.as_str(), "unimplemented import called");
    }
}
