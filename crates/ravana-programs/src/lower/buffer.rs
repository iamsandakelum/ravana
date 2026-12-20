//! Buffer instructions: cache invalidations, which emit nothing; raw loads
//! and stores of one to four dwords, at the byte their address, scalar
//! offset and descriptor give, an index of a table entry's elements
//! counted in its stride; loads and stores of a byte or 16 bits, through
//! the dwords that hold them; typed loads and stores of one to four
//! channels at the element their index gives; and loads of a constant
//! buffer's rows. Each goes through the resource its descriptor names; a
//! raw load, or one of a byte or 16 bits, through a table's view for
//! reading reads the view's record where the host reads records
//! ([`Attempt::record_entry`]), and so does a typed load of 32-bit
//! channels there where the host reads buffers through their handles
//! ([`Attempt::typed_record`]).

use super::atomic::atomic;
use super::attempt::Attempt;
use super::descriptor::{Need, Resource};
use super::operand::UNREAD;
use super::records::Moved;
use crate::dxil::{self, Binary, Predicate, op::Operation};
use crate::front::ir::Op;
use crate::isa::effects::Register;
use crate::isa::fields::{Field, Memory, NULL};
use crate::native::ResourceKind;
use crate::trace::{Base, Role, Source};

/// Why a buffer access to the local data share or with tfe is refused.
const LDS_OR_TFE: &str = "a buffer access to LDS or with tfe";

/// Why a buffer access whose descriptor the trace does not follow is
/// refused.
const UNTRACKED: &str = "an untracked buffer";

/// The bit of the host's view word that marks an integer format.
const INTEGER_FORMAT: u32 = 1 << 31;

/// The bit of the host's view word that marks a signed integer format.
const SIGNED_FORMAT: u32 = 1 << 30;

/// The bits of a half.
const HALF_BITS: u32 = 0xFFFF;

/// Why an indexed access whose stride is not a whole number of dwords is
/// refused.
pub(super) const UNKNOWN_STRIDE: &str = "a structured buffer of unknown stride";

/// Why a typed load at an offset is refused.
const TYPED_LOAD_AT: &str = "a typed buffer load at an offset";

/// Why a typed store of some channels, or at an offset, is refused.
const TYPED_STORE: &str = "a typed buffer store of some channels or at an offset";

/// The source code of the inline constant 0.
pub(super) const ZERO: u16 = 128;

/// The bytes of a constant buffer's row.
const ROW: u32 = 16;

/// Why a byte or 16-bit access by an index that does not count bytes is
/// refused.
pub(super) const NARROW_INDEX: &str = "a byte or 16-bit buffer access by index";

/// The host's atomic operation code of a bitwise and.
const ATOMIC_AND: u32 = 1;

/// The host's atomic operation code of a bitwise or.
const ATOMIC_OR: u32 = 2;

/// The bits of the next dword a 16-bit store at a dword's last byte
/// leaves alone.
const ABOVE_LOW_BYTE: u32 = 0xFFFF_FF00;

/// A load or store of a byte or 16 bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Narrow {
    /// Whether it stores.
    pub(super) store: bool,
    /// Its bits: 8 or 16.
    pub(super) bits: u32,
    /// Whether a load extends the value's sign.
    pub(super) signed: bool,
}

/// The load or store of a byte or 16 bits `name` is; none for any other
/// instruction.
fn narrow(name: &str) -> Option<Narrow> {
    let (store, bits, signed) = match name {
        "buffer_load_ubyte" => (false, 8, false),
        "buffer_load_sbyte" => (false, 8, true),
        "buffer_load_ushort" => (false, 16, false),
        "buffer_load_sshort" => (false, 16, true),
        "buffer_store_byte" => (true, 8, false),
        "buffer_store_short" => (true, 16, false),
        _ => return None,
    };
    Some(Narrow {
        store,
        bits,
        signed,
    })
}

/// What a buffer instruction moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Access {
    /// Whether it stores.
    store: bool,
    /// How many dwords or channels it moves.
    count: u8,
    /// Whether it moves elements of the view's format.
    typed: bool,
    /// Whether its channels are 16 bits, two a dword.
    d16: bool,
}

/// Where an access goes in its resource: an element and the byte in it,
/// or a byte and nothing.
type At = [dxil::Value; 2];

/// The last byte a raw access starts at where the host asks for bounded
/// offsets: below 2 GiB, room kept for the widest access.
const OFFSET_CEILING: u32 = 0x7fff_ffc0;

impl<'a> Attempt<'a> {
    /// Lowers the buffer instruction `op`: a cache invalidation emits
    /// nothing; a raw load or store of one to four dwords, or a typed one
    /// of one to four channels, goes through the resource its descriptor
    /// names, a load written under the guard and a store made only in the
    /// lanes the guard holds in. A load through a constant buffer reads
    /// its rows; a `tbuffer` load decodes the format it names; an atomic
    /// works on its dword.
    ///
    /// # Errors
    ///
    /// Refuses an access to the local data share or with tfe, an access
    /// of another kind by its name, an untracked descriptor, an index of
    /// a stride that is not a whole number of dwords, a typed access at an
    /// offset or a typed store of fewer than four channels, and whatever
    /// the address, the resource or the guard cannot have.
    pub(super) fn buffer(&mut self, op: &Op) -> Result<(), &'static str> {
        let name = op.machine.name();
        if matches!(name, "buffer_gl0_inv" | "buffer_gl1_inv") {
            return Ok(());
        }
        let memory = op.fields.memory.ok_or(name)?;
        if memory.flags.lds || memory.flags.tfe {
            return Err(LDS_OR_TFE);
        }
        if let Some(width) = name.strip_prefix("tbuffer_load_format_") {
            let (d16, width) = match width.strip_prefix("d16_") {
                Some(rest) => (true, rest),
                None => (false, width),
            };
            let count = match width {
                "x" => 1,
                "xy" => 2,
                "xyz" => 3,
                "xyzw" => 4,
                _ => return Err(name),
            };
            let source = self.descriptor(Role::Resource).ok_or(UNTRACKED)?;
            let kind = self.used(source).map(|binding| binding.kind);
            return self.formatted(op, &memory, source, (count, d16), kind);
        }
        if let Some(atomic) = atomic(name) {
            let source = self.descriptor(Role::Resource).ok_or(UNTRACKED)?;
            return self.buffer_atomic(op, &memory, source, atomic);
        }
        let narrow = narrow(name);
        let access = match narrow {
            Some(narrow) => Access {
                store: narrow.store,
                count: 1,
                typed: false,
                d16: false,
            },
            None => access(name).ok_or(name)?,
        };
        let source = self.descriptor(Role::Resource).ok_or(UNTRACKED)?;
        let kind = self.used(source).map(|binding| binding.kind);
        if access.typed {
            return self.typed(op, &memory, source, access, kind);
        }
        if kind == Some(ResourceKind::Cbv) {
            let (index, offset) = self.address(op, &memory)?;
            return self.constant_buffer(op, &memory, source, [index, offset], access.count);
        }
        let Access { store, count, .. } = access;
        let unordered = store || kind == Some(ResourceKind::Uav);
        let recorded = if unordered {
            None
        } else {
            self.record_entry(source)
        };
        if let Some(narrow) = narrow {
            if let Some(entry) = recorded {
                return self.record_load(op, &memory, source, entry, Moved::Field(narrow));
            }
            return self.narrow_access(op, &memory, source, narrow, unordered);
        }
        if let Some(entry) = recorded {
            return self.record_load(op, &memory, source, entry, Moved::Dwords(count));
        }
        let (handle, at) = self.raw_place(op, &memory, source, unordered)?;
        let data = memory.data.ok_or(name)?;
        if store {
            let words = (0..count)
                .map(|dword| self.dword(op, data, dword))
                .collect::<Result<Vec<_>, _>>()?;
            let guard = self.guard()?;
            self.guarded(guard, |attempt| {
                attempt.store_raw(handle, at, &words);
            });
            return Ok(());
        }
        let Field::Vector { register, .. } = data else {
            return Err(name);
        };
        let guard = self.guard()?;
        let words = self.load_raw(handle, at, count);
        for (register, word) in (u16::from(register)..).zip(words) {
            self.write_vgpr(op, Register::vector(register), word, guard);
        }
        Ok(())
    }

    /// The view and place a raw access `op`, whose memory fields are
    /// `memory`, reaches through the view `source` names, one for writing
    /// where `unordered`: an index adds to the byte through elements of one
    /// byte; through a view picked from the heap with no entry of the
    /// program's, it adds itself times the stride the host's table gives
    /// that slot; through a table entry, or a root view reached by address,
    /// of elements a whole number of dwords long it adds itself times their
    /// size; any other index stays one into a structured view.
    ///
    /// # Errors
    ///
    /// Refuses an index into elements of a size that is not a whole number
    /// of dwords, and returns why the address, the stride or the view
    /// cannot be had.
    pub(super) fn raw_place(
        &mut self,
        op: &Op,
        memory: &Memory,
        source: &'a Source,
        unordered: bool,
    ) -> Result<(dxil::Value, At), &'static str> {
        self.place(op, memory, source, (unordered, false))
    }

    /// As [`Attempt::raw_place`], and where `narrow` the access moves a
    /// byte or 16 bits, so an index must fold into the byte: one into
    /// elements of one byte, through a view picked from the heap, or through
    /// a table entry or a root view reached by address; any other is
    /// refused.
    ///
    /// # Errors
    ///
    /// As [`Attempt::raw_place`], and where `narrow` refuses an index that
    /// does not fold into the byte.
    pub(super) fn place(
        &mut self,
        op: &Op,
        memory: &Memory,
        source: &'a Source,
        (unordered, narrow): (bool, bool),
    ) -> Result<(dxil::Value, At), &'static str> {
        let used = self.used(source);
        let (index, mut offset) = self.address(op, memory)?;
        let stride = used.map_or(0, |binding| binding.stride);
        let folded =
            (matches!(source, Source::Loaded { .. }) && used.is_some()) || self.by_address(source);
        let picked = match source {
            Source::Loaded { load, first } if used.is_none() && self.heap_loaded(*load) => {
                Some((*load, *first))
            }
            _ => None,
        };
        let index = if let (Some(index), Some((load, first))) = (index, picked) {
            let stride = self.heap_stride(load, first)?;
            let bytes = self.binary(Binary::Mul, index, stride);
            offset = Some(self.plus(offset, bytes));
            None
        } else {
            index
        };
        let index = match index {
            Some(index) if stride == 1 => {
                offset = Some(self.plus(offset, index));
                None
            }
            Some(_) if narrow && (stride < 4 || !stride.is_multiple_of(4) || !folded) => {
                return Err(NARROW_INDEX);
            }
            Some(_) if stride < 4 || !stride.is_multiple_of(4) => return Err(UNKNOWN_STRIDE),
            Some(index) if folded => {
                let stride = self.int(stride);
                let bytes = self.binary(Binary::Mul, index, stride);
                offset = Some(self.plus(offset, bytes));
                None
            }
            other => other,
        };
        let need = match index {
            Some(_) => Need::Structured { stride, unordered },
            None => Need::Raw { unordered },
        };
        let resource = self.resource(source, need)?;
        if let Some(bytes) = resource.offset {
            offset = Some(self.plus(offset, bytes));
        }
        let offset = offset.unwrap_or_else(|| self.int(0));
        let at = match index {
            Some(index) => [index, offset],
            None => [offset, self.out.module.undef(self.out.types.int)],
        };
        Ok((resource.handle, at))
    }

    /// Lowers the load or store of a byte or 16 bits `op`, whose memory
    /// fields are `memory`, through the raw view `source` names, one for
    /// writing where `unordered`. A load reads the dword holding the byte,
    /// shifts it down to the byte, takes a half's high byte from the next
    /// dword where the half begins at a dword's last byte, and masks the
    /// value or extends its sign, written under the guard. A store, in the
    /// lanes the guard holds in, clears the field and sets it by two
    /// atomics on each dword it touches, so lanes writing other bytes of
    /// one dword keep theirs.
    ///
    /// # Errors
    ///
    /// Refuses an index that does not fold into the byte and data in
    /// anything but VGPRs, by the instruction's name; returns why the
    /// address, the view, the data or the guard cannot be had.
    fn narrow_access(
        &mut self,
        op: &Op,
        memory: &Memory,
        source: &'a Source,
        narrow: Narrow,
        unordered: bool,
    ) -> Result<(), &'static str> {
        let name = op.machine.name();
        let (handle, [byte, _]) = self.place(op, memory, source, (unordered, true))?;
        let data = memory.data.ok_or(name)?;
        let field = (1_u32 << narrow.bits) - 1;
        let within = self.masked(byte, 3);
        let aligned = self.masked(byte, !3);
        let three = self.int(3);
        let shift = self.binary(Binary::Shl, within, three);
        if narrow.store {
            let value = self.dword(op, data, 0)?;
            let value = self.masked(value, field);
            let guard = self.guard()?;
            self.guarded(guard, |attempt| {
                attempt.narrow_store(handle, [aligned, within, shift], value, narrow.bits);
            });
            return Ok(());
        }
        let Field::Vector { register, .. } = data else {
            return Err(name);
        };
        let guard = self.guard()?;
        let value = self.narrow_loaded(handle, [aligned, within, shift], narrow);
        self.write_vgpr(op, Register::vector(u16::from(register)), value, guard);
        Ok(())
    }

    /// The byte or 16 bits `narrow` loads at `byte` of the raw view
    /// `handle`, as [`Attempt::narrow_loaded`] reads them.
    pub(super) fn narrow_at(
        &mut self,
        handle: dxil::Value,
        byte: dxil::Value,
        narrow: Narrow,
    ) -> dxil::Value {
        let within = self.masked(byte, 3);
        let aligned = self.masked(byte, !3);
        let three = self.int(3);
        let shift = self.binary(Binary::Shl, within, three);
        self.narrow_loaded(handle, [aligned, within, shift], narrow)
    }

    /// The byte or 16 bits `narrow` loads from the dword at `aligned` of
    /// the raw view `handle`, at byte `within` of it, `shift` its bits: the
    /// dword shifted down, a half's high byte from the next dword where it
    /// begins at the dword's last byte, masked or widened by its sign.
    fn narrow_loaded(
        &mut self,
        handle: dxil::Value,
        [aligned, within, shift]: [dxil::Value; 3],
        narrow: Narrow,
    ) -> dxil::Value {
        let field = (1_u32 << narrow.bits) - 1;
        let three = self.int(3);
        let undefined = self.out.module.undef(self.out.types.int);
        let low = self.load_raw(handle, [aligned, undefined], 1)[0];
        let mut value = self.binary(Binary::LShr, low, shift);
        if narrow.bits == 16 {
            let four = self.int(4);
            let next = self.binary(Binary::Add, aligned, four);
            let high = self.load_raw(handle, [next, undefined], 1)[0];
            let eight = self.int(8);
            let high = self.binary(Binary::Shl, high, eight);
            let straddles = self.compare(Predicate::Eq, within, three);
            let zero = self.int(0);
            let high = self.select(straddles, high, zero);
            value = self.binary(Binary::Or, value, high);
        }
        if narrow.signed {
            let up = self.int(32 - narrow.bits);
            let raised = self.binary(Binary::Shl, value, up);
            self.binary(Binary::AShr, raised, up)
        } else {
            self.masked(value, field)
        }
    }

    /// Puts the `bits`-bit `value` at byte `within` of the dword at
    /// `aligned` of the raw view `handle`, `shift` the bits it moves up: an
    /// atomic and clears the field, an atomic or sets it; a half at the
    /// dword's last byte does the same with its high byte in the next
    /// dword's low byte.
    fn narrow_store(
        &mut self,
        handle: dxil::Value,
        [aligned, within, shift]: [dxil::Value; 3],
        value: dxil::Value,
        bits: u32,
    ) {
        let undefined = self.out.module.undef(self.out.types.int);
        let field = self.int((1_u32 << bits) - 1);
        let mask = self.binary(Binary::Shl, field, shift);
        let all = self.int(u32::MAX);
        let clear = self.binary(Binary::Xor, mask, all);
        let placed = self.binary(Binary::Shl, value, shift);
        let at = [aligned, undefined, undefined];
        self.atomic_call(handle, at, (ATOMIC_AND, None), clear);
        self.atomic_call(handle, at, (ATOMIC_OR, None), placed);
        if bits != 16 {
            return;
        }
        let three = self.int(3);
        let straddles = self.compare(Predicate::Eq, within, three);
        self.guarded(Some(straddles), |attempt| {
            let four = attempt.int(4);
            let next = attempt.binary(Binary::Add, aligned, four);
            let at = [next, undefined, undefined];
            let kept = attempt.int(ABOVE_LOW_BYTE);
            attempt.atomic_call(handle, at, (ATOMIC_AND, None), kept);
            let eight = attempt.int(8);
            let high = attempt.binary(Binary::LShr, value, eight);
            attempt.atomic_call(handle, at, (ATOMIC_OR, None), high);
        });
    }

    /// Lowers the typed buffer access `op`, whose memory fields are
    /// `memory`, through the view `source` names, used as `kind`: a load of
    /// `access.count` channels at the element its index gives, 0 without
    /// one, each channel's bits written under the guard; or a store of all
    /// four channels there, made in the lanes the guard holds in. 16-bit
    /// channels are halves two a dword, low first: a float format's taken
    /// from and given as halves, an integer format's, where the host's
    /// table says the view has one, as the value's low 16 bits, extended
    /// by its sign for a signed format. A stored channel the program's
    /// float work made, a float value's bits or a float-made dword, or a
    /// half of float halves going to a float format, is stored as 0 where
    /// it is a NaN or an infinity and the switches scrub them, and counted
    /// with bright values and those at the top of 16-bit floats where the
    /// program reports its events ([`Attempt::note_floats`]). At the
    /// program's view of one unsigned 32-bit channel, as
    /// [`Attempt::word_view_at`] finds it, 32-bit channels go as integers,
    /// bit for bit. A load of 32-bit channels through a table's view for
    /// reading takes the view its record names where buffers are read
    /// through their handles ([`Attempt::typed_record`]).
    ///
    /// # Errors
    ///
    /// Refuses an access at an offset, a store of fewer than four
    /// channels, and whatever the index, the data, the view or the guard
    /// cannot have.
    fn typed(
        &mut self,
        op: &Op,
        memory: &Memory,
        source: &'a Source,
        access: Access,
        kind: Option<ResourceKind>,
    ) -> Result<(), &'static str> {
        let name = op.machine.name();
        let at_offset = memory.flags.offen
            || memory.offset != 0
            || !matches!(
                memory.soffset,
                None | Some(Field::Scalar { code: NULL, .. } | Field::Inline(ZERO))
            );
        if access.store && (access.count != 4 || at_offset) {
            return Err(TYPED_STORE);
        }
        if at_offset {
            return Err(TYPED_LOAD_AT);
        }
        let unordered = access.store || kind == Some(ResourceKind::Uav);
        let word = !access.d16 && self.word_view_at(source, kind);
        let (need, channel) = if word {
            (Need::TypedWord { unordered }, self.out.types.int)
        } else {
            (Need::Typed { unordered }, self.out.types.float)
        };
        let resource = self.typed_resource(source, need, access.d16)?;
        let index = match (memory.flags.idxen, memory.address[0]) {
            (true, Some(field)) => self.dword(op, field, 0)?,
            (true, None) => return Err(UNREAD),
            (false, _) => self.int(0),
        };
        let data = memory.data.ok_or(name)?;
        let format = match (access.d16, source) {
            (true, Source::Loaded { load, first }) => Some(self.view_word(*load, *first)?),
            _ => None,
        };
        let integer = format.map(|word| self.format_kind(word));
        if access.store {
            let mut channels = Vec::with_capacity(4);
            let mut floats = Vec::with_capacity(4);
            for place in 0..4 {
                let value = if word {
                    self.dword(op, data, place)?
                } else if access.d16 {
                    let dword = self.dword(op, data, place / 2)?;
                    let high = place & 1 == 1;
                    let made = (self.switches.nan_scrub || self.reports_events())
                        && self.half_floats_made(op, data, place / 2);
                    if made && self.reports_events() {
                        floats.push(self.half_bits(dword, high));
                    }
                    self.stored_half(dword, (high, made && self.switches.nan_scrub), integer)
                } else {
                    let bits = self.dword(op, data, place)?;
                    let (stored, made) = self.stored_dword(op, data, place, bits);
                    if made {
                        floats.push(bits);
                    }
                    self.float_of(stored)
                };
                channels.push(value);
            }
            let guard = self.guard()?;
            self.note_floats(&floats, guard);
            self.guarded(guard, |attempt| {
                attempt.store_typed(resource.handle, index, &channels, channel);
            });
            return Ok(());
        }
        let Field::Vector { register, .. } = data else {
            return Err(name);
        };
        let guard = self.guard()?;
        let element = self.load_typed(resource.handle, index, channel);
        let mut words = Vec::new();
        for place in 0..u32::from(access.count) {
            let float = self.out.module.extract(self.current, element, place);
            if word {
                words.push(float);
                continue;
            }
            let bits = self.bits_of(float);
            words.push(if access.d16 {
                self.loaded_half(float, bits, integer)
            } else {
                bits
            });
        }
        if access.d16 {
            words = words
                .chunks(2)
                .map(|pair| match pair {
                    [low, high] => {
                        let sixteen = self.int(16);
                        let raised = self.binary(Binary::Shl, *high, sixteen);
                        self.binary(Binary::Or, *low, raised)
                    }
                    _ => pair[0],
                })
                .collect();
        }
        for (word, register) in words.into_iter().zip(u16::from(register)..) {
            self.write_vgpr(op, Register::vector(register), word, guard);
        }
        Ok(())
    }

    /// The resource a typed access needing `need` through the buffer
    /// `source` names goes through: where its channels are not of 16 bits,
    /// the view its record names where buffers are read through their
    /// handles ([`Attempt::typed_record`]); else the one `source` gives.
    ///
    /// # Errors
    ///
    /// Returns why the record or the resource cannot be had.
    fn typed_resource(
        &mut self,
        source: &'a Source,
        need: Need,
        d16: bool,
    ) -> Result<Resource, &'static str> {
        let handled = if d16 {
            None
        } else {
            self.typed_record(source, need)?
        };
        match handled {
            Some(handle) => Ok(Resource {
                handle,
                offset: None,
            }),
            None => self.resource(source, need),
        }
    }

    /// Whether the typed access through the view `source` names, used as
    /// `kind`, goes through the program's view of one unsigned 32-bit
    /// channel: a view for writing whose descriptor lies at the table's
    /// dword the lowering's modes name, in the table whose start the
    /// user-data dword they name holds.
    fn word_view_at(&self, source: &Source, kind: Option<ResourceKind>) -> bool {
        let (Some((user_data, dword)), Source::Loaded { load, first }) =
            (self.modes.word_view, source)
        else {
            return false;
        };
        let Some((Base::Parameter(place), byte)) = self.entry_of(*load, *first) else {
            return false;
        };
        kind == Some(ResourceKind::Uav)
            && byte == 4 * dword
            && self
                .native
                .layout
                .get(place)
                .is_some_and(|parameter| parameter.user_data == user_data)
    }

    /// Whether the host's view `word` says is of an integer format, and of
    /// a signed one, as bits.
    fn format_kind(&mut self, word: dxil::Value) -> [dxil::Value; 2] {
        let zero = self.int(0);
        [INTEGER_FORMAT, SIGNED_FORMAT].map(|bit| {
            let set = self.masked(word, bit);
            self.compare(Predicate::Ne, set, zero)
        })
    }

    /// The bits of the float the high half of `dword` holds where `high`,
    /// else its low half, widened exactly.
    fn half_bits(&mut self, dword: dxil::Value, high: bool) -> dxil::Value {
        let half = if high {
            let sixteen = self.int(16);
            self.binary(Binary::LShr, dword, sixteen)
        } else {
            self.masked(dword, HALF_BITS)
        };
        let widened = self.widened(half);
        self.bits_of(widened)
    }

    /// The channel a 16-bit typed store gives from the high half of
    /// `dword` where `high`, else its low half: the half widened, as 0
    /// where it is a NaN or an infinity and `scrub`, or where `integer`
    /// says the view has an integer format the half as an integer, extended
    /// by its sign for a signed one, as a float's bits.
    fn stored_half(
        &mut self,
        dword: dxil::Value,
        (high, scrub): (bool, bool),
        integer: Option<[dxil::Value; 2]>,
    ) -> dxil::Value {
        let sixteen = self.int(16);
        let half = if high {
            self.binary(Binary::LShr, dword, sixteen)
        } else {
            self.masked(dword, HALF_BITS)
        };
        let widened = self.widened(half);
        let widened = if scrub {
            let bits = self.bits_of(widened);
            let bits = self.scrubbed(bits);
            self.float_of(bits)
        } else {
            widened
        };
        let Some([integer, signed]) = integer else {
            return widened;
        };
        let raised = self.binary(Binary::Shl, half, sixteen);
        let extended = self.binary(Binary::AShr, raised, sixteen);
        let whole = self.select(signed, extended, half);
        let whole = self.float_of(whole);
        self.select(integer, whole, widened)
    }

    /// The half a 16-bit typed load gives of the channel `float` with bits
    /// `bits`: the float narrowed, or where `integer` says the view has an
    /// integer format its low 16 bits.
    fn loaded_half(
        &mut self,
        float: dxil::Value,
        bits: dxil::Value,
        integer: Option<[dxil::Value; 2]>,
    ) -> dxil::Value {
        let narrowed = self.narrowed(float);
        let Some([integer, _]) = integer else {
            return narrowed;
        };
        let low = self.masked(bits, HALF_BITS);
        self.select(integer, low, narrowed)
    }

    /// Lowers the buffer access `op`, whose memory fields are `memory`, as
    /// a load of `count` dwords from the rows of the constant buffer
    /// `source` names, at the byte the index in rows and offset `at` give,
    /// each written under the guard; with constant rows each row the dwords
    /// lie in is read once.
    ///
    /// # Errors
    ///
    /// Returns why the buffer or the guard cannot be had.
    fn constant_buffer(
        &mut self,
        op: &Op,
        memory: &Memory,
        source: &'a Source,
        [index, offset]: [Option<dxil::Value>; 2],
        count: u8,
    ) -> Result<(), &'static str> {
        let name = op.machine.name();
        let resource = self.resource(source, Need::Constant)?;
        let mut byte = offset;
        if let Some(bytes) = resource.offset {
            byte = Some(self.plus(byte, bytes));
        }
        if let Some(index) = index {
            let row = self.int(ROW);
            let rows = self.binary(Binary::Mul, index, row);
            byte = Some(self.plus(byte, rows));
        }
        let byte = byte.unwrap_or_else(|| self.int(0));
        let Some(Field::Vector { register, .. }) = memory.data else {
            return Err(name);
        };
        let guard = self.guard()?;
        if self.switches.optimisation.constant_rows() {
            let words = self.constant_dwords(resource.handle, byte, count);
            for (word, register) in words.into_iter().zip(u16::from(register)..) {
                self.write_vgpr(op, Register::vector(register), word, guard);
            }
            return Ok(());
        }
        for (dword, register) in (0..u32::from(count)).zip(u16::from(register)..) {
            let skip = self.int(4 * dword);
            let at = self.binary(Binary::Add, byte, skip);
            let word = self.constant_dword(resource.handle, at);
            self.write_vgpr(op, Register::vector(register), word, guard);
        }
        Ok(())
    }

    /// The four channels of type `channel`, floats or integers, of the
    /// element at `index` of the typed buffer `handle`, loaded in the
    /// current block.
    fn load_typed(
        &mut self,
        handle: dxil::Value,
        index: dxil::Value,
        channel: dxil::Type,
    ) -> dxil::Value {
        let types = self.out.types;
        let element = self.out.module.result_type(channel);
        let function = self.out.module.operation(
            Operation::BufferLoad,
            channel,
            element,
            &[types.handle, types.int, types.int],
        );
        let undefined = self.out.module.undef(types.int);
        self.out.module.call_operation(
            self.current,
            function,
            Operation::BufferLoad,
            &[handle, index, undefined],
        )
    }

    /// Stores the four `channels` of type `channel`, floats or integers,
    /// as the element at `index` of the typed buffer `handle`, every
    /// channel in the write mask as a typed store needs, in the current
    /// block.
    pub(super) fn store_typed(
        &mut self,
        handle: dxil::Value,
        index: dxil::Value,
        channels: &[dxil::Value],
        channel: dxil::Type,
    ) {
        let types = self.out.types;
        let function = self.out.module.operation(
            Operation::BufferStore,
            channel,
            types.void,
            &[
                types.handle,
                types.int,
                types.int,
                channel,
                channel,
                channel,
                channel,
                types.byte,
            ],
        );
        let undefined = self.out.module.undef(types.int);
        let mask = self.out.module.i8(0xF);
        let mut arguments = vec![handle, index, undefined];
        arguments.extend_from_slice(channels);
        arguments.push(mask);
        self.out
            .module
            .call_operation(self.current, function, Operation::BufferStore, &arguments);
    }

    /// The index and byte offset the address of `op`, whose memory fields
    /// are `memory`, gives: the index from the first address VGPR when it
    /// has one; the offset the immediate, the next address VGPR when it
    /// has one, and the scalar offset unless that is the null SGPR or 0,
    /// none when all are 0.
    ///
    /// # Errors
    ///
    /// Returns why a register it reads is missing.
    pub(super) fn address(
        &mut self,
        op: &Op,
        memory: &Memory,
    ) -> Result<(Option<dxil::Value>, Option<dxil::Value>), &'static str> {
        let vgpr = |attempt: &mut Self, dword| match memory.address[0] {
            Some(field) => attempt.dword(op, field, dword),
            None => Err(UNREAD),
        };
        let index = if memory.flags.idxen {
            Some(vgpr(self, 0)?)
        } else {
            None
        };
        let mut offset = (memory.offset != 0).then(|| self.int(memory.offset.cast_unsigned()));
        if memory.flags.offen {
            let vector = vgpr(self, u8::from(memory.flags.idxen))?;
            offset = Some(self.plus(offset, vector));
        }
        match memory.soffset {
            None | Some(Field::Scalar { code: NULL, .. } | Field::Inline(ZERO)) => {}
            Some(field) => {
                let scalar = self.dword(op, field, 0)?;
                offset = Some(self.plus(offset, scalar));
            }
        }
        Ok((index, offset))
    }

    /// `byte`, the first place of an access whose second place is
    /// `second`, held to [`OFFSET_CEILING`] where the host asks for bounded
    /// offsets ([`super::options::HostFacts::bounded_offsets`]) and the
    /// access is a raw one, whose second place is undefined; as it is
    /// otherwise.
    pub(super) fn bounded_byte(&mut self, byte: dxil::Value, second: dxil::Value) -> dxil::Value {
        let undefined = self.out.module.undef(self.out.types.int);
        if !self.host.bounded_offsets || second != undefined {
            return byte;
        }
        let ceiling = self.int(OFFSET_CEILING);
        self.integer_binary(Operation::UMin, byte, ceiling)
    }

    /// The `count` dwords at `at` of the buffer `handle`, loaded in the
    /// current block, a raw byte held where the host asks
    /// ([`Attempt::bounded_byte`]).
    pub(super) fn load_raw(&mut self, handle: dxil::Value, at: At, count: u8) -> Vec<dxil::Value> {
        let at = [self.bounded_byte(at[0], at[1]), at[1]];
        let types = self.out.types;
        let words = self.out.module.result_type(types.int);
        let function = self.out.module.operation(
            Operation::RawBufferLoad,
            types.int,
            words,
            &[types.handle, types.int, types.int, types.byte, types.int],
        );
        let mask = self.out.module.i8(mask(count));
        let align = self.int(4);
        let loaded = self.out.module.call_operation(
            self.current,
            function,
            Operation::RawBufferLoad,
            &[handle, at[0], at[1], mask, align],
        );
        (0..u32::from(count))
            .map(|dword| self.out.module.extract(self.current, loaded, dword))
            .collect()
    }

    /// Stores `words`, one to four, at `at` of the buffer `handle`, in the
    /// current block, a raw byte held where the host asks
    /// ([`Attempt::bounded_byte`]).
    pub(super) fn store_raw(&mut self, handle: dxil::Value, at: At, words: &[dxil::Value]) {
        let at = [self.bounded_byte(at[0], at[1]), at[1]];
        let types = self.out.types;
        let function = self.out.module.operation(
            Operation::RawBufferStore,
            types.int,
            types.void,
            &[
                types.handle,
                types.int,
                types.int,
                types.int,
                types.int,
                types.int,
                types.int,
                types.byte,
                types.int,
            ],
        );
        let undef = self.out.module.undef(types.int);
        let mut values = [undef; 4];
        for (value, &word) in values.iter_mut().zip(words) {
            *value = word;
        }
        let count = u8::try_from(words.len()).unwrap_or(4);
        let mask = self.out.module.i8(mask(count));
        let align = self.int(4);
        let [first, second, third, fourth] = values;
        self.out.module.call_operation(
            self.current,
            function,
            Operation::RawBufferStore,
            &[
                handle, at[0], at[1], first, second, third, fourth, mask, align,
            ],
        );
    }
}

/// What the raw or typed access `name` moves; none for any other buffer
/// instruction.
fn access(name: &str) -> Option<Access> {
    let (store, width) = name
        .strip_prefix("buffer_load_")
        .map(|width| (false, width))
        .or_else(|| {
            name.strip_prefix("buffer_store_")
                .map(|width| (true, width))
        })?;
    let (typed, d16, channels) = if let Some(channels) = width.strip_prefix("format_d16_") {
        (true, true, channels)
    } else if let Some(channels) = width.strip_prefix("format_") {
        (true, false, channels)
    } else {
        (false, false, width)
    };
    let count = match (typed, channels) {
        (false, "dword") | (true, "x") => 1,
        (false, "dwordx2") | (true, "xy") => 2,
        (false, "dwordx3") | (true, "xyz") => 3,
        (false, "dwordx4") | (true, "xyzw") => 4,
        _ => return None,
    };
    Some(Access {
        store,
        count,
        typed,
        d16,
    })
}

/// The channel mask of `count` dwords.
const fn mask(count: u8) -> u8 {
    (1 << count) - 1
}
