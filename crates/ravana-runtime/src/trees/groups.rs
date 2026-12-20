//! Tree groups stay active as far as their trees' meshes now reach. A job
//! filters the groups by their activation range (`+0x4F2EA90`) before
//! either layout is culled by distance; a tree group's range is the
//! group's tree type's model distance and the margin of its spread. The
//! filter is handed a copy of the group's header pointing at a copy of
//! the job's rows, each tree group's range lengthened; nothing of the
//! game's is written. The filter reads of a group only its flags and its
//! input: the compact layout's eighteen columns from `+0x50`, the rows of
//! four bytes the fifth, and the other layout's rows of 80 bytes from
//! `+0x08`, each the job's start on.

use super::reach::{SAME, activation};
use super::read;

/// In a group: its flags, two bytes, the compact layout's at bit 0.
const FLAGS: usize = 0x28;

/// In a compact group: its first column, the actors, eight bytes each.
const COLUMNS: usize = 0x50;

/// The compact layout's columns.
const COLUMN_COUNT: usize = 18;

/// The words of a group's header copied.
const WORDS: usize = 28;

/// A row's word holding a group's class past bit 16 and its range in its
/// low 16 bits, and the rows' stride, in each layout: the compact layout's
/// rows of four bytes at `+0x70`, the other's of 80 bytes at `+0x08`,
/// whose first eight bytes are its actor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Layout {
    /// Where the rows' address lies in the group.
    rows: usize,
    /// A row's bytes.
    stride: usize,
    /// Where the word lies in a row.
    word: usize,
}

/// The compact layout.
const COMPACT: Layout = Layout {
    rows: 0x70,
    stride: 4,
    word: 0,
};

/// The other layout.
const WIDE: Layout = Layout {
    rows: 0x08,
    stride: 80,
    word: 24,
};

/// A tree group's class in a row's word.
const TREE_CLASS: u32 = 12;

/// In a tree group's actor: the model distance, four bytes.
const MODEL: usize = 0xE8;

/// In a tree group's actor: its tree type's index, four bytes.
const TYPE: usize = 0xEC;

/// A tree type's bytes.
const TYPE_BYTES: usize = 0xE0;

/// In a tree type: whether it has a billboard, a byte.
const BILLBOARD: usize = 0x24;

/// The copy of a group's header handed to the filter.
#[repr(C, align(16))]
#[derive(Debug)]
pub(super) struct Group([usize; WORDS]);

impl Group {
    /// Its address.
    pub(super) fn address(&self) -> usize {
        self.0.as_ptr().addr()
    }
}

/// The model distance of the tree group actor at `actor`, of the class at
/// `class`, with the tree types at `types`; none for another actor or a
/// type without a billboard.
///
/// # Safety
///
/// `actor` is 0 or a live actor of the job's.
unsafe fn model(actor: usize, class: usize, types: usize) -> Option<u32> {
    if actor == 0 || types == 0 || unsafe { read::<usize>(actor) } != class {
        return None;
    }
    let index = unsafe { read::<u32>(actor + TYPE) };
    if index == u32::MAX {
        return None;
    }
    let kind = types + usize::try_from(index).ok()? * TYPE_BYTES;
    if unsafe { read::<u8>(kind + BILLBOARD) } == 0 {
        return None;
    }
    Some(unsafe { read::<u32>(actor + MODEL) })
}

/// The copy of the group at `group`'s header for the filter, the job's
/// `count` rows from `start` copied into `rows`, each tree group's range
/// lengthened by `multiple`; none where no range changes. `class` is the
/// tree group actors' class and `types` the tree types.
///
/// # Safety
///
/// `group` is the job's live group, whose rows from `start` hold `count`
/// and lie in a buffer padded to sixteen bytes, and which the filter reads
/// on this thread while the copy lives.
pub(super) unsafe fn widened(
    group: usize,
    start: usize,
    count: usize,
    multiple: f32,
    rows: &mut Vec<u128>,
    (class, types): (usize, usize),
) -> Option<Group> {
    if multiple <= SAME || count == 0 {
        return None;
    }
    let flags = unsafe { read::<u16>(group + FLAGS) };
    let layout = if flags & 1 != 0 { COMPACT } else { WIDE };
    let first = unsafe { read::<usize>(group + layout.rows) };
    let actors = if layout == COMPACT {
        unsafe { read::<usize>(group + COLUMNS) }
    } else {
        first
    };
    if first == 0 || actors == 0 {
        return None;
    }
    let data = first + start * layout.stride;
    let mut copy: Option<Group> = None;
    for row in 0..count {
        let at = row * layout.stride + layout.word;
        let word = unsafe { read::<u32>(data + at) };
        if (word >> 16) & 15 != TREE_CLASS {
            continue;
        }
        let actor_at = if layout == COMPACT {
            actors + (start + row) * 8
        } else {
            actors + (start + row) * layout.stride
        };
        let actor = unsafe { read::<usize>(actor_at) };
        let Some(model) = (unsafe { model(actor, class, types) }) else {
            continue;
        };
        let range = word.to_le_bytes();
        let range = u16::from_le_bytes([range[0], range[1]]);
        let lengthened = activation(range, model, multiple);
        if lengthened == range {
            continue;
        }
        if copy.is_none() {
            let mut header = Group([0; WORDS]);
            header.0[FLAGS / 8] = usize::from(flags);
            if layout == COMPACT {
                for column in 0..COLUMN_COUNT {
                    header.0[COLUMNS / 8 + column] =
                        unsafe { read::<usize>(group + COLUMNS + column * 8) };
                }
            }
            let bytes = (count * layout.stride).next_multiple_of(16);
            rows.clear();
            rows.resize(bytes / 16, 0);
            let from = std::ptr::with_exposed_provenance::<u8>(data);
            let to = rows.as_mut_ptr().cast::<u8>();
            unsafe { std::ptr::copy_nonoverlapping(from, to, bytes) };
            header.0[layout.rows / 8] = to.addr().wrapping_sub(start * layout.stride);
            copy = Some(header);
        }
        let length = rows.len() * 16;
        let bytes =
            unsafe { std::slice::from_raw_parts_mut(rows.as_mut_ptr().cast::<u8>(), length) };
        if let Some(place) = bytes.get_mut(at..at + 2) {
            place.copy_from_slice(&lengthened.to_le_bytes());
        }
    }
    copy
}

#[cfg(test)]
mod tests {
    use super::{COLUMNS, Group, TYPE_BYTES, WORDS, widened};
    use crate::trees::reach::activation;

    /// The class the fixtures' tree actors have.
    const CLASS: usize = 0x1234;

    /// Runs `widened` on the fixture's header.
    fn run(
        header: &[usize; WORDS],
        start: usize,
        count: usize,
        multiple: f32,
        rows: &mut Vec<u128>,
        types: usize,
    ) -> Option<Group> {
        unsafe {
            widened(
                header.as_ptr().addr(),
                start,
                count,
                multiple,
                rows,
                (CLASS, types),
            )
        }
    }

    /// In both layouts, each tree row of a tree actor with a billboard gets
    /// its range lengthened in a copy of the job's rows, the game's rows
    /// left; a multiple of 1 makes no copy.
    #[test]
    fn tree_rows_lengthen_in_a_copy() {
        let mut types = [0_u8; 2 * TYPE_BYTES];
        types[0x24] = 1;
        let mut tree = [0_usize; 0xF0 / 8];
        tree[0] = CLASS;
        tree[0xE8 / 8] = 120;
        let mut other_type = tree;
        other_type[0xE8 / 8] |= 1 << 32;
        let mut no_type = tree;
        no_type[0xE8 / 8] |= (u32::MAX as usize) << 32;
        let mut other_class = tree;
        other_class[0] = 1;
        let actors = [
            0,
            0,
            0,
            0,
            tree.as_ptr().addr(),
            other_type.as_ptr().addr(),
            no_type.as_ptr().addr(),
            other_class.as_ptr().addr(),
            tree.as_ptr().addr(),
            0,
            0,
            0,
        ];
        let mut rows_copy = Vec::new();
        for compact in [true, false] {
            let (slot, stride, field) = if compact { (14, 1, 0) } else { (1, 20, 6) };
            let mut rows = vec![0_u32; actors.len() * stride];
            for (index, &actor) in actors.iter().enumerate() {
                if !compact {
                    rows[index * stride] = u32::try_from(actor & 0xFFFF_FFFF).unwrap();
                    rows[index * stride + 1] = u32::try_from(actor >> 32).unwrap();
                }
                rows[index * stride + field] = if index == 8 { 0x010B_007E } else { 0x010C_007E };
            }
            let mut header = [0_usize; WORDS];
            header[5] = usize::from(compact);
            header[COLUMNS / 8] = actors.as_ptr().addr();
            header[slot] = rows.as_ptr().addr();
            let game = rows.clone();
            for multiple in [10.0, 1.25, 1.0, 10.0] {
                let copy = run(
                    &header,
                    4,
                    5,
                    multiple,
                    &mut rows_copy,
                    types.as_ptr().addr(),
                );
                assert_eq!(game, rows);
                if multiple <= 1.0 {
                    assert!(copy.is_none());
                    continue;
                }
                let input = copy.unwrap().0[slot];
                let begin = 4 * stride;
                let length = if compact { 8 } else { 5 * stride };
                let mut wanted = game[begin..begin + length].to_vec();
                wanted[field] = 0x010C_0000 | u32::from(activation(126, 120, multiple));
                let place = std::ptr::with_exposed_provenance::<u32>(input + 4 * begin);
                let got = unsafe { std::slice::from_raw_parts(place, length) };
                assert_eq!(got, wanted.as_slice(), "compact {compact}");
            }
        }
    }
}
