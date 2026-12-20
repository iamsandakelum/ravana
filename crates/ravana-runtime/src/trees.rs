//! Trees keep their detail further out: `RAVANA_TREE_DISTANCE` times the
//! game's own distance, a whole number from 1 to 10 that the launcher
//! gives from `[graphics] tree_distance`; 1, as by default, leaves the
//! game's code as it is. A tree's mesh gives way to its billboard at a
//! distance its type gives times the drawable's scale; each such distance
//! is multiplied, and where that moves it out, the mesh's fade, which the
//! game makes 20 m long, starts by 480 m so it ends by 500 m, while a
//! distance the game gives past that stays its own, as far billboards
//! already reach further than meshes ([`reach`]).
//!
//! Ten of the game's calls and one function's start are taken over, every
//! site checked first, and only once all are in place does any act:
//!
//! - the scale a tree drawable gives its mesh levels (`+0x5579D65`) and
//!   its last distance before the fade (`+0x4E6538F`), the per-view
//!   choice of its mesh levels (`+0x4EC70D1`), which reads the authored
//!   distances apart from the scale, and the processor's visibility of a
//!   tree instance (`+0xDE1DE7`), its range through the lengthened fade;
//! - a tree type's billboard distance, cached at its making (`+0x68DA29`)
//!   and refreshed (`+0x4E66FC3`), held so a tree of scale 1.5 starts its
//!   mesh's fade no further than 480 m;
//! - the processor's test of a tree's other levels (`+0xDE1E4B`), whose
//!   bands widen so their inner edges stay where the game had them;
//! - the jobs' filter of groups by their activation range (`+0x4F2C0DF`),
//!   a tree group's lengthened ([`groups`]);
//! - the map streaming's query of its spheres (`+0x23D4EEB`), the tree
//!   mesh maps' grown so their meshes load before they are wanted
//!   ([`maps`]), with the map's bounds writer (`+0x54832E0`) and its
//!   classing of a slot (`+0x23D861E`) counting the map's changes.
//!
//! The game's request of streamed tree batches is left as it is: lengthened
//! it would leave out batches the game asks for, and at 1 or more it is
//! the game's own. Build 1.0.2.1 only.

use std::cell::RefCell;
use std::sync::Once;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use ravana_core::switches::Number;
use ravana_sys::patch::{self, detour};

mod groups;
mod maps;
mod reach;

#[cfg(test)]
mod tests;

/// `RAVANA_TREE_DISTANCE`: how many times the game's distance trees keep
/// their detail out to, 1 to [`MOST`].
static TREE_DISTANCE: Number = Number::new("RAVANA_TREE_DISTANCE");

/// The most the distance is multiplied by.
const MOST: i64 = 10;

/// A call taken over: its name for the log, the call's offset and the
/// game's function it calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Call {
    /// Its name for the log.
    name: &'static str,
    /// The call's offset.
    site: usize,
    /// The function's offset.
    target: usize,
}

/// The billboard distance's getter, its making's call.
const MODEL: Call = Call {
    name: "billboard distance",
    site: 0x68_DA29,
    target: 0x4E6_7170,
};

/// The billboard distance's getter, its refresh's call.
const REFRESH: Call = Call {
    name: "billboard refresh",
    site: 0x4E6_6FC3,
    target: 0x4E6_7170,
};

/// The visibility of a tree instance: its type in `ecx`, its size in
/// `xmm1`.
const INSTANCE: Call = Call {
    name: "instance visibility",
    site: 0xDE_1DE7,
    target: 0x507_0530,
};

/// The drawable's scale, its mesh levels' call.
const MESH: Call = Call {
    name: "mesh scale",
    site: 0x557_9D65,
    target: 0x4E6_56E0,
};

/// The drawable's scale, its last distance's call.
const FADE: Call = Call {
    name: "fade scale",
    site: 0x4E6_538F,
    target: 0x4E6_56E0,
};

/// The per-view choice of mesh levels, the scale in `xmm3`, from the tree
/// drawable's vtable slot [`SELECTION_SLOT`].
const SELECTION: Call = Call {
    name: "mesh selection",
    site: 0x4EC_70D1,
    target: 0x6_DFE0,
};

/// The test of a tree's other levels' bands.
const COVERAGE: Call = Call {
    name: "level bands",
    site: 0xDE_1E4B,
    target: 0x517_3F60,
};

/// The map grid's query of its spheres.
const APPROACH: Call = Call {
    name: "map query",
    site: 0x23D_4EEB,
    target: 0x109_9DD0,
};

/// The jobs' filter of groups.
const ACTIVATION: Call = Call {
    name: "group filter",
    site: 0x4F2_C0DF,
    target: 0x4F2_EA90,
};

/// The map's classing of a slot: the slot in `ecx`, its record in `rdx`.
const CLASSIFY: Call = Call {
    name: "map classing",
    site: 0x23D_861E,
    target: 0x23D_8990,
};

/// Every call taken over.
const CALLS: [Call; 10] = [
    MODEL, REFRESH, INSTANCE, MESH, FADE, SELECTION, COVERAGE, APPROACH, ACTIVATION, CLASSIFY,
];

/// The bounds writer every spatial grid shares: the grid, the slot, its
/// box and its sphere.
const BOUNDS: usize = 0x548_32E0;

/// The bounds writer's first bytes: `push r15`, `push r14`, `push r13`.
const BOUNDS_START: [u8; 6] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55];

/// The map store.
const MAP_STORE: usize = 0xA02_4230;

/// The map store's grid, in it.
const GRID_IN_STORE: usize = 0xC8;

/// A tree group actor's vtable, its class.
const GROUP_CLASS: usize = 0x62E_6BF0;

/// The tree types' address, eight bytes.
const TYPES: usize = 0x767_65A8;

/// A tree drawable's vtable.
const TREE_VTABLE: usize = 0x646_D6D0;

/// The tree drawable's vtable slot of the per-view choice's caller.
const SELECTION_SLOT: usize = 0x60;

/// The tree drawable's vtable slot of its scale.
const SCALE_SLOT: usize = 0x180;

/// The per-view choice's caller, which passes it 1.0 in `xmm3`.
const SELECTION_CALLER: usize = 0x4EC_70C0;

/// In a tree drawable: its billboard type, eight bytes, set on trees
/// alone.
const BILLBOARD_TYPE: usize = 0x320;

/// In a tree drawable: its last distance, four bytes, which the fade's
/// caller multiplies by the scale before adding 20.
const LAST: usize = 0x2B4;

/// In a job: the first of its rows, four bytes.
const JOB_START: usize = 0x1EC;

/// The trees' group in a map query's mask.
const TREES_MASK: u32 = 1 << 4;

/// Code the hooks' reads rest on, each with its offset: the class's maker
/// naming it for class 12, the types' lookup, the visibility lane's read
/// of an actor's type and its test of the type's billboard, its size and
/// margin read around the instance's call, the fade's read of the last
/// distance, the map store's grid handed to the bounds writer, the
/// filter's call with its job, group and count, the filter's reads of a
/// group's flags and of the job's start and the compact columns, and the
/// per-view choice's caller.
const CHECKED: [(usize, &[u8]); 10] = [
    (
        0x32_8328,
        &[
            0xBA, 0x0C, 0x00, 0x00, 0x00, 0x48, 0x89, 0xCE, 0xE8, 0x9B, 0xF1, 0xE4, 0x04, 0x31,
            0xC0, 0x48, 0x8D, 0x0D, 0xB2, 0xE8, 0xFB, 0x05,
        ],
    ),
    (
        0x4EF_3620,
        &[
            0x89, 0xC8, 0x48, 0x69, 0xD0, 0xE0, 0x00, 0x00, 0x00, 0x48, 0x03, 0x15, 0x78, 0x2F,
            0x78, 0x02,
        ],
    ),
    (
        0xDE_1DB9,
        &[
            0x8B, 0xAD, 0xEC, 0x00, 0x00, 0x00, 0x41, 0x89, 0xC4, 0x89, 0xE9, 0xE8, 0x57, 0x18,
            0x11, 0x04, 0x48, 0x85, 0xC0, 0x0F, 0x84, 0xB9, 0x00, 0x00, 0x00, 0x80, 0x78, 0x24,
            0x00,
        ],
    ),
    (
        0xDE_1DDC,
        &[
            0xC4, 0xC1, 0x7A, 0x10, 0x8F, 0x28, 0x03, 0x00, 0x00, 0x89, 0xE9, 0xE8, 0x44, 0xE7,
            0x28, 0x04, 0xC4, 0xC1, 0x7A, 0x58, 0x87, 0x34, 0x03, 0x00, 0x00,
        ],
    ),
    (0x4E6_5394, &[0x8B, 0x9F, 0xB4, 0x02, 0x00, 0x00]),
    (
        0x3E5_CC37,
        &[
            0x48, 0x8D, 0x0D, 0xBA, 0x76, 0x1C, 0x06, 0x89, 0xDA, 0x4D, 0x89, 0xF0, 0x4D, 0x89,
            0xF9, 0xE8, 0x95, 0x66, 0x62, 0x01,
        ],
    ),
    (
        0x4F2_C0C8,
        &[
            0x48, 0x8D, 0x54, 0x24, 0x40, 0x4C, 0x8D, 0x4C, 0x24, 0x3C, 0x48, 0x89, 0xF9, 0x4C,
            0x8B, 0x87, 0xE0, 0x01, 0x00, 0x00,
        ],
    ),
    (0x4F2_EB1D, &[0x41, 0x0F, 0xB7, 0x40, 0x28]),
    (
        0x4F2_EDEE,
        &[0x8B, 0x81, 0xEC, 0x01, 0x00, 0x00, 0x49, 0x83, 0xC0, 0x50],
    ),
    (
        SELECTION_CALLER,
        &[
            0x48, 0x83, 0xEC, 0x28, 0xC5, 0xFA, 0x10, 0x1D, 0x0C, 0xFE, 0x0F, 0x01, 0x4C, 0x89,
            0x4C, 0x24, 0x20,
        ],
    ),
];

/// The multiple, as bits, once every hook is in place; 1.0 before.
static MULTIPLE: AtomicU32 = AtomicU32::new(0x3F80_0000);

/// The map store's grid.
static MAP_GRID: AtomicUsize = AtomicUsize::new(0);

/// The map store.
static STORE_AT: AtomicUsize = AtomicUsize::new(0);

/// The tree group actors' class.
static CLASS_AT: AtomicUsize = AtomicUsize::new(0);

/// Where the tree types' address lies.
static TYPES_AT: AtomicUsize = AtomicUsize::new(0);

/// The tree drawables' vtable.
static TREE_AT: AtomicUsize = AtomicUsize::new(0);

/// The map's changes counted: its bounds written and its slots classed.
static REVISION: AtomicUsize = AtomicUsize::new(0);

/// The billboard distance's getter.
static MODEL_AT: AtomicUsize = AtomicUsize::new(0);

/// The instance's visibility.
static INSTANCE_AT: AtomicUsize = AtomicUsize::new(0);

/// The drawable's scale.
static SCALE_AT: AtomicUsize = AtomicUsize::new(0);

/// The per-view choice.
static SELECTION_AT: AtomicUsize = AtomicUsize::new(0);

/// The bands' test.
static COVERAGE_AT: AtomicUsize = AtomicUsize::new(0);

/// The map query.
static APPROACH_AT: AtomicUsize = AtomicUsize::new(0);

/// The group filter.
static ACTIVATION_AT: AtomicUsize = AtomicUsize::new(0);

/// The classing.
static CLASSIFY_AT: AtomicUsize = AtomicUsize::new(0);

/// The bounds writer as it was.
static BOUNDS_AT: AtomicUsize = AtomicUsize::new(0);

/// Whether a tree's lengthened billboard distance was told.
static MODEL_TOLD: Once = Once::new();

/// Whether a tree's lengthened scale was told.
static SCALE_TOLD: Once = Once::new();

/// Whether the grown map requests were told.
static MAPS_TOLD: Once = Once::new();

/// Whether a lengthened group was told.
static GROUPS_TOLD: Once = Once::new();

thread_local! {
    /// Each thread's copy of the map's radii.
    static REQUESTS: RefCell<maps::Requests> = RefCell::default();

    /// Each thread's copy of a job's rows.
    static ROWS: RefCell<Vec<u128>> = const { RefCell::new(Vec::new()) };
}

/// The `T` at `at` of the game's memory.
///
/// # Safety
///
/// `at` holds a `T`, readable.
unsafe fn read<T: Copy>(at: usize) -> T {
    unsafe { std::ptr::with_exposed_provenance::<T>(at).read_unaligned() }
}

/// The multiple in force: 1.0 until every hook is in place.
fn multiple() -> f32 {
    f32::from_bits(MULTIPLE.load(Ordering::Acquire))
}

/// The multiple `asked` names, 1 to [`MOST`]; the game's 1 where unset,
/// and none where it is out of range.
fn multiple_of(asked: Option<i64>) -> Option<u8> {
    match asked {
        None => Some(1),
        Some(value) if (1..=MOST).contains(&value) => u8::try_from(value).ok(),
        Some(_) => None,
    }
}

/// A getter of a distance or a scale from its argument.
type Getter = extern "system" fn(usize) -> f32;

/// The game's function whose address `slot` holds, as a getter.
fn getter(slot: &AtomicUsize) -> Getter {
    unsafe { std::mem::transmute::<usize, Getter>(slot.load(Ordering::Acquire)) }
}

/// Whether the drawable at `this` is a tree's with a billboard type.
///
/// # Safety
///
/// `this` is a live drawable.
unsafe fn is_tree(this: usize) -> bool {
    let vtable = unsafe { read::<usize>(this) };
    vtable == TREE_AT.load(Ordering::Relaxed)
        && unsafe { read::<usize>(this + BILLBOARD_TYPE) } != 0
}

/// In place of the billboard distance's getter: a tree type's distance
/// lengthened; the game's where it has no type.
extern "system" fn model(metadata: usize) -> f32 {
    let distance = getter(&MODEL_AT)(metadata);
    let multiple = multiple();
    if metadata == 0 || multiple <= reach::SAME {
        return distance;
    }
    let lengthened = reach::billboard(distance, multiple);
    MODEL_TOLD.call_once(|| {
        tracing::info!(target: "host", distance, lengthened, multiple, "a tree type's billboard distance is lengthened (RAVANA_TREE_DISTANCE)");
    });
    lengthened
}

/// In place of the instance's visibility: its range through the
/// lengthened fade.
extern "system" fn instance(kind: u32, size: f32) -> f32 {
    let visibility = unsafe {
        std::mem::transmute::<usize, extern "system" fn(u32, f32) -> f32>(
            INSTANCE_AT.load(Ordering::Acquire),
        )
    };
    reach::visible_to(visibility(kind, size), multiple())
}

/// The drawable at `this`'s scale: a tree's multiplied, its `last`
/// distance's held so the fade starts by 480 m.
fn scale(this: usize, last: bool) -> f32 {
    let scale = getter(&SCALE_AT)(this);
    let multiple = multiple();
    if multiple <= reach::SAME || !unsafe { is_tree(this) } {
        return scale;
    }
    let lengthened = if last {
        reach::last_scale(scale, multiple, unsafe { read::<u32>(this + LAST) })
    } else {
        reach::scaled(scale, multiple)
    };
    SCALE_TOLD.call_once(|| {
        tracing::info!(target: "host", scale, lengthened, multiple, last, "a tree drawable's scale is lengthened (RAVANA_TREE_DISTANCE)");
    });
    lengthened
}

/// In place of the mesh levels' call of the drawable's scale.
extern "system" fn mesh(this: usize) -> f32 {
    scale(this, false)
}

/// In place of the last distance's call of the drawable's scale.
extern "system" fn fade(this: usize) -> f32 {
    scale(this, true)
}

/// The per-view choice: the drawable, the pass, the view, the scale and
/// the levels' output.
type Selection = extern "system" fn(usize, usize, usize, f32, usize) -> u64;

/// In place of the per-view choice: a tree's scale multiplied.
extern "system" fn selection(this: usize, pass: usize, view: usize, scale: f32, out: usize) -> u64 {
    let choose =
        unsafe { std::mem::transmute::<usize, Selection>(SELECTION_AT.load(Ordering::Acquire)) };
    let multiple = multiple();
    let scale = if multiple > reach::SAME && unsafe { is_tree(this) } {
        reach::scaled(scale, multiple)
    } else {
        scale
    };
    choose(this, pass, view, scale, out)
}

/// Four floats, a level each, as the bands' test reads them.
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy)]
struct Band([f32; 4]);

/// The bands' test: the region, the masks out, the levels, the origin,
/// their ends and their widths.
type Coverage = extern "system" fn(usize, usize, u32, usize, *const Band, *const Band) -> u64;

/// In place of the bands' test: the widths of every level but the last
/// widened, the game's left.
extern "system" fn coverage(
    region: usize,
    masks: usize,
    levels: u32,
    origin: usize,
    ends: *const Band,
    widths: *const Band,
) -> u64 {
    let test =
        unsafe { std::mem::transmute::<usize, Coverage>(COVERAGE_AT.load(Ordering::Acquire)) };
    let multiple = multiple();
    if multiple <= reach::SAME || !(2..=4).contains(&levels) || ends.is_null() || widths.is_null() {
        return test(region, masks, levels, origin, ends, widths);
    }
    let end = unsafe { ends.read() };
    let mut widened = unsafe { widths.read() };
    let below = usize::try_from(levels - 1).unwrap_or(0);
    for (width, end) in widened.0.iter_mut().zip(end.0).take(below) {
        *width = reach::band_width(end, *width, multiple);
    }
    test(region, masks, levels, origin, ends, &raw const widened)
}

/// The map query: the grid, the bounds, the groups' mask, the visitor and
/// whether it asks a point.
type Query = extern "system" fn(usize, usize, u32, usize, u8) -> u64;

/// Whether the bounds at `bounds` have a centre that is a number.
///
/// # Safety
///
/// `bounds` is 0 or two vectors of four floats.
unsafe fn centred(bounds: usize) -> bool {
    bounds != 0 && {
        let low = unsafe { read::<f32>(bounds) };
        let high = unsafe { read::<f32>(bounds + 16) };
        (low + high).is_finite()
    }
}

/// In place of the map query: a point's on the map store's grid for the
/// trees' group handed a copy of the grid whose tree mesh maps' spheres
/// are grown; any other the grid as it is.
extern "system" fn approach(grid: usize, bounds: usize, mask: u32, visit: usize, point: u8) -> u64 {
    let query = unsafe { std::mem::transmute::<usize, Query>(APPROACH_AT.load(Ordering::Acquire)) };
    let multiple = multiple();
    if multiple <= reach::SAME
        || point != 1
        || mask & TREES_MASK == 0
        || grid != MAP_GRID.load(Ordering::Relaxed)
        || !unsafe { centred(bounds) }
    {
        return query(grid, bounds, mask, visit, point);
    }
    let store = STORE_AT.load(Ordering::Relaxed);
    let revision = REVISION.load(Ordering::Acquire);
    REQUESTS.with(|cell| {
        let Ok(mut requests) = cell.try_borrow_mut() else {
            return query(grid, bounds, mask, visit, point);
        };
        match unsafe { maps::widened(grid, store, multiple, revision, &mut requests) } {
            Some(copy) => {
                let grown = maps::grown(&requests);
                MAPS_TOLD.call_once(|| {
                    tracing::info!(target: "host", grown, multiple, "the tree mesh maps' requests are grown (RAVANA_TREE_DISTANCE)");
                });
                query(copy.address(), bounds, mask, visit, point)
            }
            None => query(grid, bounds, mask, visit, point),
        }
    })
}

/// The group filter: the job, its output, the group and the rows in and
/// out.
type Filter = extern "system" fn(usize, usize, usize, *mut i32) -> u64;

/// In place of the group filter: a copy of the group whose tree groups'
/// ranges are lengthened; the group as it is where none is.
extern "system" fn activation(job: usize, out: usize, group: usize, count: *mut i32) -> u64 {
    let filter =
        unsafe { std::mem::transmute::<usize, Filter>(ACTIVATION_AT.load(Ordering::Acquire)) };
    let multiple = multiple();
    if multiple <= reach::SAME || group == 0 || count.is_null() {
        return filter(job, out, group, count);
    }
    let Ok(rows) = usize::try_from(unsafe { count.read() }) else {
        return filter(job, out, group, count);
    };
    let start = unsafe { read::<u32>(job + JOB_START) };
    let types = unsafe { read::<usize>(TYPES_AT.load(Ordering::Relaxed)) };
    let class = CLASS_AT.load(Ordering::Relaxed);
    ROWS.with(|cell| {
        let Ok(mut scratch) = cell.try_borrow_mut() else {
            return filter(job, out, group, count);
        };
        let Ok(start) = usize::try_from(start) else {
            return filter(job, out, group, count);
        };
        let copy = unsafe {
            groups::widened(group, start, rows, multiple, &mut scratch, (class, types))
        };
        match copy {
            Some(copy) => {
                GROUPS_TOLD.call_once(|| {
                    tracing::info!(target: "host", rows, multiple, "a tree group's activation range is lengthened (RAVANA_TREE_DISTANCE)");
                });
                filter(job, out, copy.address(), count)
            }
            None => filter(job, out, group, count),
        }
    })
}

/// The bounds writer: the grid, the slot, its box and its sphere.
type Bounds = extern "system" fn(usize, u32, usize, usize) -> u64;

/// In place of the bounds writer: the writer as it was, the map's change
/// counted where the grid is the map store's.
extern "system" fn bounds(grid: usize, slot: u32, area: usize, sphere: usize) -> u64 {
    let write = unsafe { std::mem::transmute::<usize, Bounds>(BOUNDS_AT.load(Ordering::Acquire)) };
    let answer = write(grid, slot, area, sphere);
    if grid == MAP_GRID.load(Ordering::Relaxed) {
        REVISION.fetch_add(1, Ordering::Release);
    }
    answer
}

/// The classing: the slot and its record.
type Classify = extern "system" fn(u32, usize) -> u64;

/// In place of the map's classing of a slot: the classing, its change
/// counted, which can change a slot's flags with no sphere written.
extern "system" fn classify(slot: u32, record: usize) -> u64 {
    let class =
        unsafe { std::mem::transmute::<usize, Classify>(CLASSIFY_AT.load(Ordering::Acquire)) };
    let answer = class(slot, record);
    REVISION.fetch_add(1, Ordering::Release);
    answer
}

/// Each call taken over with the function in its place and where the
/// game's is kept.
fn hooks() -> [(Call, usize, &'static AtomicUsize); 10] {
    [
        (MODEL, model as *const () as usize, &MODEL_AT),
        (REFRESH, model as *const () as usize, &MODEL_AT),
        (INSTANCE, instance as *const () as usize, &INSTANCE_AT),
        (MESH, mesh as *const () as usize, &SCALE_AT),
        (FADE, fade as *const () as usize, &SCALE_AT),
        (SELECTION, selection as *const () as usize, &SELECTION_AT),
        (COVERAGE, coverage as *const () as usize, &COVERAGE_AT),
        (APPROACH, approach as *const () as usize, &APPROACH_AT),
        (ACTIVATION, activation as *const () as usize, &ACTIVATION_AT),
        (CLASSIFY, classify as *const () as usize, &CLASSIFY_AT),
    ]
}

/// What the `call rel32` at `site` of the image at `base` calls; none
/// where the code there is no such call or cannot be read.
fn called(base: usize, site: usize) -> Option<usize> {
    let mut code = [0_u8; 5];
    if !ravana_sys::safe::read(base + site, &mut code) || code[0] != 0xE8 {
        return None;
    }
    let offset = i32::from_le_bytes([code[1], code[2], code[3], code[4]]);
    (base + site + 5).checked_add_signed(isize::try_from(offset).ok()?)
}

/// The first site of the image at `base` that is not as known, as its
/// offset: a call not calling its function, a checked piece of code that
/// differs, the bounds writer's start, or a slot of the tree drawable's
/// vtable not holding its function.
fn differs(base: usize) -> Option<usize> {
    if let Some(call) = CALLS
        .iter()
        .find(|call| called(base, call.site) != Some(base + call.target))
    {
        return Some(call.site);
    }
    if let Some(&(offset, _)) = CHECKED
        .iter()
        .find(|(offset, code)| !patch::holds(base + offset, code))
    {
        return Some(offset);
    }
    if !patch::holds(base + BOUNDS, &BOUNDS_START) {
        return Some(BOUNDS);
    }
    [
        (SELECTION_SLOT, SELECTION_CALLER),
        (SCALE_SLOT, MESH.target),
    ]
    .into_iter()
    .find(|&(slot, function)| {
        let mut bytes = [0_u8; 8];
        !ravana_sys::safe::read(base + TREE_VTABLE + slot, &mut bytes)
            || usize::from_le_bytes(bytes) != base + function
    })
    .map(|(slot, _)| TREE_VTABLE + slot)
}

/// Lengthens the trees' detail in the image at `base`, whose executable
/// hashes to `build`, by the multiple `RAVANA_TREE_DISTANCE` asks: every
/// site checked first and every hook placed before any acts; at 1 nothing
/// is written. Called before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    let Some(asked) = multiple_of(TREE_DISTANCE.get()) else {
        tracing::warn!(target: "host", asked = ?TREE_DISTANCE.get(), most = MOST, "the tree distance asked is not 1 to 10; trees keep the game's distance (RAVANA_TREE_DISTANCE)");
        return;
    };
    if asked <= 1 {
        return;
    }
    if build.and_then(ravana_title::hooks::hooks).is_none() {
        tracing::info!(target: "host", "this build is unknown to Ravana; trees keep the game's distance (RAVANA_TREE_DISTANCE)");
        return;
    }
    if let Some(offset) = differs(base) {
        tracing::warn!(target: "host", at = format_args!("{offset:#x}"), "the game's tree distances differ from the known build's; trees keep the game's distance (RAVANA_TREE_DISTANCE)");
        return;
    }
    MAP_GRID.store(base + MAP_STORE + GRID_IN_STORE, Ordering::Relaxed);
    STORE_AT.store(base + MAP_STORE, Ordering::Relaxed);
    CLASS_AT.store(base + GROUP_CLASS, Ordering::Relaxed);
    TYPES_AT.store(base + TYPES, Ordering::Relaxed);
    TREE_AT.store(base + TREE_VTABLE, Ordering::Relaxed);
    let hook = bounds as *const () as usize;
    if let Err(error) =
        unsafe { detour::detour(base + BOUNDS, &BOUNDS_START, &[], hook, &BOUNDS_AT) }
    {
        tracing::warn!(target: "host", %error, "the game's bounds writer could not be taken over; trees keep the game's distance (RAVANA_TREE_DISTANCE)");
        return;
    }
    for (call, hook, original) in hooks() {
        original.store(base + call.target, Ordering::Release);
        if let Err(error) = unsafe { patch::retarget(base + call.site, base + call.target, hook) } {
            tracing::warn!(target: "host", call = call.name, %error, "a call of the game's tree distances could not be taken over; trees keep the game's distance (RAVANA_TREE_DISTANCE)");
            return;
        }
    }
    MULTIPLE.store(f32::from(asked).to_bits(), Ordering::Release);
    tracing::info!(target: "host", multiple = asked, "trees keep their detail further out, their mesh's fade ending by 500 m (RAVANA_TREE_DISTANCE)");
}
