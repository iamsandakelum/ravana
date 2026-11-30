//! One of the game's textures and the PC textures behind it. A texture the
//! GPU writes has one PC texture, made with it and kept. One the CPU
//! writes, one the guard cannot stand in for and, with
//! `RAVANA_TEXTURE_GATE=0`, every one gets a whole PC texture at its first
//! view, kept. The others, filled from title memory, get theirs only once
//! their memory is mapped and the room gate admits them, holding the
//! levels from the smallest first level their views show; meanwhile their
//! views show the guard, and a fill no submission waits for fills them.
//! Once filled and mapped for every list, the guard's views give way to
//! theirs. A view that needs levels the texture does not hold gets another
//! PC texture that holds them; views already made keep theirs. A copy into
//! the texture makes it whole and kept. A texture whose memory the game
//! unmaps goes after a while and comes back with its memory.

use std::ffi::c_void;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ravana_formats::{Swizzle, Texture, TextureDesc};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DESC1, ID3D12Device10, ID3D12Resource,
};
use windows::core::Interface;

use super::room::{self, Ask, Block};
use super::{Counter, count, guard, levels, now_ms, sweep};
use crate::group::{self, Key, Shape};
use crate::resource::Held;
use crate::texture::{self, Formats, HostTexture, How, Unmade};
use crate::timeline::Stamp;
use crate::views::Views;

/// Texels of a whole texture past which the guard does not stand in for
/// it: a view torn between the guard and the texture would read past the
/// guard's heap.
pub(super) const GUARD_COVER: u64 = 60 << 20;

/// Milliseconds within which a texture let go to make room and wanted
/// again is kept from being let go so again.
const QUICK_RETURN_MS: u64 = 2000;

/// Milliseconds such a texture is kept.
const PROTECTED_MS: u64 = 60_000;

/// What a residence's PC textures are made for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Class {
    /// Rendered to, a depth buffer or written by shaders: made with the
    /// resource, whole, and kept.
    Written,
    /// Linear, written by the CPU: made at the first view, whole, kept.
    CpuWritten,
    /// One the guard cannot stand in for, or any with the gate off: made at
    /// the first view, whole, kept.
    Eager,
    /// Filled from title memory: made once mapped and admitted, from the
    /// levels its views show, and let go when its memory goes.
    Filled,
}

/// Why a residence waits for a PC texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Why {
    /// Its memory is not mapped: a mapping or write of it wakes it.
    Unmapped,
    /// The gate found no room, or no mapped block had any.
    Room,
    /// The allowance or the backlog of fills held it back.
    Paced,
}

/// A PC texture a residence waits for.
#[derive(Debug, Clone, Copy)]
struct Want {
    /// Why it waits.
    why: Why,
    /// Who asks for it.
    ask: Ask,
    /// When it began to wait, in milliseconds.
    since: u64,
}

/// A group of shader-visible views of the texture.
#[derive(Debug)]
struct Group {
    /// What it shows.
    key: Key,
    /// Its slots.
    slots: Range<u32>,
    /// The PC texture it shows, by its place among the residence's;
    /// `None` while it shows the guard.
    shows: Option<usize>,
}

/// What a residence holds, under its lock.
#[derive(Debug, Default)]
struct Inner {
    /// Its PC textures, the newest last.
    textures: Vec<Arc<HostTexture>>,
    /// Its groups of views.
    groups: Vec<Group>,
    /// The PC texture it waits for, if any.
    want: Option<Want>,
    /// The smallest first level a read group of it shows.
    first: Option<u32>,
    /// Whether work writes it, which keeps it whole and kept.
    written: bool,
    /// Whether its memory is the CPU's own, never let go for being
    /// unmapped.
    private: bool,
    /// The lists it is on.
    lists: Lists,
    /// Flips to its newest texture wait for the GPU to pass this.
    after: Stamp,
    /// When its first PC texture was asked for, in milliseconds, until a
    /// view shows one.
    asked: Option<u64>,
}

/// The lists of the residency thread and the sweep a residence is on.
#[derive(Debug, Default, Clone, Copy)]
struct Lists {
    /// The residency thread's queue of those waiting for room.
    queued: bool,
    /// The residency thread's flips.
    pending: bool,
    /// The sweep's list.
    listed: bool,
}

/// Fills to queue and work to do once a residence's lock is let go.
#[derive(Debug, Default)]
struct Todo {
    /// Fills, each with the game's texture held for it.
    fills: Vec<(Arc<HostTexture>, Held)>,
    /// Whether to ask the gate for the texture it waits for.
    admit: bool,
}

/// How a texture's memory is mapped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mapped {
    /// Every page is in an arena.
    Yes,
    /// Not in arenas, but the CPU may read it.
    Private,
    /// Not all of it can be read.
    No,
}

/// What the sweep weighs a texture by when room is wanted.
#[derive(Debug, Clone, Copy)]
pub(super) struct Look {
    /// Whether its first held page is unmapped.
    pub(super) unmapped: bool,
    /// The block its newest texture lies in, if placed.
    pub(super) block: Option<usize>,
    /// When a view or copy last used it, in milliseconds.
    pub(super) used: u64,
}

/// One of the game's textures and the PC textures behind it.
#[derive(Debug)]
pub(crate) struct Residence {
    /// The console texture.
    desc: TextureDesc,
    /// Its first byte in title memory.
    address: u64,
    /// The game's resource, 0 once it is being let go.
    resource: AtomicUsize,
    /// Its formats on the PC.
    formats: Formats,
    /// The PC description of all of it.
    full: D3D12_RESOURCE_DESC1,
    /// Its console layout, when known.
    layout: Option<Texture>,
    /// What its PC textures are made for.
    class: Class,
    /// What it holds.
    inner: Mutex<Inner>,
    /// When a view or copy last used it, in milliseconds.
    used: AtomicU64,
    /// When its first held page was first seen unmapped, in milliseconds
    /// plus 1; 0 while mapped.
    unmapped_since: AtomicU64,
    /// When it was let go to make room, in milliseconds plus 1.
    evicted_at: AtomicU64,
    /// Until when it is not let go to make room, in milliseconds.
    protected_until: AtomicU64,
}

/// Texels of `full` with every level and slice: a third more than level
/// 0's at most.
fn texels(full: &D3D12_RESOURCE_DESC1) -> u64 {
    full.Width * u64::from(full.Height) * u64::from(full.DepthOrArraySize.max(1)) * 4 / 3
}

/// The class of console texture `desc`, described on the PC as `full`
/// and laid out as `layout`, `written` when its PC texture came with it.
fn class_of(
    desc: &TextureDesc,
    full: &D3D12_RESOURCE_DESC1,
    layout: Option<&Texture>,
    written: bool,
) -> Class {
    if written || texture::written_on_gpu(desc.flags) {
        return Class::Written;
    }
    let Some(layout) = layout else {
        return Class::Eager;
    };
    if layout.swizzle == Swizzle::LINEAR {
        return Class::CpuWritten;
    }
    if !super::gate() || desc.samples > 1 || texels(full) > GUARD_COVER {
        return Class::Eager;
    }
    Class::Filled
}

/// The D3D12 description of `full`.
fn plain(full: &D3D12_RESOURCE_DESC1) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: full.Dimension,
        Alignment: full.Alignment,
        Width: full.Width,
        Height: full.Height,
        DepthOrArraySize: full.DepthOrArraySize,
        MipLevels: full.MipLevels,
        Format: full.Format,
        SampleDesc: full.SampleDesc,
        Layout: full.Layout,
        Flags: full.Flags,
    }
}

/// Writes the views of read group `key` over `slots` showing `texture`,
/// relative to the first level it holds.
fn show_real(views: &Views, key: &Key, slots: &Range<u32>, texture: &HostTexture) {
    let shape = levels::relative(&key.shape, texture.base());
    let all = group::shader_resource_views(&shape, key.format, key.mapping);
    for (index, words) in slots.clone().zip(all) {
        views.shader_resource(
            index,
            Some(texture.resource()),
            &group::shader_resource_desc(words),
        );
    }
    texture.show();
}

/// Whether a PC texture of `inner` holds level `mip`.
fn holds(inner: &Inner, mip: u32) -> bool {
    inner.textures.iter().any(|texture| texture.base() <= mip)
}

/// The newest PC texture of `inner`, by its place, that holds level `mip`,
/// is filled and may be shown to lists already on the card.
fn ready_for(inner: &Inner, mip: u32) -> Option<usize> {
    if !inner.after.passed() {
        return None;
    }
    inner
        .textures
        .iter()
        .enumerate()
        .rev()
        .find(|(_, texture)| texture.base() <= mip && texture.filled() && texture.mapped(false))
        .map(|(index, _)| index)
}

/// Writes the guard's views of read group `key` over `slots`, else views of
/// nothing.
fn show_guard(views: &Views, key: &Key, slots: &Range<u32>) {
    if !guard::show(views, key, slots) {
        group::empty(*key, slots);
    }
}

/// Shows every read group of `inner` showing the guard the newest ready PC
/// texture that holds its first level, with a mapping round run first when
/// `map`; whether a group still waits for one that is not ready.
fn settle(inner: &mut Inner, map: bool) -> bool {
    let Some(views) = crate::title::title().views() else {
        return true;
    };
    if map {
        for texture in inner.textures.iter().filter(|texture| texture.filled()) {
            texture.map();
        }
    }
    let mut waiting = false;
    let mut flipped = false;
    let ready: Vec<(usize, u32)> = inner
        .textures
        .iter()
        .enumerate()
        .filter(|(_, texture)| texture.filled() && texture.mapped(false))
        .map(|(index, texture)| (index, texture.base()))
        .collect();
    let after = inner.after.passed();
    let Inner {
        textures, groups, ..
    } = &mut *inner;
    for group in groups
        .iter_mut()
        .filter(|group| group.shows.is_none() && !group.key.writable)
    {
        let mip = group.key.shape.mip;
        let newest = ready
            .iter()
            .rev()
            .find(|&&(_, base)| base <= mip)
            .map(|&(index, _)| index);
        let shown = newest
            .filter(|_| after)
            .and_then(|index| Some((index, textures.get(index)?)));
        if let Some((index, texture)) = shown {
            show_real(views, &group.key, &group.slots, texture);
            group.shows = Some(index);
            flipped = true;
        } else {
            waiting |= textures.iter().any(|texture| texture.base() <= mip);
        }
    }
    if flipped {
        crate::directory::publish();
        if let Some(asked) = inner.asked.take() {
            super::first_shown(now_ms().saturating_sub(asked));
        }
    }
    waiting
}

impl Residence {
    /// The residence of console texture `desc` at `address`, holding
    /// `written`, its PC texture made with it, if any; `None` when the PC
    /// cannot describe it.
    pub(crate) fn new(
        desc: TextureDesc,
        address: u64,
        written: Option<Arc<HostTexture>>,
    ) -> Option<Self> {
        let (formats, full) = texture::formats(&desc)?;
        let layout = Texture::new(&desc, crate::pipes()).ok();
        let class = class_of(&desc, &full, layout.as_ref(), written.is_some());
        if let Some(texture) = &written {
            texture.show();
        }
        if class == Class::Eager {
            count(Counter::Eager, 1);
        }
        Some(Self {
            desc,
            address,
            resource: AtomicUsize::new(0),
            formats,
            full,
            layout,
            class,
            inner: Mutex::new(Inner {
                textures: written.into_iter().collect(),
                written: class == Class::Written,
                ..Inner::default()
            }),
            used: AtomicU64::new(now_ms()),
            unmapped_since: AtomicU64::new(0),
            evicted_at: AtomicU64::new(0),
            protected_until: AtomicU64::new(0),
        })
    }

    /// Notes the game's resource the residence is of.
    pub(crate) fn adopt(&self, resource: *mut c_void) {
        self.resource.store(resource.addr(), Ordering::Release);
    }

    /// The game's resource is being let go: nothing more is held of it.
    pub(crate) fn orphan(&self) {
        let mut inner = self.lock();
        self.resource.store(0, Ordering::Release);
        inner.want = None;
    }

    /// The bytes of its console layout, 0 when unknown.
    pub(crate) fn bytes(&self) -> u64 {
        self.layout.as_ref().map_or(0, |layout| layout.size)
    }

    /// Whether the CPU writes it: a linear texture.
    pub(crate) fn cpu_written(&self) -> bool {
        self.class == Class::CpuWritten
    }

    /// The D3D12 description of all of it.
    pub(crate) fn full(&self) -> D3D12_RESOURCE_DESC {
        plain(&self.full)
    }

    /// Its lock.
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A reference to the game's resource for a fill, taken under `_inner`,
    /// the lock [`Residence::orphan`] takes; `None` once it is let go.
    fn held(&self, _inner: &Inner) -> Option<Held> {
        let resource = self.resource.load(Ordering::Acquire);
        if resource == 0 {
            return None;
        }
        unsafe { Held::try_new(std::ptr::with_exposed_provenance_mut(resource)) }
    }

    /// Notes a use now.
    fn touch(&self) {
        self.used.store(now_ms(), Ordering::Relaxed);
    }

    /// The first byte and bytes of what a PC texture holding the levels from
    /// `base` on is filled from.
    fn held_range(&self, base: u32) -> Option<(u64, u64)> {
        let layout = self.layout.as_ref()?;
        if base == 0 {
            return Some((self.address, layout.size));
        }
        let plane = layout.planes.first()?;
        Some((self.address + plane.offset, plane.layout.bytes_from(base)))
    }

    /// How the memory a PC texture holding the levels from `base` on is
    /// filled from is mapped.
    fn mapped(&self, base: u32) -> Mapped {
        let Some((start, bytes)) = self.held_range(base) else {
            return Mapped::No;
        };
        if bytes == 0 {
            return Mapped::Yes;
        }
        let directory = crate::title::title().directory();
        let first = start >> crate::directory::PAGE_BITS;
        let last = (start + bytes - 1) >> crate::directory::PAGE_BITS;
        let arenas = (first..=last)
            .all(|page| usize::try_from(page).is_ok_and(|page| directory.entry(page) != 0));
        if arenas {
            return Mapped::Yes;
        }
        let readable = usize::try_from(start)
            .ok()
            .zip(usize::try_from(bytes).ok())
            .is_some_and(|(start, bytes)| ravana_sys::vm::readable(start, bytes));
        if readable {
            Mapped::Private
        } else {
            Mapped::No
        }
    }

    /// The first console level a PC texture made now would hold.
    fn base(&self, inner: &Inner) -> u32 {
        if inner.written || self.class != Class::Filled {
            return 0;
        }
        let (Some(first), Some(layout)) = (inner.first, self.layout.as_ref()) else {
            return 0;
        };
        levels::base(&self.desc, layout, first)
    }

    /// The bytes a PC texture of `pc` takes and where they come from;
    /// `None` when the card does not answer.
    fn cost(pc: &D3D12_RESOURCE_DESC1) -> Option<(u64, Block)> {
        let device: ID3D12Device10 = crate::host::host()?.device().cast().ok()?;
        if let Some(size) = crate::vram::placed_size(&device, pc) {
            let block = if crate::vram::fits_ripe(size) {
                Block::Fits
            } else {
                Block::New
            };
            return Some((size, block));
        }
        let info = unsafe { device.GetResourceAllocationInfo2(0, 1, pc, None) };
        (info.SizeInBytes != u64::MAX).then_some((info.SizeInBytes, Block::Committed))
    }

    /// Notes that it waits for `why`, asked by `ask`, queued for the
    /// residency thread unless its memory is unmapped.
    fn wait(self: &Arc<Self>, inner: &mut Inner, why: Why, ask: Ask) {
        let since = inner.want.map_or_else(now_ms, |want| want.since);
        inner.want = Some(Want { why, ask, since });
        if why != Why::Unmapped && !inner.lists.queued {
            inner.lists.queued = true;
            super::queue(self, ask == Ask::Growth);
        }
    }

    /// The thread took it from its queue.
    pub(super) fn dequeued(&self) {
        self.lock().lists.queued = false;
    }

    /// Whether it waits on room or pacing, for the thread's admission.
    pub(super) fn waits_for_room(&self) -> bool {
        self.lock()
            .want
            .is_some_and(|want| want.why != Why::Unmapped)
    }

    /// Asks the gate for the PC texture it waits for and makes it, queuing
    /// its fill; `figures` are what the gate weighs it against, kept up to
    /// date. The refusal, if any.
    pub(super) fn admit(self: &Arc<Self>, figures: &mut room::Figures) -> Option<room::Refusal> {
        let mut todo = Todo::default();
        let refusal = {
            let mut inner = self.lock();
            self.admit_locked(&mut inner, figures, &mut todo)
        };
        self.finish(todo);
        refusal
    }

    /// [`Residence::admit`] under the lock.
    fn admit_locked(
        self: &Arc<Self>,
        inner: &mut Inner,
        figures: &mut room::Figures,
        todo: &mut Todo,
    ) -> Option<room::Refusal> {
        let want = inner.want?;
        if self.resource.load(Ordering::Acquire) == 0 {
            inner.want = None;
            return None;
        }
        let base = self.base(inner);
        let mapped = self.mapped(base);
        if mapped == Mapped::No {
            self.wait(inner, Why::Unmapped, want.ask);
            return None;
        }
        let pc = texture::levels_from(&self.full, base);
        let Some((bytes, block)) = Self::cost(&pc) else {
            self.wait(inner, Why::Room, want.ask);
            return Some(room::Refusal::Real);
        };
        if let Err(refusal) = room::admit(bytes, block, want.ask, figures, now_ms()) {
            let why = match refusal {
                room::Refusal::Paced | room::Refusal::Backlog => Why::Paced,
                _ => Why::Room,
            };
            self.wait(inner, why, want.ask);
            return Some(refusal);
        }
        let how = How {
            shelf: crate::vram::Shelf::Plain,
            ripe: true,
        };
        match texture::make_from(&self.desc, self.formats, &self.full, base, 0, how) {
            Ok(made) => {
                figures.held += bytes;
                figures.backlog += bytes;
                if want.ask == Ask::Growth {
                    count(Counter::Grown, 1);
                }
                if want.ask == Ask::Return {
                    count(Counter::Returned, 1);
                    let evicted = self.evicted_at.load(Ordering::Relaxed);
                    if evicted != 0 && now_ms() + 1 < evicted + QUICK_RETURN_MS {
                        self.protected_until
                            .store(now_ms() + PROTECTED_MS, Ordering::Relaxed);
                    }
                }
                super::admitted(&self.full, base, made.bytes());
                inner.private = mapped == Mapped::Private;
                inner.want = None;
                inner.textures.push(Arc::clone(&made));
                if !inner.lists.listed {
                    inner.lists.listed = true;
                    sweep::list(self);
                }
                if let Some(held) = self.held(inner) {
                    todo.fills.push((made, held));
                }
                None
            }
            Err(Unmade::Unripe) => {
                self.wait(inner, Why::Room, want.ask);
                Some(room::Refusal::Real)
            }
            Err(Unmade::Refused) => {
                count(Counter::Refused, 1);
                inner.want = None;
                Some(room::Refusal::Real)
            }
        }
    }

    /// Queues `todo`'s fills and asks the gate when it says to; done once
    /// the lock is let go.
    fn finish(self: &Arc<Self>, todo: Todo) {
        for (texture, held) in todo.fills {
            crate::upload::enqueue(texture, self.desc, self.address, Some(held));
        }
        if todo.admit {
            let _ = self.admit(&mut room::figures());
        }
    }

    /// Makes a whole PC texture now for `why`, kept for good unless the
    /// residence is filled, its fill waited for by the work submitted after
    /// it.
    fn make_whole(
        &self,
        inner: &mut Inner,
        todo: &mut Todo,
        why: Counter,
    ) -> Option<Arc<HostTexture>> {
        count(why, 1);
        if super::described(why) {
            tracing::debug!(
                target: "d3d12",
                why = ?why,
                class = ?self.class,
                width = self.desc.width,
                height = self.desc.height,
                depth_or_array = self.desc.depth_or_array,
                mips = self.desc.mips,
                format = self.desc.format,
                layout = format_args!("{:#x}", self.desc.layout),
                flags = format_args!("{:#x}", self.desc.flags),
                address = format_args!("{:#x}", self.address),
                "a texture made whole at once"
            );
        }
        let blocks = if self.class == Class::Filled && !inner.written {
            crate::vram::Shelf::Plain
        } else {
            crate::vram::Shelf::Kept
        };
        let how = How {
            shelf: blocks,
            ripe: false,
        };
        let made = texture::make_from(&self.desc, self.formats, &self.full, 0, 0, how).ok()?;
        let _ = room::admit(
            made.bytes(),
            Block::Fits,
            Ask::Forced,
            &room::figures(),
            now_ms(),
        );
        made.show();
        inner.textures.push(Arc::clone(&made));
        if let Some(held) = self.held(inner) {
            todo.fills.push((Arc::clone(&made), held));
        }
        Some(made)
    }

    /// Notes `texture` read directly: shown, its fill queued again to be
    /// waited for when it has not been filled yet.
    fn read_directly(&self, inner: &Inner, texture: &Arc<HostTexture>, todo: &mut Todo) {
        if texture.shown() {
            return;
        }
        texture.show();
        if !texture.filled()
            && let Some(held) = self.held(inner)
        {
            todo.fills.push((Arc::clone(texture), held));
        }
    }

    /// The PC texture a writable view or a copy into the texture writes:
    /// whole and kept, its newest when that is whole, else made now; the
    /// others go, their groups showing the guard until it may be shown.
    fn written_texture(
        self: &Arc<Self>,
        inner: &mut Inner,
        todo: &mut Todo,
    ) -> Option<Arc<HostTexture>> {
        let newest = inner
            .textures
            .last()
            .filter(|newest| newest.base() == 0)
            .cloned();
        let whole = if let Some(newest) = newest {
            newest
        } else {
            let was = inner.written;
            inner.written = true;
            let Some(made) = self.make_whole(inner, todo, Counter::WholeWritten) else {
                inner.written = was;
                return None;
            };
            made
        };
        inner.written = true;
        self.read_directly(inner, &whole, todo);
        if inner.textures.len() == 1 {
            return Some(whole);
        }
        let kept = inner
            .textures
            .iter()
            .position(|texture| Arc::ptr_eq(texture, &whole))?;
        let views = crate::title::title().views();
        for group in &mut inner.groups {
            match group.shows {
                Some(index) if index == kept => group.shows = Some(0),
                Some(_) => {
                    if let Some(views) = views
                        && !group.key.writable
                    {
                        show_guard(views, &group.key, &group.slots);
                    }
                    group.shows = None;
                }
                None => {}
            }
        }
        crate::directory::publish();
        let stamp = Stamp::now();
        let others: Vec<Arc<HostTexture>> = std::mem::take(&mut inner.textures)
            .into_iter()
            .filter(|texture| !Arc::ptr_eq(texture, &whole))
            .collect();
        inner.textures.push(Arc::clone(&whole));
        inner.after = stamp;
        sweep::retire(others, stamp);
        count(Counter::Regrown, 1);
        self.mark_pending(inner);
        Some(whole)
    }

    /// Queues it for the residency thread's flips.
    fn mark_pending(self: &Arc<Self>, inner: &mut Inner) {
        if !inner.lists.pending {
            inner.lists.pending = true;
            super::pending(self);
        }
    }

    /// The T# of view `desc` of the texture, writable or not, with its
    /// group made the first time; `resource` is the game's texture, for
    /// the trace. `None` when the view cannot be made.
    pub(crate) fn view(
        self: &Arc<Self>,
        resource: *mut c_void,
        desc: &[u32; 10],
        writable: bool,
    ) -> Option<[u32; 8]> {
        let views = crate::descriptor::ready_views()?;
        self.touch();
        let full = self.full();
        let layers = u32::from(full.DepthOrArraySize);
        let own = self.formats.view_format(desc[0]);
        let (shape, format, mapping) = if writable {
            let shape = Shape::of_unordered_access(desc, layers)?;
            (shape, group::writable(own), crate::view::IDENTITY)
        } else {
            let format = group::readable(own);
            let shape = Shape::of_shader_resource(desc, layers)?;
            let plane = shape.plane.max(group::plane(format));
            (Shape { plane, ..shape }, format, desc[2])
        };
        let mut todo = Todo::default();
        let first = {
            let mut inner = self.lock();
            self.find_or_add(
                &mut inner,
                views,
                shape,
                [format, mapping],
                writable,
                desc,
                &mut todo,
            )
        };
        self.finish(todo);
        let first = first?;
        crate::trace::note_group(
            first,
            crate::trace::Shown {
                resource: resource.addr() as u64,
                format,
                size: [u32::try_from(full.Width).unwrap_or(u32::MAX), full.Height],
                written: self.class == Class::Written,
            },
        );
        Some(group::words(
            first,
            &full,
            &shape,
            self.address,
            [format, mapping],
            writable,
        ))
    }

    /// The first slot of the group of `shape` in `format` with `mapping`,
    /// writable or not, for view `desc`, made the first time; `None` when
    /// the card would not take the view.
    #[expect(clippy::too_many_arguments, reason = "the parts of one view")]
    fn find_or_add(
        self: &Arc<Self>,
        inner: &mut Inner,
        views: &Views,
        shape: Shape,
        [format, mapping]: [u32; 2],
        writable: bool,
        desc: &[u32; 10],
        todo: &mut Todo,
    ) -> Option<u32> {
        let written = if writable {
            Some(self.written_texture(inner, todo)?)
        } else {
            None
        };
        let shown = written.as_ref().map(|texture| {
            texture.twin().map_or_else(
                || texture.resource().clone(),
                |twin| twin.resource().clone(),
            )
        });
        let checked = shown
            .as_ref()
            .map_or_else(|| self.full(), |shown| unsafe { shown.GetDesc() });
        if !crate::descriptor::fits(&self.formats, &checked, &shape, format, writable, desc) {
            return None;
        }
        let key = Key {
            shape,
            format,
            mapping,
            writable,
        };
        let found = inner
            .groups
            .iter()
            .find(|group| group.key == key)
            .map(|group| group.slots.start);
        if found.is_some() {
            return found;
        }
        self.add_group(inner, views, key, shown.as_ref(), todo)
    }

    /// Makes the group `key` names, its slots showing `writes` when it is
    /// writable, else the newest ready PC texture that holds its first level
    /// or the guard; its first slot.
    fn add_group(
        self: &Arc<Self>,
        inner: &mut Inner,
        views: &Views,
        key: Key,
        writes: Option<&ID3D12Resource>,
        todo: &mut Todo,
    ) -> Option<u32> {
        let count_of = if key.writable {
            1
        } else {
            group::shader_resource_views(&key.shape, key.format, key.mapping).len()
        };
        let slots = crate::views::reserve(u32::try_from(count_of).ok()?)?;
        crate::descriptor::count_group();
        if let Some(writes) = writes {
            let index = inner.textures.len().checked_sub(1)?;
            inner.textures.get(index)?.map();
            let pc =
                group::unordered_access_desc(group::unordered_access_view(&key.shape, key.format));
            views.unordered(slots.start, Some(writes), &pc);
            crate::directory::publish();
            inner.groups.push(Group {
                key,
                slots: slots.clone(),
                shows: Some(index),
            });
            return Some(slots.start);
        }
        let mip = key.shape.mip;
        inner.first = Some(inner.first.map_or(mip, |first| first.min(mip)));
        let deferred =
            self.class == Class::Filled && !inner.written && guard::stands_in(key.shape.dimension);
        if !deferred && inner.textures.is_empty() {
            self.make_whole(inner, todo, Counter::WholeFirstView);
        }
        let shows = if deferred {
            super::group_seen(mip);
            ready_for(inner, mip)
        } else {
            let index = inner.textures.len().checked_sub(1);
            if let Some(texture) = index.and_then(|index| inner.textures.get(index)) {
                texture.map();
            }
            index
        };
        if let Some(texture) = shows.and_then(|index| inner.textures.get(index)) {
            show_real(views, &key, &slots, texture);
        } else {
            show_guard(views, &key, &slots);
            count(Counter::GuardGroups, 1);
        }
        crate::directory::publish();
        inner.groups.push(Group {
            key,
            slots: slots.clone(),
            shows,
        });
        if deferred && shows.is_none() && !holds(inner, mip) && inner.want.is_none() {
            let evicted = self.evicted_at.load(Ordering::Relaxed) != 0;
            let ask = match (inner.textures.is_empty(), evicted) {
                (false, _) => Ask::Growth,
                (true, true) => Ask::Return,
                (true, false) => Ask::FirstShow,
            };
            if inner.asked.is_none() && inner.textures.is_empty() {
                inner.asked = Some(now_ms());
            }
            count(Counter::Deferred, 1);
            inner.want = Some(Want {
                why: Why::Room,
                ask,
                since: now_ms(),
            });
            todo.admit = true;
        }
        Some(slots.start)
    }

    /// The upload thread filled `texture`, or could not read its memory
    /// when not `read`: the groups waiting for it show it once it may be
    /// shown, else the residency thread shows them later; one that could
    /// not be read is let go and waits for its memory.
    pub(crate) fn uploaded(self: &Arc<Self>, texture: &Arc<HostTexture>, read: bool) {
        let mut inner = self.lock();
        let Some(index) = inner
            .textures
            .iter()
            .position(|held| Arc::ptr_eq(held, texture))
        else {
            return;
        };
        if !read {
            if self.class == Class::Filled && !texture.filled() && !texture.shown() {
                inner.textures.remove(index);
                for group in &mut inner.groups {
                    group.shows = group
                        .shows
                        .map(|shows| if shows > index { shows - 1 } else { shows });
                }
                count(Counter::Unread, 1);
                let ask = if inner.textures.is_empty() {
                    Ask::FirstShow
                } else {
                    Ask::Growth
                };
                inner.want = Some(Want {
                    why: Why::Unmapped,
                    ask,
                    since: now_ms(),
                });
            }
            return;
        }
        if !texture.fill() {
            return;
        }
        if settle(&mut inner, false) {
            self.mark_pending(&mut inner);
        }
    }

    /// The residency thread's flips: whether a group still waits.
    pub(super) fn flip_pending(&self) -> bool {
        let mut inner = self.lock();
        let waiting = settle(&mut inner, true);
        inner.lists.pending = waiting;
        waiting
    }

    /// Memory the texture is filled from changed: queues a fill of each of
    /// its PC textures, `held` holding the game's texture for the first;
    /// one waiting for its memory asks the gate again. Whether a fill was
    /// queued.
    pub(crate) fn refresh(self: &Arc<Self>, held: Held) -> bool {
        let mut todo = Todo::default();
        {
            let inner = self.lock();
            let mut held = Some(held);
            for texture in inner
                .textures
                .iter()
                .filter(|texture| texture.filled() || texture.shown())
            {
                let Some(reference) = held.take().or_else(|| self.held(&inner)) else {
                    break;
                };
                todo.fills.push((Arc::clone(texture), reference));
            }
            todo.admit = inner.want.is_some_and(|want| want.why == Why::Unmapped);
        }
        let queued = !todo.fills.is_empty();
        self.finish(todo);
        queued
    }

    /// The PC texture work reads or writes directly for `use_`, made now
    /// whole when none holds what it needs.
    pub(crate) fn now(self: &Arc<Self>, use_: super::Use) -> Option<Arc<HostTexture>> {
        self.touch();
        let mut todo = Todo::default();
        let texture = {
            let mut inner = self.lock();
            match use_ {
                super::Use::Destination => self.written_texture(&mut inner, &mut todo),
                super::Use::Source(mip) => {
                    let found = inner
                        .textures
                        .iter()
                        .rev()
                        .find(|texture| texture.base() <= mip)
                        .cloned();
                    match found {
                        Some(texture) => {
                            self.read_directly(&inner, &texture, &mut todo);
                            Some(texture)
                        }
                        None => self.make_whole(&mut inner, &mut todo, Counter::WholeSource),
                    }
                }
            }
        };
        self.finish(todo);
        if texture.is_some() {
            count(Counter::Forced, 1);
        }
        texture
    }

    /// Its newest PC texture, never made here.
    pub(crate) fn current(&self) -> Option<Arc<HostTexture>> {
        self.lock().textures.last().cloned()
    }

    /// The PC texture of a texture the GPU writes.
    pub(crate) fn written(&self) -> Option<Arc<HostTexture>> {
        if self.class != Class::Written {
            return None;
        }
        self.current()
    }

    /// What the group of views whose first slot is `first` shows, with the
    /// PC texture its writes land in, when it is one of this texture's.
    pub(crate) fn group_key(&self, first: u32) -> Option<(Key, ID3D12Resource)> {
        let inner = self.lock();
        let group = inner
            .groups
            .iter()
            .find(|group| group.slots.start == first)?;
        let texture = inner.textures.get(group.shows?)?;
        Some((group.key, texture.written_resource().clone()))
    }

    /// Whether the sweep should let its PC textures go at `now` for their
    /// memory being unmapped: filled, shown, neither written nor the CPU's,
    /// its first held page unmapped and the texture unused for
    /// [`sweep::STREAMED_MS`].
    pub(super) fn streamed_out(&self, now: u64) -> bool {
        if self.class != Class::Filled {
            return false;
        }
        let Ok(inner) = self.inner.try_lock() else {
            return false;
        };
        if inner.written || inner.private {
            return false;
        }
        let Some(base) = inner.textures.iter().map(|texture| texture.base()).min() else {
            return false;
        };
        drop(inner);
        let Some((start, _)) = self.held_range(base) else {
            return false;
        };
        let page = usize::try_from(start >> crate::directory::PAGE_BITS).unwrap_or(usize::MAX);
        if crate::title::title().directory().entry(page) != 0 {
            self.unmapped_since.store(0, Ordering::Relaxed);
            return false;
        }
        let since = self.unmapped_since.load(Ordering::Relaxed);
        if since == 0 {
            self.unmapped_since.store(now + 1, Ordering::Relaxed);
            return false;
        }
        let used = self.used.load(Ordering::Relaxed);
        now + 1 >= since + sweep::STREAMED_MS && now >= used + sweep::STREAMED_MS
    }

    /// What the sweep weighs it by when room is wanted at `now`; `None`
    /// when it cannot be let go.
    pub(super) fn victim(&self, now: u64) -> Option<Look> {
        if self.class != Class::Filled || now < self.protected_until.load(Ordering::Relaxed) {
            return None;
        }
        let inner = self.inner.try_lock().ok()?;
        if inner.written || inner.textures.is_empty() {
            return None;
        }
        let newest = inner.textures.last()?;
        let block = newest.block();
        let base = newest.base();
        drop(inner);
        Some(Look {
            unmapped: self.mapped(base) == Mapped::No,
            block,
            used: self.used.load(Ordering::Relaxed),
        })
    }

    /// Lets its PC textures go at `now` for `why`, its groups showing the
    /// guard from now on, when nothing but it holds them; the bytes let go.
    pub(super) fn evict(self: &Arc<Self>, why: Why, now: u64) -> u64 {
        let mut inner = self.lock();
        if self.class != Class::Filled || inner.written || inner.textures.is_empty() {
            return 0;
        }
        if inner
            .textures
            .iter()
            .any(|texture| Arc::strong_count(texture) > 1)
        {
            return 0;
        }
        let Some(views) = crate::title::title().views() else {
            return 0;
        };
        for group in inner
            .groups
            .iter_mut()
            .filter(|group| group.shows.is_some())
        {
            show_guard(views, &group.key, &group.slots);
            group.shows = None;
        }
        crate::directory::publish();
        let stamp = Stamp::now();
        let textures = std::mem::take(&mut inner.textures);
        let bytes = textures.iter().map(|texture| texture.bytes()).sum();
        sweep::retire(textures, stamp);
        self.evicted_at.store(now + 1, Ordering::Relaxed);
        self.unmapped_since.store(0, Ordering::Relaxed);
        inner.want = None;
        let wanted = inner.groups.iter().any(|group| !group.key.writable);
        if wanted {
            let ask = Ask::Return;
            if why == Why::Unmapped {
                inner.want = Some(Want {
                    why,
                    ask,
                    since: now,
                });
            } else {
                self.wait(&mut inner, why, ask);
            }
        }
        let counter = if why == Why::Unmapped {
            Counter::EvictedUnmapped
        } else {
            Counter::EvictedRoom
        };
        count(counter, 1);
        count(Counter::EvictedBytes, bytes);
        bytes
    }
}

impl Drop for Residence {
    /// Writes views of nothing over its groups' slots and gives them back.
    fn drop(&mut self) {
        let inner = self.inner.get_mut().unwrap_or_else(PoisonError::into_inner);
        for group in std::mem::take(&mut inner.groups) {
            group::empty(group.key, &group.slots);
            crate::views::release(group.slots);
        }
    }
}
