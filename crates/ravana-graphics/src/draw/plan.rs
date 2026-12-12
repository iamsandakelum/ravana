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
    /// Whether its program reads the constant buffers its list gives by
    /// address from title memory, as the translation was made to, so a
    /// list made for it gives them so ([`SlotPlan::by_address`]).
    pub by_address: bool,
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

    /// The descriptors its list gives by address ([`SlotPlan::by_address`])
    /// among the first 64, a bit each, for the lists made for it to be
    /// told apart from those of a program reading them through views.
    pub fn by_address_mask(&self) -> u64 {
        if !self.by_address {
            return 0;
        }
        self.entries
            .iter()
            .map(|entry| entry.offset / DESCRIPTOR_DWORDS)
            .filter(|&number| number < 64 && self.by_address(number))
            .fold(0, |mask, number| mask | 1 << number)
    }

    /// Whether its list gives descriptor `number` by address: its program
    /// reads constant buffers so, and every entry it declares there is a
    /// constant buffer, as the translator reads the same bindings.
    pub fn by_address(&self, number: u32) -> bool {
        if !self.by_address {
            return false;
        }
        let mut declared = self
            .entries
            .iter()
            .filter(|entry| entry.offset / DESCRIPTOR_DWORDS == number)
            .peekable();
        declared.peek().is_some() && declared.all(|entry| entry.kind == ResourceKind::Cbv)
    }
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
    /// The plan with each slot's constant buffers given by address in
    /// their lists where `by_address`, as its program was translated to
    /// read them.
    #[must_use]
    pub fn by_address(mut self, by_address: bool) -> Self {
        for slot in &mut self.slots {
            slot.by_address = by_address;
        }
        self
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
                        by_address: false,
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
}
