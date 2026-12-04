//! The network guard: the title runs as a console without a network cable
//! and reaches loopback only. Every way out of Winsock and WinHTTP a title
//! can import is vetted here; the rest of both DLLs is Windows' own. Each
//! refusal is logged once per kind and destination, never with what was
//! sent.

mod http;
mod sockets;

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::{Mutex, PoisonError};

/// The guard's exports: Winsock's by name and by its fixed ordinals, then
/// WinHTTP's.
pub fn exports() -> Vec<(&'static str, usize)> {
    let mut exports = sockets::exports();
    exports.extend(http::exports());
    exports
}

/// Whether `address` is loopback: 127.0.0.0/8 or `::1`, an IPv4-mapped
/// address by its IPv4 form.
fn loopback(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => v4.is_loopback(),
        IpAddr::V6(v6) => {
            v6 == Ipv6Addr::LOCALHOST || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
    }
}

/// The address `name` writes literally, brackets allowed.
fn literal(name: &str) -> Option<IpAddr> {
    let bare = name
        .strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .unwrap_or(name);
    bare.parse().ok()
}

/// Whether the host name `name` is loopback: `localhost` in any case, or a
/// loopback literal.
fn names_this_machine(name: &str) -> bool {
    name.eq_ignore_ascii_case("localhost") || literal(name).is_some_and(loopback)
}

/// Whether a name lookup of `name` may go ahead: no name, `localhost`, or
/// an address written literally, none of which reaches a name server.
fn lookup_allowed(name: Option<&str>) -> bool {
    name.is_none_or(|name| {
        name.is_empty() || name.eq_ignore_ascii_case("localhost") || literal(name).is_some()
    })
}

/// The IPv4 address `bytes` hold.
fn v4(bytes: &[u8]) -> Option<Ipv4Addr> {
    let octets: [u8; 4] = bytes.get(..4)?.try_into().ok()?;
    Some(Ipv4Addr::from(octets))
}

/// The IPv6 address `bytes` hold.
fn v6(bytes: &[u8]) -> Option<Ipv6Addr> {
    let octets: [u8; 16] = bytes.get(..16)?.try_into().ok()?;
    Some(Ipv6Addr::from(octets))
}

/// Notes a refusal of `kind` to `destination`, logged the first time
/// only.
fn refused(kind: &str, destination: &str) {
    static SEEN: Mutex<Option<HashSet<(String, String)>>> = Mutex::new(None);
    let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
    let first = seen
        .get_or_insert_with(HashSet::new)
        .insert((kind.to_owned(), destination.to_owned()));
    if first {
        tracing::warn!(target: "net", kind, destination, "the title's network call was refused: the console has no network");
    }
}

#[cfg(test)]
mod tests;
