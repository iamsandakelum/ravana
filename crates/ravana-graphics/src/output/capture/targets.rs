//! The textures a kept frame drew: with `RAVANA_CAPTURE_TARGETS` set to
//! anything but 0, every texture copy that a list of a frame
//! `RAVANA_CAPTURE` keeps renders to, holds depth in, writes through
//! unordered access or copies into is noted as the list records, in the
//! order first written, and held, so the title cannot let it go before its
//! frame shows. At that frame's present each is copied back beside the
//! frame, its first level, and saved as
//! `frame-<process>-<frame>-t<order>-f<format>-<width>x<height>-a<address>.png`,
//! the title address in hexadecimal,
//! colours scaled by the 99.5th hundredth of what they hold and depth by
//! its range, so a pass whose output went wrong shows in what it wrote; a
//! line names each with the state and the list it was first wanted in,
//! and `frame-<process>-<frame>-calls.txt` keeps the order of the frame's
//! calls, each with its list and its stages' short hashes, the targets,
//! viewports and scissors each list sets, and the first writes among them, each
//! with the title address of the texture written,
//! so one texture is found in every kept frame whatever order the lists
//! first write in. With `RAVANA_CAPTURE_ONLY` naming title addresses, a
//! kept frame keeps only the textures at those addresses and no order of
//! calls, so a long burst can follow a few passes' outputs frame by frame.
//! Copying many textures back stalls the frame it keeps.

use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use ravana_core::switches::{Flag, Rule, Text};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_STATES, ID3D12Device, ID3D12GraphicsCommandList,
};

use super::Copy;
use crate::resource::copies::PcTexture;

/// Whether kept frames keep the textures they drew too:
/// `RAVANA_CAPTURE_TARGETS`, on when set to anything but 0.
static TARGETS: Flag = Flag::new("RAVANA_CAPTURE_TARGETS", Rule::SetNotZero);

/// The only textures kept frames keep, by title address in hexadecimal or
/// by shape as `f<format>-<width>x<height>`, comma-separated:
/// `RAVANA_CAPTURE_ONLY`.
static ONLY: Text = Text::new("RAVANA_CAPTURE_ONLY");

/// A texture `RAVANA_CAPTURE_ONLY` asks kept frames to keep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    /// The texture at this title address.
    At(u64),
    /// Every texture of this format, width and height.
    Shaped(u32, u64, u32),
}

impl Kept {
    /// Whether a texture at title address `address` of format `format`
    /// and `width` by `height` texels is the one asked.
    const fn holds(self, address: u64, (format, width, height): (u32, u64, u32)) -> bool {
        match self {
            Self::At(at) => at == address,
            Self::Shaped(f, w, h) => f == format && w == width && h == height,
        }
    }
}

/// The states that write a texture: render target, unordered access,
/// depth write, copy destination and resolve destination.
const WRITES: u32 = 0x4 | 0x8 | 0x10 | 0x400 | 0x1000;

/// The most textures one kept frame keeps.
const MOST: usize = 512;

/// The most lines of the order of calls, first writes and views read a
/// kept frame keeps.
const MOST_OPS: usize = 600_000;

/// The order of calls, first writes and views read of kept frames not
/// presented yet.
static OPS: Mutex<Ops> = Mutex::new(Ops {
    lines: Vec::new(),
    frame: 0,
    count: 0,
});

/// The lines of kept frames not presented yet, each with its frame, and
/// how many the newest frame given one has.
#[derive(Debug)]
struct Ops {
    /// The lines, each with its frame.
    lines: Vec<(u64, String)>,
    /// The newest frame given a line.
    frame: u64,
    /// The lines it has.
    count: usize,
}

/// A texture a kept frame wrote: the frame, the copy, the state it was
/// first wanted in and the number of the list that first wanted it so.
type Noted = (u64, Arc<PcTexture>, u32, u64);

/// The textures noted for kept frames not presented yet.
static NOTED: Mutex<Vec<Noted>> = Mutex::new(Vec::new());

/// Whether textures a list wants are noted for the frame being built:
/// the switch is on and `RAVANA_CAPTURE` keeps that frame.
pub(super) fn noting(frame: u64) -> bool {
    switched_on() && super::wanted(frame)
}

/// Whether kept frames keep the textures they drew too, as
/// `RAVANA_CAPTURE_TARGETS` says or the refresh trigger's `targets` since
/// (`crate::output::refresh`): where not, nothing is noted for any frame.
pub(super) fn switched_on() -> bool {
    TARGETS.on() || crate::output::refresh::targets()
}

/// The textures `text` names, comma-separated: shapes as
/// `f<format>-<width>x<height>` and title addresses in hexadecimal with or
/// without `0x`, the items that read as neither left out.
pub fn kept_of(text: &str) -> Vec<Kept> {
    text.split(',')
        .map(str::trim)
        .filter_map(kept_item)
        .collect()
}

/// The texture `item` names: a shape `f<format>-<width>x<height>` or a
/// title address in hexadecimal; none for anything else.
fn kept_item(item: &str) -> Option<Kept> {
    if let Some(shape) = item.strip_prefix('f')
        && let Some((format, size)) = shape.split_once('-')
    {
        let (width, height) = size.split_once('x')?;
        return Some(Kept::Shaped(
            format.parse().ok()?,
            width.parse().ok()?,
            height.parse().ok()?,
        ));
    }
    u64::from_str_radix(item.trim_start_matches("0x"), 16)
        .ok()
        .map(Kept::At)
}

/// The only textures kept frames keep, read once; empty for every
/// texture.
fn only() -> &'static [Kept] {
    static ONLY_KEPT: OnceLock<Vec<Kept>> = OnceLock::new();
    ONLY_KEPT.get_or_init(|| ONLY.get().map_or_else(Vec::new, kept_of))
}

/// Whether `RAVANA_CAPTURE_ONLY` narrows what kept frames keep, so each
/// texture kept is saved with its raw bytes too.
pub(super) fn narrowed() -> bool {
    !only().is_empty()
}

/// Whether the frame being built, `frame`, is kept with its textures and
/// its order of calls: noted, and no `RAVANA_CAPTURE_ONLY` narrowing what
/// it keeps.
pub(super) fn listing(frame: u64) -> bool {
    noting(frame) && only().is_empty()
}

/// Whether `copy` is one `RAVANA_CAPTURE_ONLY` names, by address or
/// shape; every copy is where it names none.
pub(super) fn asked(copy: &PcTexture) -> bool {
    let kept = only();
    if kept.is_empty() {
        return true;
    }
    let shape = unsafe { copy.texture().GetDesc() };
    let own = (copy.format(), shape.Width, shape.Height);
    kept.iter()
        .any(|asked| asked.holds(copy.title_address(), own))
}

/// Whether the frame being built is kept with its textures and its order
/// of calls, with no `RAVANA_CAPTURE_ONLY` narrowing what it keeps.
pub fn listing_now() -> bool {
    listing(crate::queue::presents() + 1)
}

/// Notes `copy`, which list number `list` wants in `state`, when that
/// state writes it and the frame being built is one kept, and it is one
/// `RAVANA_CAPTURE_ONLY` names, by address or shape, where it names any:
/// once a frame, in the order first written, at most 512 a frame.
pub fn note(copy: &Arc<PcTexture>, state: u32, list: u64) {
    if state & WRITES == 0 {
        return;
    }
    let frame = crate::queue::presents() + 1;
    if !noting(frame) {
        return;
    }
    if !asked(copy) {
        return;
    }
    let shape = unsafe { copy.texture().GetDesc() };
    let mut noted = NOTED.lock().unwrap_or_else(PoisonError::into_inner);
    let known = noted
        .iter()
        .any(|(at, held, _, _)| *at == frame && Arc::ptr_eq(held, copy));
    let count = noted.iter().filter(|(at, _, _, _)| *at == frame).count();
    if !known && count < MOST {
        noted.push((frame, Arc::clone(copy), state, list));
        drop(noted);
        let line = format!(
            "list {list} writes t{count:03} f{} {}x{} in state {state:#x} at {:#x}",
            copy.format(),
            shape.Width,
            shape.Height,
            copy.title_address()
        );
        add_op(frame, line);
    }
}

/// Adds `line` to the order of calls and first writes of `frame`, within
/// the most a frame keeps.
pub(super) fn add_op(frame: u64, line: String) {
    let mut ops = OPS.lock().unwrap_or_else(PoisonError::into_inner);
    let count = match frame.cmp(&ops.frame) {
        std::cmp::Ordering::Equal => ops.count,
        std::cmp::Ordering::Greater => {
            ops.frame = frame;
            ops.count = 0;
            0
        }
        std::cmp::Ordering::Less => ops.lines.iter().filter(|(at, _)| *at == frame).count(),
    };
    if count < MOST_OPS {
        ops.lines.push((frame, line));
        if frame == ops.frame {
            ops.count += 1;
        }
    }
}

/// Adds a call list number `list` records, as `what` tells it, to the
/// order of calls and first writes of the frame being built when it is one
/// kept with its order of calls.
pub fn op(list: u64, what: impl FnOnce() -> String) {
    let frame = crate::queue::presents() + 1;
    if listing(frame) {
        add_op(frame, format!("list {list} {}", what()));
    }
}

/// Writes the order of calls and first writes of frame `number` beside its
/// pictures, as `frame-<process>-<frame>-calls.txt`, those of earlier
/// frames let go.
fn write_ops(number: u64) {
    let lines: Vec<String> = {
        let mut ops = OPS.lock().unwrap_or_else(PoisonError::into_inner);
        let (now, later): (Vec<_>, Vec<_>) = ops.lines.drain(..).partition(|(at, _)| *at <= number);
        ops.lines = later;
        now.into_iter()
            .filter(|(at, _)| *at == number)
            .map(|(_, line)| line)
            .collect()
    };
    if lines.is_empty() {
        return;
    }
    let Ok(config) = ravana_core::Config::load(&ravana_core::ConfigOverrides::default()) else {
        return;
    };
    let name = format!("frame-{}-{number}-calls.txt", std::process::id());
    let path = config.logs_dir().join(name);
    if let Err(error) = std::fs::write(
        &path,
        lines.join(
            "
",
        ),
    ) {
        tracing::warn!(target: "host", %error, "the calls of a kept frame could not be written");
    }
}

/// Records into `list`, on `device`, copies of the textures noted for
/// frame `number` as it is presented, each left in the state the lists
/// left it in, a copy the title's barriers lay out taken to the common
/// layout and back around its copy, those noted for earlier frames let
/// go; the copies, each named by its order, format and size.
pub fn record(device: &ID3D12Device, list: &ID3D12GraphicsCommandList, number: u64) -> Vec<Copy> {
    let taken: Vec<Noted> = {
        let mut noted = NOTED.lock().unwrap_or_else(PoisonError::into_inner);
        let (now, later): (Vec<Noted>, Vec<Noted>) =
            noted.drain(..).partition(|(at, _, _, _)| *at <= number);
        *noted = later;
        now.into_iter()
            .filter(|(at, _, _, _)| *at == number)
            .collect()
    };
    write_ops(number);
    let mut copies = Vec::with_capacity(taken.len());
    for (order, (_, copy, first, writer)) in taken.iter().enumerate() {
        let site = crate::resource::shared::Refusal::Capture;
        if crate::resource::shared::refuses(copy, site) {
            continue;
        }
        let state = D3D12_RESOURCE_STATES(copy.state().cast_signed());
        let format = copy.format();
        let (there, back) =
            crate::list::barrier::laid::bracket(copy, crate::list::barrier::laid::ACCESS_ANY);
        crate::list::barrier::laid::record_textures(list, &there);
        let made = Copy::record(device, list, (copy.texture(), state), format, false);
        crate::list::barrier::laid::record_textures(list, &back);
        let Some(mut made) = made else {
            continue;
        };
        let shape = unsafe { copy.texture().GetDesc() };
        made.tag = Some(format!(
            "t{order:03}-f{format}-{}x{}-a{:x}",
            shape.Width,
            shape.Height,
            copy.title_address()
        ));
        made.writer = Some(*writer);
        tracing::info!(target: "host", frame = number, order, format, width = shape.Width, height = shape.Height, first_state = format_args!("{first:#x}"), list = writer, "a texture the kept frame drew");
        copies.push(made);
    }
    copies
}
