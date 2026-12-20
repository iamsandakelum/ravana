//! Descriptor dwords a program reads as numbers: the sizes the console's
//! compiler takes from a descriptor's bits instead of asking the hardware,
//! an image's width, height, depth or layers and levels, a buffer's record
//! count. The instruction using the descriptor says what it is; the host
//! view's dimensions, asked where the descriptor is loaded, are rebuilt in
//! the GFX10 fields. A dword the host has no value for, an address or a
//! format, stays missing, and so does every dword of a load nothing reads
//! as a number. A buffer's descriptor read through its record takes the
//! record's dwords, the console's own, where its kind word says the slot
//! holds one.

use super::attempt::{Attempt, Form};
use super::descriptor::Need;
use super::image::Shape;
use super::options::AmdForms;
use crate::dxil::op::properties;
use crate::dxil::{self, Binary, Predicate};
use crate::emit::binding::HostWord;
use crate::front::ir::{Op, Site, Value};
use crate::isa::Encoding;
use crate::isa::effects::Register;
use crate::isa::fields::Field;
use crate::native::{ResourceKind, RootKind};
use crate::trace::{Base, Role, Source};

/// Why the dwords of a descriptor load nothing uses as a descriptor are
/// missing as numbers.
pub(super) const AS_DATA: &str = "a descriptor read only as data";

/// Why a descriptor dword the host has no value for is missing.
const NO_VALUE: &str = "a descriptor's address or format read as data";

/// Why a constant buffer's descriptor read as a number is missing.
const CONSTANT: &str = "a constant buffer's descriptor read as data";

/// Why a sampler's descriptor read as a number is missing.
const SAMPLER: &str = "a sampler's descriptor read as data";

/// Whether a descriptor dword missing for `reason` is stale: one the host
/// has no value for, an address, a format, a constant buffer's or a
/// sampler's.
pub(super) fn stale(reason: &str) -> bool {
    reason == NO_VALUE || reason == CONSTANT || reason == SAMPLER
}

/// Why a descriptor some other instruction uses, read as a number, is
/// missing.
const OTHER_USE: &str = "a scalar memory read as data";

/// Why a cube's or a multisampled image's descriptor read as a number is
/// missing.
const DIMENSION: &str = "an image dimension (cube or MSAA)";

/// The dwords of an image descriptor.
const IMAGE_DWORDS: u32 = 8;

/// The dwords of a buffer descriptor.
const BUFFER_DWORDS: u32 = 4;

/// The bytes of a console view's descriptor in a table.
const CONSOLE_VIEW_BYTES: u32 = 32;

/// The identity channel swizzle of an image descriptor's dword 3.
const IDENTITY: u32 = 0xFAC;

/// The bit a view's rebuilt dword 1 always has: no field of an image
/// descriptor's dword 1 holds bit 29, and on the console a view's dword 1
/// is never 0, its format being set, as only a null descriptor's is.
pub(super) const PRESENT: u32 = 1 << 29;

/// What a descriptor is, as its use says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sized {
    /// An image of this shape, for writing where `unordered`.
    Image {
        /// Its shape.
        shape: Shape,
        /// Whether its view is one for writing.
        unordered: bool,
    },
    /// A buffer of elements of `stride` bytes, read raw unless `typed`.
    Buffer {
        /// The bytes of an element; 0 or 1 for bytes.
        stride: u32,
        /// Whether its view is typed.
        typed: bool,
        /// Whether its view is one for writing.
        unordered: bool,
    },
}

impl<'a> Attempt<'a> {
    /// The forms of the `count` dwords the descriptor load `op` writes, by
    /// place: where some instruction reads a dword as a number, the field
    /// the host view's dimensions give it, or why there is none; for a load
    /// whose dwords lanes copy into VGPRs and nothing uses as a descriptor,
    /// each dword's place, the load's dword offset plus its own; for a load
    /// a sampler comes from that nothing else sizes, missing and stale; for a load
    /// of a buffer view whole at the start of a table entry, dwords 0 and 1
    /// the view's title address where nothing else gives them; missing for
    /// a dword nothing reads as a number.
    pub(super) fn descriptor_words(&mut self, op: &Op, count: u8) -> Vec<Form> {
        let mut forms = vec![Form::Missing(AS_DATA); usize::from(count)];
        let read = self.numbers_read(op);
        if !read.iter().any(|&read| read) {
            return forms;
        }
        let site = self.site;
        let mut done = vec![false; usize::from(count)];
        for first in 0..u32::from(count) {
            let at = usize::try_from(first).unwrap_or(usize::MAX);
            if done.get(at).copied().unwrap_or(true) {
                continue;
            }
            let Some(sized) = self
                .use_of(site, first)
                .or_else(|| self.unused_kind(site, first, (count, &read)).map(Ok))
            else {
                continue;
            };
            let span = match sized {
                Ok(Sized::Image { .. }) => IMAGE_DWORDS,
                _ => BUFFER_DWORDS,
            };
            let fields = match sized {
                Ok(sized) => self.fields(site, first, sized),
                Err(reason) => Err(reason),
            };
            for dword in 0..span {
                let place = usize::try_from(first + dword).unwrap_or(usize::MAX);
                let (Some(slot), Some(taken)) = (forms.get_mut(place), done.get_mut(place)) else {
                    continue;
                };
                *taken = true;
                if !read.get(place).copied().unwrap_or(false) {
                    continue;
                }
                *slot = match &fields {
                    Ok(fields) => fields
                        .get(usize::try_from(dword).unwrap_or(usize::MAX))
                        .copied()
                        .flatten()
                        .map_or(Form::Missing(NO_VALUE), Form::Number),
                    Err(reason) => Form::Missing(reason),
                };
            }
        }
        if !done.contains(&true)
            && self.trace.lane_copied.binary_search(&site).is_ok()
            && let Some(address) = self.trace.accesses.get(&site)
        {
            let first = address.offset / 4;
            for (place, (&read, form)) in (0_u32..).zip(read.iter().zip(forms.iter_mut())) {
                if read {
                    *form = Form::Number(self.int(first + place));
                }
            }
            return forms;
        }
        let sampled = self.trace.descriptors.iter().any(|descriptor| {
            descriptor.role == Role::Sampler
                && (0..u32::from(count)).any(|first| reaches(&descriptor.source, site, first))
        });
        if !done.contains(&true) && sampled {
            for (form, &read) in forms.iter_mut().zip(&read) {
                if read {
                    *form = Form::Missing(SAMPLER);
                }
            }
            return forms;
        }
        self.record_numbers(site, &read, &mut forms);
        if u32::from(count) <= BUFFER_DWORDS
            && let Some((slot, dword)) = self.view_entry(site)
        {
            for (place, &read) in read.iter().enumerate() {
                let unmade = matches!(
                    forms.get(place),
                    Some(Form::Missing(reason)) if *reason == AS_DATA || *reason == NO_VALUE
                );
                let form = match place {
                    _ if !read || !unmade => continue,
                    0 => Form::Number(self.host_word(HostWord::ViewAddressLow, slot, dword)),
                    1 => Form::Number(self.host_word(HostWord::ViewAddressHigh, slot, dword)),
                    _ => Form::Missing(NO_VALUE),
                };
                if let Some(slot) = forms.get_mut(place) {
                    *slot = form;
                }
            }
        }
        self.read_from_heap(site, &read, &mut forms);
        forms
    }

    /// Gives each dword of the descriptor load at `site` that `read` says
    /// is read as a number and nothing else gave in `forms` the title's own
    /// dword from its heap, where the load's table has one.
    fn read_from_heap(&mut self, site: Site, read: &[bool], forms: &mut [Form]) {
        let unmade = |form: &Form| matches!(form, Form::Missing(reason) if *reason == AS_DATA);
        let wanted = forms
            .iter()
            .zip(read)
            .any(|(form, &read)| read && unmade(form));
        let count = u8::try_from(forms.len()).unwrap_or(u8::MAX);
        if wanted && let Some(words) = self.heap_dwords(site, count) {
            for ((form, &read), word) in forms.iter_mut().zip(read).zip(words) {
                if read && unmade(form) {
                    *form = Form::Number(word);
                }
            }
        }
    }

    /// The `count` dwords the descriptor load at `site` reads, as the title
    /// wrote them into its heap: from title memory at the title address of
    /// the load's table, which the host gives for its root slot, past the
    /// tracked offset and the computed part; none where the load's base is
    /// no table or resource heap, or the computed part is missing.
    fn heap_dwords(&mut self, site: Site, count: u8) -> Option<Vec<dxil::Value>> {
        let address = *self.trace.accesses.get(&site)?;
        let Base::Parameter(place) = address.base else {
            return None;
        };
        let parameter = *self.native.layout.get(place)?;
        if !matches!(parameter.kind, RootKind::Table | RootKind::ResourceHeap) {
            return None;
        }
        let slot = u32::from(parameter.slot);
        let low = self.host_word(HostWord::TableAddressLow, slot, 0);
        let high = self.host_word(HostWord::TableAddressHigh, slot, 0);
        let mut byte = self.int(address.offset);
        if let Some(computed) = address.computed {
            let computed = self.number(computed).ok()?;
            byte = self.binary(Binary::Add, byte, computed);
        }
        Some(self.title_dwords([low, high], byte, count))
    }

    /// The table's root slot and the dword the descriptor load at `site`
    /// reads a buffer view whole from at the start of a table entry: a
    /// load from a table at a constant offset, a multiple of a console
    /// view's 32 bytes, whose used entry there is a four-dword view for
    /// reading or writing.
    fn view_entry(&self, site: Site) -> Option<(u32, u32)> {
        let address = self.trace.accesses.get(&site)?;
        if address.computed.is_some() || !address.offset.is_multiple_of(CONSOLE_VIEW_BYTES) {
            return None;
        }
        let Base::Parameter(place) = address.base else {
            return None;
        };
        let parameter = self.native.layout.get(place)?;
        if parameter.kind != RootKind::Table {
            return None;
        }
        let dword = address.offset / 4;
        let binding = self.table_binding(site, 0)?;
        let view = matches!(binding.kind, ResourceKind::Srv | ResourceKind::Uav)
            && u32::from(binding.descriptor_dwords) == BUFFER_DWORDS;
        view.then_some((u32::from(parameter.slot), dword))
    }

    /// Which of the dwords `op` writes some instruction reads as a number:
    /// anywhere but as a memory instruction's descriptor, joins followed.
    fn numbers_read(&self, op: &Op) -> Vec<bool> {
        let mut origin: Vec<(Value, usize)> = op
            .writes
            .iter()
            .enumerate()
            .map(|(place, &(_, value))| (value, place))
            .collect();
        let mut grown = true;
        while grown {
            grown = false;
            for phi in self.ir.blocks.iter().flat_map(|block| &block.phis) {
                if origin.iter().any(|&(value, _)| value == phi.value) {
                    continue;
                }
                let joined = phi.arguments.iter().find_map(|argument| {
                    origin
                        .iter()
                        .find(|&&(value, _)| value == *argument)
                        .map(|&(_, place)| place)
                });
                if let Some(place) = joined {
                    origin.push((phi.value, place));
                    grown = true;
                }
            }
        }
        let mut read = vec![false; op.writes.len()];
        for (block, code) in self.ir.blocks.iter().enumerate() {
            for (at, other) in code.ops.iter().enumerate() {
                let site = Site { block, op: at };
                for &(register, value) in &other.reads {
                    let Some(&(_, place)) = origin.iter().find(|&&(known, _)| known == value)
                    else {
                        continue;
                    };
                    let number =
                        !descriptor_operand(other, register) || self.address_base(site, other);
                    if number && let Some(slot) = read.get_mut(place) {
                        *slot = true;
                    }
                }
            }
        }
        read
    }

    /// Whether `op`, at `site`, is a scalar load the trace places in title
    /// memory by address, so that the SGPRs of its base hold an address.
    fn address_base(&self, site: Site, op: &Op) -> bool {
        op.machine.name().starts_with("s_load_")
            && self
                .trace
                .accesses
                .get(&site)
                .is_some_and(|address| address.base == Base::Memory)
    }

    /// What the descriptor the load at `load` reads from its dword `first`
    /// is, as the first instruction using it says, one other than a
    /// scalar load if there is one; none where nothing uses it there.
    ///
    /// # Errors
    ///
    /// Returns why a use says nothing the host can size.
    fn use_of(&self, load: Site, first: u32) -> Option<Result<Sized, &'static str>> {
        let uses: Vec<Site> = self
            .trace
            .descriptors
            .iter()
            .filter(|descriptor| {
                descriptor.role == Role::Resource && reaches(&descriptor.source, load, first)
            })
            .map(|descriptor| descriptor.site)
            .collect();
        let pick = uses
            .iter()
            .copied()
            .find(|&site| self.op_at(site).machine.encoding != Encoding::Smem)
            .or_else(|| uses.first().copied())?;
        let source = Source::Loaded { load, first };
        let kind = self.used(&source).map(|binding| binding.kind);
        let stride = self.used(&source).map_or(0, |binding| binding.stride);
        let using = self.op_at(pick);
        let name = using.machine.name();
        let writes = name.contains("store") || name.contains("atomic");
        let unordered = writes || kind == Some(ResourceKind::Uav);
        Some(match using.machine.encoding {
            Encoding::Mimg if name.starts_with("image_bvh") => Ok(Sized::Buffer {
                stride: 0,
                typed: false,
                unordered,
            }),
            Encoding::Mimg => {
                let dim = using.fields.memory.map_or(u8::MAX, |memory| memory.dim);
                Shape::of(dim, false)
                    .map(|shape| Sized::Image { shape, unordered })
                    .ok_or(DIMENSION)
            }
            Encoding::Mubuf | Encoding::Mtbuf if kind == Some(ResourceKind::Cbv) => Err(CONSTANT),
            Encoding::Mubuf | Encoding::Mtbuf => Ok(Sized::Buffer {
                stride,
                typed: name.starts_with("buffer_load_format")
                    || name.starts_with("buffer_store_format"),
                unordered,
            }),
            Encoding::Smem if kind == Some(ResourceKind::Srv) => Ok(Sized::Buffer {
                stride,
                typed: false,
                unordered: false,
            }),
            Encoding::Smem => Err(CONSTANT),
            _ => Err(OTHER_USE),
        })
    }

    /// What the descriptor the load at `load` reads from its dword `first`
    /// is when nothing uses it, which dwords of the load's `count` are
    /// `read` as numbers telling: a whole load of eight dwords, some of
    /// dwords 1 to 4 read but not dword 4, a 2D texture, the title reading
    /// the sizes of 2D textures only; of four dwords with dword 3 read, the
    /// first half of a 2D texture's, as the compiler loads it to take the
    /// sizes alone, since dword 3 holds an image's levels and nothing a
    /// buffer's size is made from; of four dwords with dword 2 read and not
    /// dword 3, a raw buffer of its table entry's stride. None for a load
    /// each lane copies, one a sampler is taken from, an entry of another
    /// kind than a view, and anything else.
    fn unused_kind(&self, load: Site, first: u32, (count, read): (u8, &[bool])) -> Option<Sized> {
        if first != 0 || self.trace.lane_copied.contains(&load) {
            return None;
        }
        let sampled = self.trace.descriptors.iter().any(|descriptor| {
            descriptor.role == Role::Sampler && reaches(&descriptor.source, load, first)
        });
        if sampled {
            return None;
        }
        let used = self.used(&Source::Loaded { load, first });
        let kind = used.map(|binding| binding.kind);
        if !matches!(kind, None | Some(ResourceKind::Srv | ResourceKind::Uav)) {
            return None;
        }
        let unordered = kind == Some(ResourceKind::Uav);
        let is_read = |dword: usize| read.get(dword).copied().unwrap_or(false);
        match u32::from(count) {
            IMAGE_DWORDS if (1..=3).any(is_read) && !is_read(4) => Some(Sized::Image {
                shape: Shape::of(1, false)?,
                unordered,
            }),
            BUFFER_DWORDS if is_read(3) => Some(Sized::Image {
                shape: Shape::of(1, false)?,
                unordered,
            }),
            BUFFER_DWORDS if is_read(2) => Some(Sized::Buffer {
                stride: used.map_or(0, |binding| binding.stride),
                typed: false,
                unordered,
            }),
            _ => None,
        }
    }

    /// The instruction at `site`.
    fn op_at(&self, site: Site) -> &'a Op {
        let ir = self.ir;
        &ir.blocks[site.block].ops[site.op]
    }

    /// The fields of the descriptor the load at `load` reads from its dword
    /// `first`, sized as `sized` says, from its dword on: an image's dwords
    /// 1 to 4, a buffer's record count in dword 2; none for the others.
    ///
    /// # Errors
    ///
    /// Returns why the view cannot be had.
    fn fields(
        &mut self,
        load: Site,
        first: u32,
        sized: Sized,
    ) -> Result<Vec<Option<dxil::Value>>, &'static str> {
        match sized {
            Sized::Image { shape, unordered } => {
                let need = Need::Texture {
                    kind: shape.kind,
                    unordered,
                    element: properties::FOUR_FLOATS,
                    ordered: false,
                };
                let handle = self.loaded(load, first, need)?;
                let level = if unordered {
                    self.out.module.undef(self.out.types.int)
                } else {
                    self.int(0)
                };
                let dimensions = self.size_of(handle, level);
                Ok(self.image_fields(dimensions, shape, unordered))
            }
            Sized::Buffer {
                stride,
                typed,
                unordered,
            } => {
                let need = if typed {
                    Need::Typed { unordered }
                } else {
                    Need::Raw { unordered }
                };
                let handle = if self.host.takes(&self.switches, AmdForms::SIZE_HANDLES) {
                    self.size_handle(load, first, need)?
                } else {
                    self.loaded(load, first, need)?
                };
                let undefined = self.out.module.undef(self.out.types.int);
                let dimensions = self.size_of(handle, undefined);
                let mut size = self.out.module.extract(self.current, dimensions, 0);
                if !typed && stride > 1 {
                    let stride = self.int(stride);
                    size = self.binary(Binary::UDiv, size, stride);
                }
                Ok(vec![None, None, Some(size), None])
            }
        }
    }

    /// An image's dwords 0 to 4 from the host view's `dimensions`, of
    /// `shape`, for writing where `unordered`: with w, h, d and L the
    /// width, height, depth or layers and levels less one, dword 1 holds
    /// w's low two bits at its top and [`PRESENT`], dword 2 the rest of w
    /// then h, dword 3 the identity swizzle, L and the type, dword 4 d. A
    /// view for writing has one level; a kind without a height or depth
    /// has a height or depth of one. Where the host's slot holds no view,
    /// its width 0, every dword is 0, as the console's null descriptor is,
    /// which programs tell by its dword 1.
    fn image_fields(
        &mut self,
        dimensions: dxil::Value,
        shape: Shape,
        unordered: bool,
    ) -> Vec<Option<dxil::Value>> {
        let one = self.int(1);
        let field = |attempt: &mut Self, index: u32| {
            let value = attempt
                .out
                .module
                .extract(attempt.current, dimensions, index);
            attempt.binary(Binary::Sub, value, one)
        };
        let width = field(self, 0);
        let zero = self.int(0);
        let whole = self.out.module.extract(self.current, dimensions, 0);
        let present = self.compare(Predicate::Ne, whole, zero);
        let (height, depth, kind) = match shape.kind {
            1 => (zero, zero, 8),
            2 => (field(self, 1), zero, 9),
            4 => (field(self, 1), field(self, 2), 10),
            6 => (zero, field(self, 1), 12),
            _ => (field(self, 1), field(self, 2), 13),
        };
        let levels = if unordered { zero } else { field(self, 3) };
        let thirty = self.int(30);
        let low = self.binary(Binary::Shl, width, thirty);
        let mark = self.int(PRESENT);
        let dword1 = self.binary(Binary::Or, low, mark);
        let two = self.int(2);
        let high = self.binary(Binary::LShr, width, two);
        let high = self.masked(high, 0x3FFF);
        let fourteen = self.int(14);
        let tall = self.binary(Binary::Shl, height, fourteen);
        let dword2 = self.binary(Binary::Or, high, tall);
        let sixteen = self.int(16);
        let last = self.binary(Binary::Shl, levels, sixteen);
        let fixed = self.int(IDENTITY | (kind << 28));
        let dword3 = self.binary(Binary::Or, fixed, last);
        let words =
            [dword1, dword2, dword3, depth].map(|word| Some(self.select(present, word, zero)));
        [None].into_iter().chain(words).collect()
    }
}

/// Whether some leaf of `source` is the load at `load` from its dword
/// `first`.
fn reaches(source: &Source, load: Site, first: u32) -> bool {
    match source {
        Source::Loaded {
            load: leaf,
            first: dword,
        } => *leaf == load && *dword == first,
        Source::Join { edges, .. } => edges.iter().any(|edge| reaches(edge, load, first)),
        Source::LaneJoin { edges, .. } => edges
            .iter()
            .flatten()
            .any(|edge| reaches(edge, load, first)),
        Source::Select { set, clear, .. } | Source::Lanes { set, clear, .. } => {
            reaches(set, load, first) || reaches(clear, load, first)
        }
        Source::Constant(_) | Source::Built { .. } | Source::Fetched { .. } => false,
    }
}

/// Whether `op` reads `register` as a memory instruction's descriptor.
fn descriptor_operand(op: &Op, register: Register) -> bool {
    let Some(memory) = op.fields.memory else {
        return false;
    };
    [memory.rsrc, memory.sampler]
        .into_iter()
        .flatten()
        .any(|field| match field {
            Field::Scalar { code, dwords } => {
                let first = u16::from(code);
                (first..first + u16::from(dwords)).contains(&register.0)
            }
            _ => false,
        })
}
