//! The entries a table's list makes words for: a plan lists those its
//! program declares and those its code reads through the list at its own
//! root slot, sorted, each once, keyed apart from plans listing others and
//! from lists holding every word; with the switch a list makes the listed
//! entries below its bound alone, and without it, for a plan whose reads
//! are not known or for a table picking entries by a root constant, every
//! entry, keyed as before.

use ravana_programs::native::{Binding, ResourceKind, RootKind};

use super::{Listing, WORDS_READ_TESTED, key, makes};
use crate::draw::binder::Fresh;
use crate::draw::plan::{SlotPlan, TablePlan};

/// A binding of a shader resource at descriptor `number` of the table in
/// root slot `slot`.
fn binding(slot: u8, number: u32) -> Binding {
    Binding {
        kind: ResourceKind::Srv,
        root: RootKind::Table,
        table_offset: 8 * number,
        lower_bound: 0,
        stride: 32,
        descriptor_dwords: 8,
        user_data: 0,
        slot,
    }
}

/// The plans of root slots 1 and 2 of a program declaring descriptors 0,
/// 4 and 57 of slot 1 and 3 of slot 2, its code reading the list words
/// `reads` names.
fn plans(reads: Option<&[(u8, u32)]>) -> (SlotPlan, SlotPlan) {
    let bindings = [binding(1, 57), binding(1, 0), binding(2, 3), binding(1, 4)];
    let mut slots = TablePlan::of(&bindings, &[]).lists_read(reads).slots;
    let two = slots.swap_remove(1);
    (slots.swap_remove(0), two)
}

/// The table of `plan`'s descriptors, its program picking `picked`.
fn table<'a>(plan: &'a SlotPlan, picked: &'a [u32]) -> Fresh<'a> {
    Fresh {
        handle: 0,
        count: plan.highest / 8 + 1,
        plan,
        selected: picked,
        stores: false,
    }
}

/// The entries the list of `plan`'s table, its program picking `picked`,
/// makes words for below `below`, with the switch as `on` says.
fn made((plan, picked): (&SlotPlan, &[u32]), below: u32, on: bool) -> Vec<u32> {
    WORDS_READ_TESTED.set(Some(on));
    let made = Listing::of(&table(plan, picked), below).collect();
    WORDS_READ_TESTED.set(None);
    made
}

/// A plan lists the descriptors declared at its slot and those its code
/// reads there, one read between the declared ones and one declared read
/// too, sorted and each once, the other slot's reads left to it; one whose
/// reads are not known lists none. Each key is the one its list gives, and
/// plans listing other entries, or none, are keyed apart.
#[test]
fn plans_list_what_their_programs_declare_and_read() {
    let reads = [(1, 9), (2, 5), (1, 4), (1, 0)];
    let (one, two) = plans(Some(&reads));
    assert_eq!(one.listed.as_deref(), Some(&[0, 4, 9, 57][..]));
    assert_eq!(two.listed.as_deref(), Some(&[3, 5][..]));
    let (unknown, _) = plans(None);
    assert_eq!(unknown.listed, None);
    assert_eq!(unknown.listed_key, 0);
    let (declared, _) = plans(Some(&[]));
    assert_eq!(declared.listed.as_deref(), Some(&[0, 4, 57][..]));
    let keys = [&one, &two, &declared].map(|plan| plan.listed_key);
    assert!(keys.iter().all(|&key| key != 0));
    assert!(keys[0] != keys[1] && keys[0] != keys[2] && keys[1] != keys[2]);
}

/// With the switch a list makes the entries its plan lists below its
/// bound alone, its key folding the plan's in; without it, for a plan
/// whose reads are not known or for a table picking entries, every entry
/// below the bound, keyed as before; and an entry's word is made where the
/// list makes it.
#[test]
fn lists_make_the_listed_entries_below_their_bound() {
    let (one, _) = plans(Some(&[(1, 9)]));
    let (unknown, _) = plans(None);
    let alone = (&one, &[][..]);
    assert_eq!(made(alone, 58, true), [0, 4, 9, 57]);
    assert_eq!(made(alone, 57, true), [0, 4, 9]);
    assert_eq!(made(alone, 5, true), [0, 4]);
    assert_eq!(made(alone, 0, true), [] as [u32; 0]);
    assert_eq!(made(alone, 6, false), [0, 1, 2, 3, 4, 5]);
    assert_eq!(made((&one, &[2, 60]), 4, true), [0, 1, 2, 3]);
    assert_eq!(made((&unknown, &[]), 3, true), [0, 1, 2]);
    WORDS_READ_TESTED.set(Some(true));
    assert_eq!(key(&table(&one, &[])), one.listed_key);
    assert_eq!(key(&table(&one, &[2])), 0);
    assert_eq!(key(&table(&unknown, &[])), 0);
    assert!(makes(&one, 9) && makes(&one, 57) && !makes(&one, 8) && !makes(&one, 58));
    assert!(makes(&unknown, 8));
    WORDS_READ_TESTED.set(Some(false));
    assert_eq!(key(&table(&one, &[])), 0);
    assert!(makes(&one, 8));
    WORDS_READ_TESTED.set(None);
}
