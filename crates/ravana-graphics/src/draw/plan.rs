//! A translated shader's table plan, spec 06 2.5: for each descriptor
//! table root slot its program reads, whether the table holds a constant
//! buffer or an unordered access view, the highest dword it reads at, its
//! entries in declaration order, the views the program picks from it by a
//! root constant, and the first entry of each descriptor it reads; and the
//! declaration order across slots. A draw rebuilds a table's title slots,
//! or makes the table afresh, from it (3.6.2).

use ravana_programs::native::{Binding, ResourceKind, RootKind};
use ravana_programs::trace::View;

/// The dwords of a view descriptor: a descriptor's number is its dword
/// offset over these.
pub const DESCRIPTOR_DWORDS: u32 = 8;

/// A descriptor a table entry reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    /// Its dword offset in the table.
    pub offset: u32,
    /// What kind of descriptor it is.
    pub kind: ResourceKind,
}

/// What a program reads of one table root slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotPlan {
    /// The root slot.
    pub slot: u8,
    /// Whether an entry is a constant buffer.
    pub cbv: bool,
    /// Whether an entry is an unordered access view.
    pub uav: bool,
    /// The highest dword offset an entry starts at.
    pub highest: u32,
    /// Its entries in declaration order.
    pub entries: Vec<Entry>,
    /// The views picked from it by a root constant.
    pub views: Vec<View>,
    /// Each descriptor number read with its first entry, by number.
    pub descriptors: Vec<(u32, usize)>,
    /// The descriptors, by number, sorted, whose constants its program
    /// reads as root constant views bound at their address, as the
    /// translation names them ([`SlotPlan::by_address`]).
    pub given: Vec<u32>,
    /// The key of `given` ([`SlotPlan::by_address_key`]), worked out once
    /// as they are named, since every bind of a table read through its
    /// list asks for it: 0 for none.
    pub given_key: u64,
    /// The descriptors, by number, sorted, whose words a bind's list of the
    /// table makes with `RAVANA_LIST_WORDS_READ`: those its program
    /// declares and those its code reads through the list, as the
    /// translation names them ([`TablePlan::lists_read`]); none where the
    /// code's reads are not known, as a replacement's, so its list holds
    /// every word.
    pub listed: Option<Vec<u32>>,
    /// A key of `listed`, worked out once as they are named, which the
    /// lists making only those words fold into their key, so they are told
    /// apart from lists making others: 0 for none.
    pub listed_key: u64,
    /// The descriptors, by number, sorted, whose buffers its program reads
    /// through their records, as the translation names them
    /// ([`TablePlan::records`]): a bind gives each whose record reads by
    /// address the null slot in its list and readies nothing for it
    /// (`super::records`).
    pub records: Vec<u32>,
    /// The descriptors, by number, sorted, whose textures its program reads
    /// through their records, as the translation names them
    /// ([`TablePlan::images`]): a bind gives each whose record names a view
    /// the null slot in its list and readies nothing for it
    /// (`super::images`).
    pub images: Vec<u32>,
}

impl SlotPlan {
    /// The first entry reading descriptor `number`.
    pub fn entry(&self, number: u32) -> Option<&Entry> {
        let found = self
            .descriptors
            .binary_search_by_key(&number, |&(number, _)| number)
            .ok()?;
        self.entries.get(self.descriptors[found].1)
    }

    /// A key of the descriptors its program reads by address
    /// ([`SlotPlan::by_address`]) and of whether each is read as constants,
    /// as its list gives each the null slot rather than a view, so the
    /// lists made for it are told apart from those of a program reading
    /// them through views or reading others so: 0 for none. Worked out as
    /// the descriptors are named ([`TablePlan::given`]).
    pub const fn by_address_key(&self) -> u64 {
        self.given_key
    }

    /// The key [`SlotPlan::by_address_key`] gives, worked out from `given`
    /// and the entries.
    fn key_of_given(&self) -> u64 {
        self.given.iter().fold(0, |key, &number| {
            let constants = self
                .entry(number)
                .is_some_and(|entry| entry.kind == ResourceKind::Cbv);
            let mixed = u64::from(number) << 1 | u64::from(constants);
            (key ^ (mixed + 1)).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        })
    }

    /// Whether its program reads the constants of descriptor `number` by
    /// address, as a root constant view each call binds where they lie, so
    /// its list gives the entry the null slot and makes no view of it.
    pub fn by_address(&self, number: u32) -> bool {
        self.given.binary_search(&number).is_ok()
    }

    /// Whether its program reads the buffer of descriptor `number` through
    /// its record ([`SlotPlan::records`]).
    pub fn reads_record(&self, number: u32) -> bool {
        self.records.binary_search(&number).is_ok()
    }

    /// Whether its program reads the texture of descriptor `number` through
    /// its record ([`SlotPlan::images`]).
    pub fn reads_image(&self, number: u32) -> bool {
        self.images.binary_search(&number).is_ok()
    }

    /// The key `listed_key` holds, worked out from `listed`.
    fn key_of_listed(&self) -> u64 {
        self.listed.as_ref().map_or(0, |listed| {
            listed.iter().fold(LISTED_SEED, |key, &number| {
                (key ^ (u64::from(number) + 1)).wrapping_mul(0x9E37_79B9_7F4A_7C15)
            })
        })
    }
}

/// What the key of the descriptors whose list words a table's binds make
/// starts from, so a plan listing none keys its lists apart from one
/// whose lists hold every word.
const LISTED_SEED: u64 = 0x2545_F491_4F6C_DD1D;

/// The numbers `read` names, by root slot and number, of the table at root
/// slot `slot`, sorted, each once.
fn numbers_of(read: &[(u8, u32)], slot: u8) -> Vec<u32> {
    let mut numbers: Vec<u32> = read
        .iter()
        .filter(|&&(root, _)| root == slot)
        .map(|&(_, number)| number)
        .collect();
    numbers.sort_unstable();
    numbers.dedup();
    numbers
}

/// What a program reads of its descriptor tables.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TablePlan {
    /// Each table slot read, in the order first declared.
    pub slots: Vec<SlotPlan>,
    /// Every entry as declared: its slot's place among `slots` and its
    /// place among that slot's entries.
    pub order: Vec<(usize, usize)>,
}

impl TablePlan {
    /// The plan with each slot's descriptors whose constants its program
    /// reads as root constant views, `listed` by root slot and number, as
    /// the translation names them.
    #[must_use]
    pub fn given(mut self, listed: &[(u8, u32)]) -> Self {
        for slot in &mut self.slots {
            slot.given = listed
                .iter()
                .filter(|&&(root, _)| root == slot.slot)
                .map(|&(_, number)| number)
                .collect();
            slot.given.sort_unstable();
            slot.given.dedup();
            slot.given_key = slot.key_of_given();
        }
        self
    }

    /// The plan with each slot's descriptors whose list words a bind
    /// makes: those it declares and those of `reads`, the entries whose
    /// list word its code reads by root slot and number, as the
    /// translation names them; where `reads` is none, as for a
    /// replacement's code, none, so every word is made.
    #[must_use]
    pub fn lists_read(mut self, reads: Option<&[(u8, u32)]>) -> Self {
        for slot in &mut self.slots {
            slot.listed = reads.map(|reads| {
                let mut listed: Vec<u32> = slot
                    .descriptors
                    .iter()
                    .map(|&(number, _)| number)
                    .chain(
                        reads
                            .iter()
                            .filter(|&&(root, _)| root == slot.slot)
                            .map(|&(_, number)| number),
                    )
                    .collect();
                listed.sort_unstable();
                listed.dedup();
                listed
            });
            slot.listed_key = slot.key_of_listed();
        }
        self
    }

    /// The plan with each slot's descriptors whose buffers its program
    /// reads through their records, `read` by root slot and number, as the
    /// translation names them (`HostProgram::record_reads`).
    #[must_use]
    pub fn records(mut self, read: &[(u8, u32)]) -> Self {
        for slot in &mut self.slots {
            slot.records = numbers_of(read, slot.slot);
        }
        self
    }

    /// The plan with each slot's descriptors whose textures its program
    /// reads through their records, `read` by root slot and number, as the
    /// translation names them.
    #[must_use]
    pub fn images(mut self, read: &[(u8, u32)]) -> Self {
        for slot in &mut self.slots {
            slot.images = numbers_of(read, slot.slot);
        }
        self
    }

    /// Whether any slot's program reads textures through their records.
    pub fn reads_images(&self) -> bool {
        self.slots.iter().any(|slot| !slot.images.is_empty())
    }

    /// The plan of a program reading `resources` and picking `views`.
    pub fn of(resources: &[Binding], views: &[View]) -> Self {
        let mut plan = Self::default();
        for binding in resources
            .iter()
            .filter(|binding| binding.root == RootKind::Table)
        {
            let place = plan
                .slots
                .iter()
                .position(|slot| slot.slot == binding.slot)
                .unwrap_or_else(|| {
                    plan.slots.push(SlotPlan {
                        slot: binding.slot,
                        cbv: false,
                        uav: false,
                        highest: 0,
                        entries: Vec::new(),
                        views: views
                            .iter()
                            .filter(|view| view.table == binding.slot)
                            .copied()
                            .collect(),
                        descriptors: Vec::new(),
                        given: Vec::new(),
                        given_key: 0,
                        listed: None,
                        listed_key: 0,
                        records: Vec::new(),
                        images: Vec::new(),
                    });
                    plan.slots.len() - 1
                });
            let slot = &mut plan.slots[place];
            slot.cbv |= binding.kind == ResourceKind::Cbv;
            slot.uav |= binding.kind == ResourceKind::Uav;
            slot.highest = slot.highest.max(binding.table_offset);
            let entry = slot.entries.len();
            slot.entries.push(Entry {
                offset: binding.table_offset,
                kind: binding.kind,
            });
            let number = binding.table_offset / DESCRIPTOR_DWORDS;
            if let Err(at) = slot
                .descriptors
                .binary_search_by_key(&number, |&(number, _)| number)
            {
                slot.descriptors.insert(at, (number, entry));
            }
            plan.order.push((place, entry));
        }
        plan
    }
}

#[cfg(test)]
mod tests {
    use ravana_programs::native::{Binding, ResourceKind, RootKind};
    use ravana_programs::trace::View;

    use super::{Entry, TablePlan};

    /// A binding of `kind` at dword `offset` of the table in root `slot`.
    fn binding(slot: u8, offset: u32, kind: ResourceKind, root: RootKind) -> Binding {
        Binding {
            kind,
            root,
            table_offset: offset,
            lower_bound: 0,
            stride: 32,
            descriptor_dwords: 8,
            user_data: 0,
            slot,
        }
    }

    /// Entries keep their declaration order per slot and across slots; a
    /// slot knows its constant buffers, unordered access views, highest
    /// dword and picked views; each descriptor's first entry is found by
    /// its number; bindings outside tables are left out.
    #[test]
    fn plans_tables() {
        let resources = [
            binding(2, 16, ResourceKind::Srv, RootKind::Table),
            binding(3, 0, ResourceKind::Uav, RootKind::Table),
            binding(2, 0, ResourceKind::Cbv, RootKind::Table),
            binding(2, 16, ResourceKind::Srv, RootKind::Table),
            binding(5, 0, ResourceKind::Srv, RootKind::Descriptor),
        ];
        let views = [View {
            table: 3,
            constant: 1,
            dword: 0,
            offset: 64,
            shift: 5,
        }];
        let plan = TablePlan::of(&resources, &views);
        assert_eq!(plan.slots.len(), 2);
        let (two, three) = (&plan.slots[0], &plan.slots[1]);
        assert_eq!(
            (two.slot, two.cbv, two.uav, two.highest),
            (2, true, false, 16)
        );
        assert_eq!(
            (three.slot, three.cbv, three.uav, three.highest),
            (3, false, true, 0)
        );
        assert_eq!(three.views, views);
        assert_eq!(two.views.len(), 0);
        assert_eq!(two.descriptors, [(0, 1), (2, 0)]);
        assert_eq!(
            two.entry(2),
            Some(&Entry {
                offset: 16,
                kind: ResourceKind::Srv
            })
        );
        assert_eq!(two.entry(1), None);
        assert_eq!(plan.order, [(0, 0), (1, 0), (0, 1), (0, 2)]);
    }

    /// A plan giving no descriptor by address keys its lists 0, as before;
    /// one giving descriptors by address names them, and plans giving
    /// others, or the same ones read as other kinds, key theirs apart; each
    /// key, worked out once as the descriptors are named, is the one their
    /// entries give.
    #[test]
    fn keys_lists_by_what_they_give() {
        let mixed = [
            binding(2, 0, ResourceKind::Cbv, RootKind::Table),
            binding(2, 8, ResourceKind::Srv, RootKind::Table),
        ];
        let views = [
            binding(2, 0, ResourceKind::Srv, RootKind::Table),
            binding(2, 8, ResourceKind::Srv, RootKind::Table),
        ];
        let none = TablePlan::of(&mixed, &[]);
        let both = TablePlan::of(&mixed, &[]).given(&[(2, 1), (2, 0), (3, 4)]);
        let first = TablePlan::of(&mixed, &[]).given(&[(2, 0)]);
        let read_alike = TablePlan::of(&views, &[]).given(&[(2, 0), (2, 1)]);
        let keys = [&none, &both, &first, &read_alike].map(|plan| plan.slots[0].by_address_key());
        assert_eq!(keys[0], 0);
        assert_eq!(both.slots[0].given, [0, 1]);
        assert!(both.slots[0].by_address(1) && !first.slots[0].by_address(1));
        assert!(keys[1] != keys[2] && keys[1] != keys[3] && keys[2] != 0);
        let worked = [&none, &both, &first, &read_alike].map(|plan| plan.slots[0].key_of_given());
        assert_eq!(keys, worked);
    }
}
