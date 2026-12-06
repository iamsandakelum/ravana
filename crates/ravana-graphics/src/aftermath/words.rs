//! The removal report's line of the card driver's dump in words: its
//! files, the device's state, the page fault with the resources at its
//! address, and the shaders at work.

use std::fmt::Write as _;

use super::{BOUNDS, Fault, NAMED, Settled, Written, abi};

/// The device's states, by `GFSDK_Aftermath_Device_Status`'s numbers.
pub(super) const STATES: [&str; abi::DEVICE_STATES] = [
    "the device still stood",
    "the card's work ran past its time",
    "the card ran out of memory",
    "a page fault",
    "the card stopped",
    "the card was reset",
    "a fault the driver does not name",
    "a faulty command reached the card",
    "the device was removed with no fault of the card",
];

/// A page fault's kinds, by `GFSDK_Aftermath_FaultType`'s numbers.
pub(super) const FAULTS: [&str; abi::FAULT_TYPES] = [
    "a fault of no known kind",
    "an address translation error",
    "an illegal access",
];

/// The accesses that fault, by `GFSDK_Aftermath_AccessType`'s numbers.
pub(super) const ACCESSES: [&str; abi::ACCESS_TYPES] =
    ["an access", "a read", "a write", "an atomic"];

/// The card's engines, by `GFSDK_Aftermath_Engine`'s numbers.
pub(super) const ENGINES: [&str; abi::ENGINES] = [
    "an engine of no known kind",
    "the graphics engine",
    "the compute engine",
    "the display engine",
    "a copy engine",
    "the video decoder",
    "the video encoder",
    "another engine",
];

/// The units of the card that access memory, by `GFSDK_Aftermath_Client`'s
/// numbers.
pub(super) const CLIENTS: [&str; abi::CLIENTS] = [
    "a unit of no known kind",
    "the host interface",
    "the front end",
    "the primitive distributor",
    "a graphics processing cluster",
    "the polymorph engine",
    "the raster engine",
    "the 2D rasteriser",
    "a render output unit",
    "a texture processing cluster",
    "the copy engine",
    "the video decoder",
    "the video encoder",
    "another unit",
];

/// The shaders' stages, by `GFSDK_Aftermath_ShaderType`'s numbers.
pub(super) const STAGES: [&str; abi::SHADER_TYPES] = [
    "shader",
    "vertex",
    "hull",
    "domain",
    "geometry",
    "pixel",
    "compute",
    "ray generation",
    "miss",
    "intersection",
    "any hit",
    "closest hit",
    "callable",
    "ray tracing's own",
    "mesh",
    "amplification",
];

/// The report's line for a wait that ended `settled`, of the dump
/// `written` when one came, with `tables` shaders' line tables beside it.
pub(super) fn line(settled: &Settled, written: Option<&Written>, tables: usize) -> String {
    let Some(written) = written else {
        return match settled {
            Settled::Finished => {
                String::from("the card driver finished its dump of the fault, but handed none over")
            }
            Settled::Failed => {
                String::from("the card driver could not collect its dump of the fault")
            }
            Settled::Unseen => format!(
                "the card driver wrote no dump: it named no fault of the card within {} s",
                BOUNDS.notice.as_secs()
            ),
            Settled::Unfinished(state) => format!(
                "the card driver's dump was not whole {} s after it began (its state {state})",
                BOUNDS.collection.as_secs()
            ),
            Settled::Unsaid(why) => {
                format!("the card driver's dump was not waited for, its state not said: {why}")
            }
            Settled::Unwatched => String::from(
                "the card driver wrote no dump: the card is not an NVIDIA card, whose driver alone writes them",
            ),
        };
    };
    let fault = written
        .fault
        .as_ref()
        .map_or_else(|why| format!("not decoded: {why}"), fault_words);
    format!("{}; {fault}", files(written, tables))
}

/// The files of the dump `written`, with `tables` shaders' line tables
/// beside it.
fn files(written: &Written, tables: usize) -> String {
    let path = match &written.dump {
        Ok(path) => path,
        Err(why) => return format!("the card driver's dump could not be written: {why}"),
    };
    let folder = path
        .parent()
        .map_or_else(String::new, |folder| folder.display().to_string());
    let name = path
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    let json = if written.json.is_some() {
        ", its .json"
    } else {
        ""
    };
    let tables = match tables {
        1 => String::from("1 shader's .nvdbg"),
        count => format!("{count} shaders' .nvdbg"),
    };
    format!("the card driver's dump (NVIDIA Aftermath) in {folder}: {name}{json} and {tables}")
}

/// What `fault` says in words: the device's state, the page fault with the
/// resources at its address, and the shaders at work.
fn fault_words(fault: &Fault) -> String {
    let mut text = String::from(
        fault
            .state
            .map_or("a fault the dump does not name", |state| {
                word(&STATES, state)
            }),
    );
    if let Some(page) = &fault.page {
        let _ = write!(
            text,
            ": {} on {} at card address {:#x} by {} of {}",
            word(&FAULTS, page.fault),
            word(&ACCESSES, page.access),
            page.address,
            word(&CLIENTS, page.client),
            word(&ENGINES, page.engine)
        );
        text.push_str(&resources_words(&fault.resources));
    }
    text.push_str("; ");
    text.push_str(&shaders_words(&fault.shaders));
    text
}

/// The resources a page fault lay in, in words after its address, the
/// first [`NAMED`] each by name, alive or destroyed, its size and start.
fn resources_words(resources: &[abi::ResourceInfo]) -> String {
    if resources.is_empty() {
        return String::from(", in no resource the tracking knows");
    }
    let named: Vec<String> = resources.iter().take(NAMED).map(resource_words).collect();
    format!(", in {}{}", named.join(", "), more(resources.len()))
}

/// One resource in words: its name, or its start when it has none, alive
/// or destroyed, its size and start.
fn resource_words(resource: &abi::ResourceInfo) -> String {
    let end = resource
        .name
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(resource.name.len());
    let name = String::from_utf8_lossy(&resource.name[..end]);
    let alive = if resource.destroyed.holds() {
        "destroyed"
    } else {
        "alive"
    };
    let shown = if name.is_empty() {
        String::from("an unnamed resource")
    } else {
        format!("\"{name}\"")
    };
    format!(
        "{shown} ({alive}, {} at {:#x})",
        ravana_core::panel::bytes(resource.size),
        resource.address
    )
}

/// The shaders at work in words, the first [`NAMED`] each by its stage
/// and the driver's hash.
fn shaders_words(shaders: &[abi::ShaderInfo]) -> String {
    if shaders.is_empty() {
        return String::from("no shader at work");
    }
    let named: Vec<String> = shaders
        .iter()
        .take(NAMED)
        .map(|shader| {
            let own = if shader.internal.holds() {
                " (the driver's)"
            } else {
                ""
            };
            format!("{} {:#018x}{own}", word(&STAGES, shader.kind), shader.hash)
        })
        .collect();
    format!(
        "shaders at work: {}{}",
        named.join(", "),
        more(shaders.len())
    )
}

/// " and N more" past the first [`NAMED`] of `count`, else nothing.
fn more(count: usize) -> String {
    match count.saturating_sub(NAMED) {
        0 => String::new(),
        rest => format!(" and {rest} more"),
    }
}

/// The word `words` gives `number`, the first one for a number past them.
fn word(words: &[&'static str], number: u32) -> &'static str {
    usize::try_from(number)
        .ok()
        .and_then(|index| words.get(index))
        .or_else(|| words.first())
        .copied()
        .unwrap_or("")
}
