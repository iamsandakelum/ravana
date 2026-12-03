//! Windows' own DLLs, loaded from System32 only and kept by lowercase
//! name. The cache's lock is never held while a DLL loads: a game thread's
//! TLS callback runs under Windows' loader lock as the thread starts and may
//! look a host function up while another thread loads a DLL nobody loaded
//! yet; holding the cache across that load would deadlock the two.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

/// Lowercase DLL name → module handle, of DLLs that loaded.
static MODULES: Mutex<Option<HashMap<String, usize>>> = Mutex::new(None);

/// The handle of host DLL `dll` (any case), loaded from System32 on first
/// use; `None` when it cannot be loaded (not cached, so asked again).
pub fn module(dll: &str) -> Option<usize> {
    let key = dll.to_ascii_lowercase();
    {
        let cache = MODULES.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(&handle) = cache.as_ref().and_then(|modules| modules.get(&key)) {
            return Some(handle);
        }
    }
    let loaded = ravana_sys::library::load_system32(&key)?;
    let mut cache = MODULES.lock().unwrap_or_else(PoisonError::into_inner);
    Some(
        *cache
            .get_or_insert_with(HashMap::new)
            .entry(key)
            .or_insert(loaded),
    )
}

/// Windows' function `name` of host DLL `dll`.
pub fn procedure(dll: &str, name: &str) -> Option<usize> {
    ravana_sys::library::procedure(module(dll)?, name)
}

/// Windows' function `ordinal` of host DLL `dll`.
pub fn procedure_ordinal(dll: &str, ordinal: u16) -> Option<usize> {
    ravana_sys::library::procedure_ordinal(module(dll)?, ordinal)
}
