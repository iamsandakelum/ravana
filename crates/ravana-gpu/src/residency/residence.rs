//! One of the game's textures and the PC textures behind it. A texture the
//! GPU writes has one PC texture, made with it and kept. One the guard
//! cannot stand in for and, with `RAVANA_TEXTURE_GATE=0`, every one gets a
//! whole PC texture at its first view, kept. The others, filled from title
//! memory or written by the CPU, get theirs only once their memory is
//! mapped and the room gate admits them, holding the levels from the
//! smallest first level their views show (a texture the CPU writes holds
//! every level); meanwhile their views show the guard, and a fill no
//! submission waits for fills them. Once filled, copied and mapped for
//! every list, the guard's views give way to theirs. When the card has no
//! room, a texture gets a small PC texture of its smallest levels instead,
//! which its views show until one with every level they show is ready, and
//! a texture idle for long gives up its larger levels the same way. A view
//! that needs levels no PC texture holds shows the most detailed one ready
//! until another that holds them is. A copy into the texture makes it
//! whole and kept, and title memory no longer refills it. A texture whose
//! memory the game unmaps goes after a while and comes back with its
//! memory.

use std::ffi::c_void;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ravana_formats::{Dimension, Swizzle, Texture, TextureDesc};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DESC1, ID3D12Device10, ID3D12Resource,
};
use windows::core::Interface;

use super::room::{self, Ask, Block};
use super::{Counter, Filled, count, guard, levels, now_ms, sweep};
use crate::group::{self, Key, Shape};
use crate::resource::Held;
use crate::texture::{self, Formats, HostTexture, How, Unmade};
use crate::timeline::Stamp;
use crate::views::Views;

/// Bytes past a texture's own that a view torn between the guard and the
/// texture may read from the guard's heap: the guard's textures before the
/// one it shows.
const GUARD_SLACK: u64 = 1 << 20;

/// Milliseconds within which a texture let go to make room and wanted
/// again is kept from being let go so again.
const QUICK_RETURN_MS: u64 = 2000;

/// Milliseconds such a texture is kept.
const PROTECTED_MS: u64 = 60_000;

/// Milliseconds a texture that could not be made or filled waits before
/// it is asked for again.
const RETRY_MS: u64 = 1000;

/// Milliseconds a texture that gave up its larger levels for room waits
/// before it asks for them again.
const REGROW_MS: u64 = 30_000;

/// The most bytes of the console layout a small PC texture, made for want
/// of room, is filled from.
const SMALL_MOST: u64 = 64 << 10;

/// What a residence's PC textures are made for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Class {
    /// Rendered to, a depth buffer or written by shaders: made with the
    /// resource, whole, and kept.
    Written,
    /// Linear, written by the CPU: whole, kept while its memory is mapped.
    CpuWritten,
    /// One the guard cannot stand in for, or any with the gate off: made at
    /// the first view, whole, kept.
    Eager,
    /// Filled from title memory: made once mapped and admitted, from the
    /// levels its views show, and let go when its memory goes or for room.
    Filled,
}

/// Why a residence waits for a PC texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Why {
    /// Its memory is not mapped: a mapping or write of it wakes it.
    Unmapped,
    /// The gate found no room, or no mapped block had any.
    Room,
    /// The allowance or the backlog of fills held it back, or it is asked
    /// for again after a while.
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
    /// Not asked for again before this, in milliseconds.
    after: u64,
}

/// A group of shader-visible views of the texture.
#[derive(Debug)]
struct Group {
    /// What it shows.
    key: Key,
    /// Its slots.
    slots: Range<u32>,
    /// The PC texture it shows, by [`id`]; `None` while it shows the guard.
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
    /// Whether work writes it, which keeps it whole and kept and stops
    /// refills from title memory.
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
    /// The small PC texture, by [`id`], every group shows once it is ready,
    /// the others then let go.
    shrink: Option<usize>,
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
    /// The blocks its newest texture lies in, if placed.
    pub(super) block: Option<(crate::vram::Shelf, usize)>,
    /// When a view or copy last used it, in milliseconds.
    pub(super) used: u64,
    /// Bytes its PC textures take.
    pub(super) bytes: u64,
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
    /// Whether its PC textures wait for their memory and the gate, the
    /// guard standing in meanwhile.
    deferred: bool,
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
    /// Whether the display was handed one of its PC textures, which are
    /// then never let go.
    presented: AtomicBool,
}

/// The key of `texture` among a residence's.
fn id(texture: &Arc<HostTexture>) -> usize {
    Arc::as_ptr(texture).addr()
}

/// The PC texture of `inner` whose key is `key`.
fn find(inner: &Inner, key: usize) -> Option<&Arc<HostTexture>> {
    inner.textures.iter().find(|texture| id(texture) == key)
}

/// The shape of the PC view behind a written view of `shape` of `texture`:
/// a twin has one plane, whichever plane of the depth texture it stands in
/// for.
fn written_shape(texture: &HostTexture, shape: Shape) -> Shape {
    if texture.made_twin().is_some() {
        Shape { plane: 0, ..shape }
    } else {
        shape
    }
}

/// Bytes the whole of `full` takes on the card, when the card says.
fn whole_bytes(full: &D3D12_RESOURCE_DESC1) -> Option<u64> {
    let device: ID3D12Device10 = crate::host::host()?.device().cast().ok()?;
    let info = unsafe { device.GetResourceAllocationInfo2(0, 1, full, None) };
    (info.SizeInBytes != u64::MAX).then_some(info.SizeInBytes)
}

/// Whether a view torn between the guard and a texture taking `bytes`
/// reads no further than the guard's heap, whatever format it reads in.
pub(super) const fn guard_covers(bytes: u64) -> bool {
    bytes + GUARD_SLACK <= guard::BYTES
}

/// The class of console texture `desc` laid out as `layout`, `written`
/// when its PC texture came with it.
fn class_of(desc: &TextureDesc, layout: Option<&Texture>, written: bool) -> Class {
    if written || texture::written_on_gpu(desc.flags) {
        return Class::Written;
    }
    let Some(layout) = layout else {
        return Class::Eager;
    };
    if layout.swizzle == Swizzle::LINEAR {
        return Class::CpuWritten;
    }
    if !super::gate() || desc.samples > 1 {
        return Class::Eager;
    }
    Class::Filled
}

/// Whether textures of `class` like `desc`, taking `bytes` whole, wait
/// for their memory and the gate: those filled or written by the CPU, of
/// one sample and more than one level, not volumes, that the guard covers,
/// while the gate is on. A texture of one level has no smaller levels to
/// stand in for it while the card has no room, and such textures are the
/// tables and noise the lighting reads: waiting, they would read as zeros.
fn defers(class: Class, desc: &TextureDesc, bytes: Option<u64>) -> bool {
    matches!(class, Class::Filled | Class::CpuWritten)
        && super::gate()
        && desc.samples <= 1
        && desc.mips != 1
        && !matches!(desc.dimension, Dimension::D3)
        && bytes.is_some_and(guard_covers)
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

/// Writes the guard's views of read group `key` over `slots`, else views of
/// nothing.
fn show_guard(views: &Views, key: &Key, slots: &Range<u32>) {
    if !guard::show(views, key, slots) {
        group::empty(*key, slots);
    }
}

/// Whether a PC texture of `inner` holds level `mip`.
fn holds(inner: &Inner, mip: u32) -> bool {
    inner.textures.iter().any(|texture| texture.base() <= mip)
}

/// Whether `texture` may be shown to lists already on the card: filled,
/// its copies run and its memory mapped for every list.
fn ready(texture: &HostTexture) -> bool {
    texture.filled() && texture.copied() && texture.mapped(false)
}

/// The newest ready PC texture of `inner` holding level `mip`, by [`id`].
fn ready_for(inner: &Inner, mip: u32) -> Option<usize> {
    if !inner.after.passed() {
        return None;
    }
    inner
        .textures
        .iter()
        .rev()
        .find(|texture| texture.base() <= mip && ready(texture))
        .map(id)
}

/// The ready PC texture of `inner` holding the most levels, the newest of
/// equals, by [`id`]: what a group whose levels none holds shows until one
/// does.
fn stand_in(inner: &Inner) -> Option<usize> {
    if !inner.after.passed() {
        return None;
    }
    inner
        .textures
        .iter()
        .rev()
        .filter(|texture| ready(texture))
        .min_by_key(|texture| texture.base())
        .map(id)
}

/// Lets go of the ready textures no group shows when one holding as
/// many levels or more is ready and newer.
fn let_go_unshown(inner: &mut Inner) {
    let shown: Vec<usize> = inner
        .groups
        .iter()
        .filter_map(|group| group.shows)
        .collect();
    let pending = inner.shrink;
    let count_of = inner.textures.len();
    let mut gone = Vec::new();
    for at in (0..count_of).rev() {
        let Some(texture) = inner.textures.get(at) else {
            continue;
        };
        let key = id(texture);
        if shown.contains(&key) || pending == Some(key) || !ready(texture) {
            continue;
        }
        let base = texture.base();
        let better = inner
            .textures
            .iter()
            .skip(at + 1)
            .any(|newer| newer.base() <= base && ready(newer));
        if better {
            gone.push(inner.textures.remove(at));
        }
    }
    if !gone.is_empty() {
        sweep::retire(gone, &Stamp::now());
    }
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
        let class = class_of(&desc, layout.as_ref(), written.is_some());
        let deferred = class != Class::Written && defers(class, &desc, whole_bytes(&full));
        if let Some(texture) = &written {
            texture.show();
        }
        if !deferred && class != Class::Written {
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
            deferred,
            inner: Mutex::new(Inner {
                textures: written.into_iter().collect(),
                written: class == Class::Written,
                ..Inner::default()
            }),
            used: AtomicU64::new(now_ms()),
            unmapped_since: AtomicU64::new(0),
            evicted_at: AtomicU64::new(0),
            protected_until: AtomicU64::new(0),
            presented: AtomicBool::new(false),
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

    /// Its first byte in title memory, the bytes of its console layout and
    /// the bytes its PC textures take, when the GPU writes it and its
    /// layout is known.
    pub(super) fn written_extent(&self) -> Option<(u64, u64, u64)> {
        if self.class != Class::Written {
            return None;
        }
        let bytes = self.layout.as_ref()?.size;
        let held = self
            .inner
            .try_lock()
            .ok()?
            .textures
            .iter()
            .map(|texture| texture.bytes())
            .sum();
        Some((self.address, bytes, held))
    }

    /// Whether the CPU writes it: a linear texture.
    pub(crate) fn cpu_written(&self) -> bool {
        self.class == Class::CpuWritten
    }

    /// The D3D12 description of all of it.
    pub(crate) fn full(&self) -> D3D12_RESOURCE_DESC {
        plain(&self.full)
    }

    /// Notes that the display was handed one of its PC textures.
    pub(crate) fn present(&self) {
        self.presented.store(true, Ordering::Relaxed);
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

    /// The blocks its PC textures that may be let go are cut from.
    fn shelf(&self, inner: &Inner) -> crate::vram::Shelf {
        if self.class == Class::Filled && !inner.written {
            crate::vram::Shelf::Plain
        } else {
            crate::vram::Shelf::Kept
        }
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

    /// The first console level of a small PC texture, made for want of
    /// room: the first whose levels from it on take at most
    /// [`SMALL_MOST`] of the console layout, as a PC texture can start at;
    /// 0 for a texture that small whole, the CPU's own too; `None` when no
    /// small texture stands in for it.
    fn small_base(&self, inner: &Inner) -> Option<u32> {
        let layout = self.layout.as_ref()?;
        let small = !inner.written && layout.size <= SMALL_MOST;
        match self.class {
            Class::Filled | Class::CpuWritten if small => return Some(0),
            Class::Filled if !inner.written && levels::held_levels() => {}
            _ => return None,
        }
        let [plane] = layout.planes.as_slice() else {
            return None;
        };
        let first = (1..layout.mips)
            .find(|&level| plane.layout.bytes_from(level) <= SMALL_MOST)
            .unwrap_or(layout.mips.saturating_sub(1));
        let base = levels::base(&self.desc, layout, first);
        (base > 0).then_some(base)
    }

    /// The bytes a PC texture of `pc` placed on shelf `pool` takes and
    /// where they come from; `None` when the card does not answer.
    fn cost(&self, pc: &D3D12_RESOURCE_DESC1, pool: crate::vram::Shelf) -> Option<(u64, Block)> {
        let device: ID3D12Device10 = crate::host::host()?.device().cast().ok()?;
        if !self.formats.castable()
            && let Some((size, placed)) = crate::vram::placed_size(&device, pc, pool)
        {
            let block = if crate::vram::fits_ripe(size, placed) {
                Block::Fits
            } else {
                Block::New
            };
            return Some((size, block));
        }
        let info = unsafe { device.GetResourceAllocationInfo2(0, 1, pc, None) };
        (info.SizeInBytes != u64::MAX).then_some((info.SizeInBytes, Block::Committed))
    }

    /// Notes that it waits for `why`, asked by `ask`, not before `after`
    /// milliseconds, queued for the residency thread unless its memory is
    /// unmapped.
    fn wait_after(self: &Arc<Self>, inner: &mut Inner, why: Why, ask: Ask, after: u64) {
        let since = inner.want.map_or_else(now_ms, |want| want.since);
        inner.want = Some(Want {
            why,
            ask,
            since,
            after,
        });
        if why != Why::Unmapped && !inner.lists.queued {
            inner.lists.queued = true;
            super::queue(self, ask == Ask::Growth);
        }
    }

    /// Notes that it waits for `why`, asked by `ask`, as
    /// [`Residence::wait_after`] says, from now.
    fn wait(self: &Arc<Self>, inner: &mut Inner, why: Why, ask: Ask) {
        self.wait_after(inner, why, ask, 0);
    }

    /// The thread took it from its queue.
    pub(super) fn dequeued(&self) {
        let mut inner = self.lock();
        if inner.lists.queued {
            inner.lists.queued = false;
            super::left_queue();
        }
    }

    /// Whether it waits on room or pacing, for the thread's admission.
    pub(super) fn waits_for_room(&self) -> bool {
        self.lock()
            .want
            .is_some_and(|want| want.why != Why::Unmapped)
    }

    /// When a view or copy last used it, in milliseconds.
    pub(super) fn used(&self) -> u64 {
        self.used.load(Ordering::Relaxed)
    }

    /// Asks the gate for the PC texture it waits for and makes it, queuing
    /// its fill, or a small one when the card has no room and `small` is
    /// still allowed, which it takes one of; `figures` are what the gate
    /// weighs it against, kept up to date. The refusal, if any.
    pub(super) fn admit(
        self: &Arc<Self>,
        figures: &mut room::Figures,
        small: &mut u32,
    ) -> Option<room::Refusal> {
        let mut todo = Todo::default();
        let refusal = {
            let mut inner = self.lock();
            self.admit_locked(&mut inner, figures, small, &mut todo)
        };
        self.finish(todo);
        refusal
    }

    /// Makes a PC texture of the levels from `base` on, placed on shelf
    /// `pool`, that may be placed only in blocks every list has mapped.
    fn make(&self, base: u32, pool: crate::vram::Shelf) -> Result<Arc<HostTexture>, Unmade> {
        let how = How {
            shelf: pool,
            ripe: true,
            home: None,
        };
        texture::make_from(&self.desc, self.formats, &self.full, base, 0, how)
    }

    /// [`Residence::admit`] under the lock.
    fn admit_locked(
        self: &Arc<Self>,
        inner: &mut Inner,
        figures: &mut room::Figures,
        small: &mut u32,
        todo: &mut Todo,
    ) -> Option<room::Refusal> {
        let want = inner.want?;
        if self.resource.load(Ordering::Acquire) == 0 || inner.written {
            inner.want = None;
            return None;
        }
        let now = now_ms();
        if now < want.after {
            self.wait_after(inner, want.why, want.ask, want.after);
            return None;
        }
        let base = self.base(inner);
        if inner.shrink.is_none() && holds(inner, base) {
            inner.want = None;
            return None;
        }
        let mapped = self.mapped(base);
        if mapped == Mapped::No {
            self.wait(inner, Why::Unmapped, want.ask);
            return None;
        }
        let pool = self.shelf(inner);
        let pc = texture::levels_from(&self.full, base);
        let Some((bytes, block)) = self.cost(&pc, pool) else {
            self.wait_after(inner, Why::Paced, want.ask, now + RETRY_MS);
            return None;
        };
        match room::admit(bytes, block, want.ask, figures, now) {
            Ok(()) => {}
            Err(refusal) => {
                let first_show = matches!(want.ask, Ask::FirstShow | Ask::Return);
                let full = matches!(
                    refusal,
                    room::Refusal::Line | room::Refusal::Real | room::Refusal::Commit
                );
                if first_show && full && *small > 0 && self.admit_small(inner, figures, todo) {
                    *small -= 1;
                    return None;
                }
                let why = match refusal {
                    room::Refusal::Paced | room::Refusal::Backlog => Why::Paced,
                    _ => Why::Room,
                };
                self.wait(inner, why, want.ask);
                return Some(refusal);
            }
        }
        match self.make(base, pool) {
            Ok(made) => {
                figures.held += bytes;
                figures.backlog += bytes;
                if want.ask == Ask::Growth {
                    count(Counter::Grown, 1);
                    self.protected_until
                        .store(now + PROTECTED_MS, Ordering::Relaxed);
                }
                if want.ask == Ask::Return {
                    self.returned(now);
                }
                super::admitted(&self.full, base, made.bytes());
                inner.private = mapped == Mapped::Private;
                inner.want = None;
                inner.shrink = None;
                self.hold(inner, made, todo);
                None
            }
            Err(Unmade::Unripe) => {
                self.wait(inner, Why::Room, want.ask);
                Some(room::Refusal::Real)
            }
            Err(Unmade::Refused) => {
                count(Counter::Refused, 1);
                self.wait_after(inner, Why::Paced, want.ask, now + RETRY_MS);
                None
            }
        }
    }

    /// Notes a texture let go to make room coming back at `now`: one back
    /// soon after is kept from being let go so again for a while.
    fn returned(&self, now: u64) {
        count(Counter::Returned, 1);
        let evicted = self.evicted_at.load(Ordering::Relaxed);
        if evicted != 0 && now + 1 < evicted + QUICK_RETURN_MS {
            self.protected_until
                .store(now + PROTECTED_MS, Ordering::Relaxed);
        }
    }

    /// Takes `made` among its PC textures, listed for the sweep, its fill
    /// queued.
    fn hold(self: &Arc<Self>, inner: &mut Inner, made: Arc<HostTexture>, todo: &mut Todo) {
        inner.textures.push(Arc::clone(&made));
        if !inner.lists.listed {
            inner.lists.listed = true;
            sweep::list(self);
        }
        if let Some(held) = self.held(inner) {
            todo.fills.push((made, held));
        }
    }

    /// Makes a small PC texture of its smallest levels for want of room,
    /// shown until one with the levels its views show is ready, which it
    /// then waits to grow into; whether one was made.
    fn admit_small(
        self: &Arc<Self>,
        inner: &mut Inner,
        figures: &mut room::Figures,
        todo: &mut Todo,
    ) -> bool {
        let Some(base) = self.small_base(inner) else {
            return false;
        };
        if holds(inner, base) || self.mapped(base) == Mapped::No {
            return false;
        }
        let pool = self.shelf(inner);
        let pc = texture::levels_from(&self.full, base);
        let Some((bytes, block)) = self.cost(&pc, pool) else {
            return false;
        };
        if room::admit_small(bytes, block, figures, now_ms()).is_err() {
            return false;
        }
        let Ok(made) = self.make(base, pool) else {
            return false;
        };
        figures.held += bytes;
        figures.backlog += bytes;
        count(Counter::Small, 1);
        count(Counter::SmallBytes, made.bytes());
        if inner.want.is_some_and(|want| want.ask == Ask::Return) {
            self.returned(now_ms());
        }
        self.hold(inner, made, todo);
        if self.base(inner) < base {
            self.wait(inner, Why::Room, Ask::Growth);
        } else {
            inner.want = None;
        }
        true
    }

    /// Queues `todo`'s fills and asks the gate when it says to; done once
    /// the lock is let go.
    fn finish(self: &Arc<Self>, todo: Todo) {
        for (texture, held) in todo.fills {
            crate::upload::enqueue(texture, self.desc, self.address, Some(held));
        }
        if todo.admit {
            let _ = self.admit(&mut room::figures(), &mut 1);
        }
    }

    /// Makes a whole PC texture now for `why`, kept for good unless the
    /// residence is filled, its fill waited for by the work submitted after
    /// it; what it waited for is then held.
    fn make_whole(
        self: &Arc<Self>,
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
        let how = How {
            shelf: self.shelf(inner),
            ripe: false,
            home: None,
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
        inner.want = None;
        inner.shrink = None;
        self.hold(inner, Arc::clone(&made), todo);
        Some(made)
    }

    /// Notes `texture` used directly by work: shown, its fills nothing
    /// waits for left out, and a fill the work waits for queued in their
    /// place, or when it was not shown and has not been filled yet.
    fn read_directly(&self, inner: &Inner, texture: &Arc<HostTexture>, todo: &mut Todo) {
        let (was_shown, replaced) = texture.promote();
        if (replaced || (!was_shown && !texture.filled()))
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
        inner.want = None;
        inner.shrink = None;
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
        let kept = id(&whole);
        let views = crate::title::title().views();
        whole.twin();
        for group in &mut inner.groups {
            match group.shows {
                Some(shows) if shows == kept => {}
                Some(_) if group.key.writable => {
                    if let Some(views) = views {
                        let writes = whole.written_resource(group.key.shape.plane);
                        let pc = group::unordered_access_desc(group::unordered_access_view(
                            &written_shape(&whole, group.key.shape),
                            group.key.format,
                        ));
                        views.unordered(group.slots.start, Some(writes), &pc);
                    }
                    group.shows = Some(kept);
                }
                Some(_) => {
                    if let Some(views) = views {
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
            .filter(|texture| id(texture) != kept)
            .collect();
        inner.textures.push(Arc::clone(&whole));
        inner.after = stamp;
        sweep::retire(others, &stamp);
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
            let own = self.formats.written_format(desc[0], shape.plane);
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
            texture.twin();
            texture.written_resource(shape.plane).clone()
        });
        let checked = shown
            .as_ref()
            .map_or_else(|| self.full(), |shown| unsafe { shown.GetDesc() });
        let fitted = written
            .as_ref()
            .map_or(shape, |texture| written_shape(texture, shape));
        if !crate::descriptor::fits(&self.formats, &checked, &fitted, format, writable, desc) {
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
    /// writable, else the newest ready PC texture that holds its first
    /// level, the most detailed ready one, or the guard; its first slot.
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
        if !key.writable {
            lock_slots().insert(slots.start, Arc::downgrade(self));
        }
        if let Some(writes) = writes {
            let texture = inner.textures.last()?;
            texture.map();
            let pc = group::unordered_access_desc(group::unordered_access_view(
                &written_shape(texture, key.shape),
                key.format,
            ));
            views.unordered(slots.start, Some(writes), &pc);
            crate::directory::publish();
            let shows = Some(id(texture));
            inner.groups.push(Group {
                key,
                slots: slots.clone(),
                shows,
            });
            return Some(slots.start);
        }
        let mip = key.shape.mip;
        inner.first = Some(inner.first.map_or(mip, |first| first.min(mip)));
        let deferred = self.deferred && !inner.written && guard::stands_in(key.shape.dimension);
        let shows = if deferred {
            super::group_seen(mip);
            ready_for(inner, mip).or_else(|| stand_in(inner))
        } else {
            if inner.textures.is_empty() {
                self.make_whole(inner, todo, Counter::WholeFirstView);
            }
            let texture = inner.textures.last().cloned();
            if let Some(texture) = &texture {
                self.read_directly(inner, texture, todo);
                texture.map();
            }
            texture.as_ref().map(id)
        };
        if let Some(texture) = shows.and_then(|key| find(inner, key)) {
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
        let served = shows
            .and_then(|shown| find(inner, shown))
            .is_some_and(|texture| texture.base() <= mip);
        if deferred && !served && holds(inner, mip) {
            self.mark_pending(inner);
        }
        if deferred && !holds(inner, mip) && inner.want.is_none() {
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
            let now = now_ms();
            inner.want = Some(Want {
                why: Why::Room,
                ask,
                since: now,
                after: 0,
            });
            todo.admit = true;
        }
        Some(slots.start)
    }

    /// Shows every read group showing the guard, or standing in with a
    /// texture that lacks its first level, the newest ready PC texture that
    /// holds that level, the guard's groups the most detailed ready one
    /// until then; once a small texture it shrinks into is ready, every
    /// group shows it. A mapping round runs first when `map`. Textures no
    /// group shows any more that a more detailed ready one stands for go.
    /// Whether a group still waits for a texture that is not ready.
    fn settle(self: &Arc<Self>, inner: &mut Inner, map: bool) -> bool {
        let Some(views) = crate::title::title().views() else {
            return true;
        };
        if map {
            for texture in inner.textures.iter().filter(|texture| texture.filled()) {
                texture.map();
            }
        }
        let mut flipped = false;
        if let Some(small) = inner.shrink
            && inner.after.passed()
            && find(inner, small).is_some_and(|texture| ready(texture))
        {
            flipped |= self.shrink_into(inner, views, small);
        }
        let mut waiting = inner.shrink.is_some();
        let after = inner.after.passed();
        let fallback = stand_in(inner);
        let Inner {
            textures, groups, ..
        } = &mut *inner;
        for group in groups.iter_mut().filter(|group| !group.key.writable) {
            let mip = group.key.shape.mip;
            let shown = group
                .shows
                .and_then(|key| textures.iter().find(|texture| id(texture) == key));
            if shown.is_some_and(|texture| texture.base() <= mip) {
                continue;
            }
            let holder = textures
                .iter()
                .rev()
                .find(|texture| after && texture.base() <= mip && ready(texture));
            let target = holder.or_else(|| {
                fallback
                    .filter(|_| shown.is_none())
                    .and_then(|key| textures.iter().find(|texture| id(texture) == key))
            });
            if let Some(texture) = target
                && group.shows != Some(id(texture))
            {
                show_real(views, &group.key, &group.slots, texture);
                group.shows = Some(id(texture));
                flipped = true;
            }
            let served = group
                .shows
                .and_then(|key| textures.iter().find(|texture| id(texture) == key))
                .is_some_and(|texture| texture.base() <= mip);
            waiting |= !served && textures.iter().any(|texture| texture.base() <= mip);
        }
        if flipped {
            crate::directory::publish();
            if let Some(asked) = inner.asked.take() {
                super::first_shown(now_ms().saturating_sub(asked));
            }
            let_go_unshown(inner);
        }
        waiting
    }

    /// Shows the small texture `small` in every group, after which every
    /// other texture goes and the residence asks for its levels again after
    /// [`REGROW_MS`]; whether any group was written.
    fn shrink_into(self: &Arc<Self>, inner: &mut Inner, views: &Views, small: usize) -> bool {
        let Some(texture) = find(inner, small).cloned() else {
            inner.shrink = None;
            return false;
        };
        let mut flipped = false;
        for group in inner
            .groups
            .iter_mut()
            .filter(|group| !group.key.writable && group.shows != Some(small))
        {
            show_real(views, &group.key, &group.slots, &texture);
            group.shows = Some(small);
            flipped = true;
        }
        crate::directory::publish();
        let stamp = Stamp::now();
        let others: Vec<Arc<HostTexture>> = std::mem::take(&mut inner.textures)
            .into_iter()
            .filter(|other| id(other) != small)
            .collect();
        let bytes: u64 = others.iter().map(|other| other.bytes()).sum();
        count(Counter::ShrunkBytes, bytes);
        let base = texture.base();
        inner.textures.push(texture);
        inner.shrink = None;
        sweep::retire(others, &stamp);
        if self.base(inner) < base {
            self.wait_after(inner, Why::Room, Ask::Growth, now_ms() + REGROW_MS);
        }
        flipped
    }

    /// The upload thread filled `texture` of it as `outcome` says: a copy
    /// shows it in the groups waiting for it once it may be shown, else
    /// the residency thread shows them later; a texture nothing shows that
    /// could not be read or filled is let go, waiting for its memory or to
    /// be asked for again.
    pub(crate) fn uploaded(self: &Arc<Self>, texture: &Arc<HostTexture>, outcome: Filled) {
        let mut inner = self.lock();
        let key = id(texture);
        let Some(at) = inner.textures.iter().position(|held| id(held) == key) else {
            return;
        };
        let ticket = match outcome {
            Filled::Copied(ticket) => ticket,
            Filled::Unread | Filled::Failed => {
                if texture.filled() || texture.shown() || !self.deferred {
                    return;
                }
                inner.textures.remove(at);
                if inner.shrink == Some(key) {
                    inner.shrink = None;
                }
                let ask = if inner.textures.is_empty() {
                    Ask::FirstShow
                } else {
                    Ask::Growth
                };
                if outcome == Filled::Unread {
                    count(Counter::Unread, 1);
                    inner.want = Some(Want {
                        why: Why::Unmapped,
                        ask,
                        since: now_ms(),
                        after: 0,
                    });
                } else {
                    count(Counter::Unfilled, 1);
                    self.wait_after(&mut inner, Why::Paced, ask, now_ms() + RETRY_MS);
                }
                return;
            }
        };
        texture.fill(ticket);
        if self.settle(&mut inner, false) {
            self.mark_pending(&mut inner);
        }
    }

    /// The residency thread's flips: whether a group still waits.
    pub(super) fn flip_pending(self: &Arc<Self>) -> bool {
        let mut inner = self.lock();
        let waiting = self.settle(&mut inner, true);
        inner.lists.pending = waiting;
        waiting
    }

    /// Memory the texture is filled from changed: queues a fill of each of
    /// its PC textures that is filled, shown or being filled, `held`
    /// holding the game's texture for the first; one waiting for its memory
    /// asks the gate again. A texture work wrote is not refilled from title
    /// memory. Whether a fill was queued; `held`, when left, goes once the
    /// lock is let go.
    pub(crate) fn refresh(self: &Arc<Self>, held: Held) -> bool {
        let mut held = Some(held);
        let mut todo = Todo::default();
        {
            let inner = self.lock();
            let refilled = !(inner.written && self.class == Class::Filled);
            for texture in inner.textures.iter().filter(|texture| {
                refilled && (texture.filled() || texture.shown() || texture.fill_started())
            }) {
                let Some(reference) = held.take().or_else(|| self.held(&inner)) else {
                    break;
                };
                todo.fills.push((Arc::clone(texture), reference));
            }
            todo.admit = inner.want.is_some_and(|want| want.why == Why::Unmapped);
        }
        drop(held);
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

    /// What the slots of the group whose first slot is `first` show, for
    /// traced reads: its newest PC texture, an older one, or the guard, and
    /// how many PC textures it has.
    pub(crate) fn shown_by(&self, first: u32) -> Option<String> {
        let inner = self.lock();
        let group = inner
            .groups
            .iter()
            .find(|group| group.slots.start == first)?;
        let newest = inner.textures.last().map(id);
        let what = match group.shows {
            None => "the guard",
            Some(shown) if Some(shown) == newest => "the newest PC texture",
            Some(_) => "an older PC texture",
        };
        Some(format!("shows {what} of {}", inner.textures.len()))
    }

    /// What the group of views whose first slot is `first` shows of the PC
    /// texture its writes land in, with that texture, when it is one of
    /// this texture's: a twin's views show its one plane.
    pub(crate) fn group_key(&self, first: u32) -> Option<(Key, ID3D12Resource)> {
        let inner = self.lock();
        let group = inner
            .groups
            .iter()
            .find(|group| group.slots.start == first)?;
        let texture = find(&inner, group.shows?)?;
        let key = Key {
            shape: written_shape(texture, group.key.shape),
            ..group.key
        };
        Some((key, texture.written_resource(group.key.shape.plane).clone()))
    }

    /// Whether the sweep may let it go: deferred, never written, presented
    /// nor protected at `now`.
    fn sweepable(&self, now: u64) -> bool {
        self.deferred
            && !self.presented.load(Ordering::Relaxed)
            && now >= self.protected_until.load(Ordering::Relaxed)
    }

    /// Whether the sweep should let its PC textures go at `now` for their
    /// memory being unmapped: shown, neither written nor the CPU's own
    /// memory, its first held page unmapped and the texture unused for
    /// [`sweep::STREAMED_MS`].
    pub(super) fn streamed_out(&self, now: u64) -> bool {
        if !self.deferred || self.presented.load(Ordering::Relaxed) {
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
    /// when it cannot be let go for room: not filled from title memory,
    /// written, presented, protected or holding nothing.
    pub(super) fn victim(&self, now: u64) -> Option<Look> {
        if self.class != Class::Filled || !self.sweepable(now) {
            return None;
        }
        let inner = self.inner.try_lock().ok()?;
        if inner.written || inner.textures.is_empty() || inner.shrink.is_some() {
            return None;
        }
        let newest = inner.textures.last()?;
        let block = newest.block();
        let base = newest.base();
        let bytes = inner.textures.iter().map(|texture| texture.bytes()).sum();
        drop(inner);
        Some(Look {
            unmapped: self.mapped(base) == Mapped::No,
            block,
            used: self.used.load(Ordering::Relaxed),
            bytes,
        })
    }

    /// Lets its PC textures go at `now` for `why`, its groups showing the
    /// guard from now on, when nothing but it holds them; the bytes let go.
    pub(super) fn evict(self: &Arc<Self>, why: Why, now: u64) -> u64 {
        let mut inner = self.lock();
        let allowed = if why == Why::Unmapped {
            self.deferred
        } else {
            self.class == Class::Filled && self.sweepable(now)
        };
        if !allowed || inner.written || inner.textures.is_empty() {
            return 0;
        }
        if self.presented.load(Ordering::Relaxed)
            || inner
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
        sweep::retire(textures, &stamp);
        inner.shrink = None;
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
                    after: 0,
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

    /// Starts giving up the larger levels of a texture unused since
    /// `idle_before` milliseconds, to make room: a small PC texture of its
    /// smallest levels is made and filled, every group shows it once it is
    /// ready and the others go. The bytes that will free; 0 when it is not
    /// one to shrink.
    pub(super) fn shrink(self: &Arc<Self>, now: u64, idle_before: u64) -> u64 {
        if self.class != Class::Filled
            || !self.sweepable(now)
            || self.used.load(Ordering::Relaxed) > idle_before
        {
            return 0;
        }
        let mut todo = Todo::default();
        let freed = {
            let mut inner = self.lock();
            if inner.written || inner.shrink.is_some() || inner.want.is_some() {
                return 0;
            }
            let Some(base) = self.small_base(&inner) else {
                return 0;
            };
            let held: u64 = inner.textures.iter().map(|texture| texture.bytes()).sum();
            if inner.textures.iter().all(|texture| texture.base() >= base)
                || self.mapped(base) == Mapped::No
            {
                return 0;
            }
            let Ok(made) = self.make(base, self.shelf(&inner)) else {
                return 0;
            };
            let small = made.bytes();
            inner.shrink = Some(id(&made));
            self.hold(&mut inner, made, &mut todo);
            count(Counter::Shrunk, 1);
            held.saturating_sub(small)
        };
        self.finish(todo);
        freed
    }
}

/// Read groups' residences by the groups' first slots.
type BySlot = std::collections::HashMap<u32, std::sync::Weak<Residence>>;

/// The residences of read groups by their first slot: what the sampled
/// bitmap names ([`crate::sampled`]).
static SLOTS: std::sync::LazyLock<Mutex<BySlot>> =
    std::sync::LazyLock::new(|| Mutex::new(BySlot::new()));

/// [`SLOTS`], locked.
fn lock_slots() -> MutexGuard<'static, BySlot> {
    SLOTS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Notes a use now of every residence whose read group starts at one of
/// `slots`.
pub(super) fn sampled(slots: &[u32]) {
    let found: Vec<Arc<Residence>> = {
        let map = lock_slots();
        slots
            .iter()
            .filter_map(|slot| map.get(slot)?.upgrade())
            .collect()
    };
    for residence in found {
        residence.touch();
    }
}

impl Drop for Residence {
    /// Writes views of nothing over its groups' slots and gives them back,
    /// leaves the residency thread's count of those queued, and keeps its
    /// PC textures until work the game recorded before letting it go has
    /// run.
    fn drop(&mut self) {
        let inner = self.inner.get_mut().unwrap_or_else(PoisonError::into_inner);
        if inner.lists.queued {
            super::left_queue();
        }
        let mut slots = lock_slots();
        for group in std::mem::take(&mut inner.groups) {
            slots.remove(&group.slots.start);
            group::empty(group.key, &group.slots);
            crate::views::release(group.slots);
        }
        drop(slots);
        sweep::retire_released(std::mem::take(&mut inner.textures));
    }
}

#[cfg(test)]
mod tests {
    use ravana_formats::{Dimension, TextureDesc};

    use super::{Class, GUARD_SLACK, defers, guard_covers};
    use crate::residency::guard;

    /// Filled textures with a chain of levels wait for room; those of one
    /// level, the tables and noise lighting reads, never do.
    #[test]
    fn single_level_textures_never_wait() {
        let desc = |mips| TextureDesc {
            dimension: Dimension::D2,
            width: 512,
            height: 512,
            depth_or_array: 1,
            mips,
            format: 71,
            samples: 1,
            layout: 0,
            flags: 0,
        };
        let bytes = Some(1 << 20);
        assert!(defers(Class::Filled, &desc(0), bytes));
        assert!(defers(Class::Filled, &desc(10), bytes));
        assert!(!defers(Class::Filled, &desc(1), bytes));
        assert!(!defers(Class::Written, &desc(10), bytes));
    }

    /// The guard covers a texture only while a torn view of it reads no
    /// further than the guard's heap, however wide its format.
    #[test]
    fn guard_covers_by_bytes() {
        assert!(guard_covers(guard::BYTES - GUARD_SLACK));
        assert!(!guard_covers(guard::BYTES - GUARD_SLACK + 1));
        let wide = 4096 * 2048 * 8 * 4 / 3;
        assert!(!guard_covers(wide));
    }
}
