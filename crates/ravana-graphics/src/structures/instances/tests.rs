//! The pass making host instances: it compiles; the sample's places are
//! read oldest first and only those not written over; and on the card an
//! instance naming a bottom level the table holds is given its card
//! address and its array entry the copy's place, its mask kept, one naming
//! none is given the stand-in where it named a bottom level, else no
//! structure, a mask of 0 and no copy, and is counted with its address in
//! the sample, one naming a bottom level whose slot holds another stamp
//! than the table's none too, counted as named before built, of the flags
//! only the host's four stay, and the array holds the count and each
//! instance's transform; with `RAVANA_RT_AT_CALL` on one naming none has
//! no structure and a mask of 0, never the stand-in, and no stamp is read;
//! the debug layer, when it is on, saying nothing.

use std::sync::{Arc, PoisonError};

use super::super::positions::NONE;
use super::super::stamps;
use super::{
    MASKED, Making, PLACES, SAMPLE, SOURCE, STOOD, Standing, fresh_places, masked, missed, record,
    sampled, stand_in, stood_in, table, tally_bytes, unbounded, unbuilt,
};
use crate::list::host::HostList;
use crate::memory::factory::{self, Kind, make};

/// The pass compiles, with the compiler's words where it does not.
#[test]
fn pass_compiles() {
    let made = ravana_d3d::compile_hlsl(SOURCE, "make_instances", "cs_5_1");
    assert!(made.is_ok(), "{:?}", made.err());
}

/// The pass reads a slot only within the buffer of stamps, bounding slots
/// by as many as the buffer holds.
#[test]
fn slots_are_read_within_the_stamps() {
    assert!(SOURCE.contains(&format!("SLOTS = {}u;", stamps::SLOTS)));
}

/// The count of instances naming none whose own mask was 0, and the count
/// of those given the stand-in beside it, lie where the pass adds them,
/// past the sample's places, within the tally.
#[test]
fn the_masked_count_lies_past_the_sample() {
    assert!(SOURCE.contains(&format!("PLACES = {PLACES}u;")));
    assert!(SOURCE.contains("MASKED_AT = 16u + 8u * PLACES;"));
    assert!(SOURCE.contains("STOOD_AT = MASKED_AT + 4u;"));
    assert_eq!(SAMPLE, 16);
    assert_eq!(MASKED, 16 + 8 * usize::try_from(PLACES).unwrap());
    assert_eq!(STOOD, MASKED + 4);
    assert!(u64::try_from(STOOD + 4).unwrap() <= tally_bytes());
}

/// The words the pass gives an instance that named a bottom level it finds
/// none for, on `host`: the stand-in's card address, or none where it
/// cannot be built.
fn stood_words(host: &crate::host::Host) -> [u32; 2] {
    let stood = stand_in(host);
    [stood & u64::from(u32::MAX), stood >> 32].map(|half| u32::try_from(half).unwrap())
}

/// The places written since a count of them are read oldest first, and of
/// more than the sample keeps only the last of them, the count wrapping as
/// the card's does.
#[test]
fn the_sample_reads_its_places_in_turn() {
    assert_eq!(fresh_places(0, 3).collect::<Vec<_>>(), [0, 1, 2]);
    assert_eq!(fresh_places(3, 3).count(), 0);
    let around: Vec<usize> = fresh_places(4090, 4100).collect();
    assert_eq!(around, [4090, 4091, 4092, 4093, 4094, 4095, 0, 1, 2, 3]);
    let over: Vec<usize> = fresh_places(0, 5000).collect();
    assert_eq!((over.len(), over[0], over[4095]), (4096, 904, 903));
    let wrapped: Vec<usize> = fresh_places(u32::MAX - 1, 1).collect();
    assert_eq!(wrapped, [4094, 4095, 0]);
}

/// The words of `bytes` bytes of the processor's view of `cpu`.
fn words(cpu: usize, bytes: usize) -> Vec<u32> {
    let pointer = std::ptr::with_exposed_provenance::<u32>(cpu);
    unsafe { std::slice::from_raw_parts(pointer, bytes / 4) }.to_vec()
}

/// The 64 bytes of each instance as the title writes it, of `named`'s
/// bottom-level address, flags and mask: the transform's words 1 to 12,
/// the instance's number 7.
fn titled(named: &[(u64, u8, u8)]) -> Vec<[u8; 64]> {
    named
        .iter()
        .map(|&(name, flags, mask)| {
            let mut instance = [0_u8; 64];
            for (at, word) in (0..48).step_by(4).zip(1_u32..) {
                instance[at..at + 4].copy_from_slice(&word.to_le_bytes());
            }
            instance[48] = 7;
            instance[51] = mask;
            instance[55] = flags;
            instance[56..].copy_from_slice(&name.to_le_bytes());
            instance
        })
        .collect()
}

/// On the card: of five instances, the one naming a bottom level with no
/// copy and the one naming a bottom level with a copy whose slot holds the
/// stamp the table expects, written by the stamps' pass before, take their
/// host structures; the two naming neither the stand-in, each counted with
/// its address sampled, the one whose own mask was 0 counted apart too;
/// the one naming a bottom level whose slot holds another stamp the
/// stand-in too, counted as named before built; the three counted as given
/// the stand-in; masks, flags and transforms as the module says.
#[test]
fn instances_are_made_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    assert!(super::ready(host));
    let (stamped, unstamped) = (stamps::take(host).unwrap(), stamps::take(host).unwrap());
    let (stamp, other) = (stamps::next(), stamps::next());
    let standing = Standing {
        names: vec![
            0x1000,
            0xAAAA_0000,
            0x2000,
            0xBBBB_0000,
            0x3000,
            0xCCCC_0000,
        ],
        offsets: vec![64, NONE, 128],
        expect: vec![
            stamped.place(),
            stamp,
            stamps::NO_SLOT,
            0,
            unstamped.place(),
            other,
        ],
        ..Standing::default()
    };
    let table = table(host, 3).unwrap();
    table.write(Arc::new(standing));
    let written = titled(&[
        (0x2000, 0x0F, 0xFF),
        (0x1234, 0xC5, 0xFF),
        (0x1000, 0x03, 0xFF),
        (0x3000, 0x01, 0xFF),
        (0x5678, 0x00, 0x00),
    ]);
    let source = factory::upload(host, 512).unwrap();
    super::super::write(&source, 0, written.as_flattened());
    let (made, array) = (
        make(host, Kind::Shared, 512).unwrap(),
        make(host, Kind::Shared, 512).unwrap(),
    );
    let (counted, turns) = missed();
    let (early, hidden, stood) = (unbuilt(), masked(), stood_in());
    let mut list = HostList::fresh(host).unwrap();
    let making = Making {
        source: source.gpu,
        count: 5,
        into: made.gpu,
        array: Some(array.gpu),
    };
    stamps::record(host, &mut list, &[(stamped.place(), stamp)]);
    let wait = [crate::list::barrier::every_access()];
    unsafe { list.list().ResourceBarrier(&wait) };
    record(host, list.list(), &table, &[making]);
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    assert_eq!(host.removed(), None);
    list.recycle();
    factory::give_back(source);
    factory::give_back(table.upload().clone());
    assert_eq!(stamps::read(stamped.place()), stamp);
    let instances = words(made.cpu, 320);
    let transform: Vec<u32> = (1..=12).collect();
    let none = stood_words(host);
    for (place, (name, mask, flags)) in [
        ([0xBBBB_0000_u32, 0], 0xFF_u32, 0x0F_u32),
        (none, 0, 0x05),
        ([0xAAAA_0000, 0], 0xFF, 0x03),
        (none, 0, 0x01),
        (none, 0, 0x00),
    ]
    .into_iter()
    .enumerate()
    {
        let instance = &instances[16 * place..16 * place + 16];
        assert_eq!(instance[..12], transform);
        assert_eq!(instance[12], mask << 24 | 7, "instance {place}");
        assert_eq!(instance[13] >> 24, flags, "instance {place}");
        assert_eq!(instance[14..], name, "instance {place}");
    }
    let entries = words(array.cpu, 264);
    assert_eq!(entries[0], 5);
    for (place, copy) in [NONE, NONE, 64, NONE, NONE].into_iter().enumerate() {
        let entry = &entries[1 + 13 * place..14 + 13 * place];
        assert_eq!((entry[0], &entry[1..]), (copy, transform.as_slice()));
    }
    let (now, turned) = missed();
    assert_eq!(now.wrapping_sub(counted), 2);
    let mut named_none = sampled(turns, turned);
    named_none.sort_unstable();
    assert_eq!(named_none, [0x1234, 0x5678]);
    assert_eq!(masked().wrapping_sub(hidden), 1);
    assert_eq!(unbuilt().wrapping_sub(early), 1);
    let given = if none == [0, 0] { 0 } else { 3 };
    assert_eq!(stood_in().wrapping_sub(stood), given);
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// On the card: of two instances naming the same bottom level, the one
/// whose transform holds an infinity names the stand-in, its mask 0 and
/// its transform zeros in the instance and in the array, and is counted as
/// unbounded, not as naming none; the other takes its host structure.
#[test]
fn instances_with_unbounded_transforms_name_none_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    assert!(super::ready(host));
    let standing = Standing {
        names: vec![0x1000, 0xAAAA_0000],
        offsets: vec![64],
        expect: vec![stamps::NO_SLOT, 0],
        ..Standing::default()
    };
    let table = table(host, 1).unwrap();
    table.write(Arc::new(standing));
    let mut written = [[0_u8; 64]; 2];
    for instance in &mut written {
        for (at, word) in (0..48).step_by(4).zip(1_u32..) {
            instance[at..at + 4].copy_from_slice(&word.to_le_bytes());
        }
        instance[48..52].copy_from_slice(&0xFF00_0007_u32.to_le_bytes());
        instance[56..].copy_from_slice(&0x1000_u64.to_le_bytes());
    }
    written[1][12..16].copy_from_slice(&f32::INFINITY.to_bits().to_le_bytes());
    let source = factory::upload(host, 256).unwrap();
    super::super::write(&source, 0, written.as_flattened());
    let (made, array) = (
        make(host, Kind::Shared, 256).unwrap(),
        make(host, Kind::Shared, 256).unwrap(),
    );
    let ((counted, _), wild) = (missed(), unbounded());
    let mut list = HostList::fresh(host).unwrap();
    let making = Making {
        source: source.gpu,
        count: 2,
        into: made.gpu,
        array: Some(array.gpu),
    };
    record(host, list.list(), &table, &[making]);
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    assert_eq!(host.removed(), None);
    list.recycle();
    factory::give_back(source);
    factory::give_back(table.upload().clone());
    let transform: Vec<u32> = (1..=12).collect();
    let instances = words(made.cpu, 128);
    assert_eq!(instances[..12], transform);
    assert_eq!(instances[12..16], [0xFF00_0007, 0, 0xAAAA_0000, 0]);
    assert_eq!(instances[16..28], [0; 12]);
    assert_eq!(
        (instances[28], instances[30..32].to_vec()),
        (7, stood_words(host).to_vec())
    );
    let entries = words(array.cpu, 108);
    assert_eq!(
        (entries[0], entries[1], &entries[2..14]),
        (2, 64, transform.as_slice())
    );
    assert_eq!(
        (entries[14], &entries[15..27]),
        (NONE, [0_u32; 12].as_slice())
    );
    assert_eq!(missed().0.wrapping_sub(counted), 0);
    assert_eq!(unbounded().wrapping_sub(wild), 1);
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// What the pass made of the five instances of
/// [`instances_are_made_on_the_card`] on `host`, with `RAVANA_RT_AT_CALL`
/// as `at_call` says: the instances' words, the array's words, how many
/// more the pass counted as naming none, of them with a mask of 0 already,
/// as named before built and as given the stand-in, and the addresses of
/// those naming none in the sample, sorted.
fn made_of_five(
    host: &crate::host::Host,
    at_call: bool,
) -> (Vec<u32>, Vec<u32>, [u32; 4], Vec<u64>) {
    let (stamped, unstamped) = (stamps::take(host).unwrap(), stamps::take(host).unwrap());
    let (stamp, other) = (stamps::next(), stamps::next());
    let standing = Standing {
        names: vec![
            0x1000,
            0xAAAA_0000,
            0x2000,
            0xBBBB_0000,
            0x3000,
            0xCCCC_0000,
        ],
        offsets: vec![64, NONE, 128],
        expect: vec![
            stamped.place(),
            stamp,
            stamps::NO_SLOT,
            0,
            unstamped.place(),
            other,
        ],
        ..Standing::default()
    };
    let table = table(host, 3).unwrap();
    table.write(Arc::new(standing));
    let written = titled(&[
        (0x2000, 0x0F, 0xFF),
        (0x1234, 0xC5, 0xFF),
        (0x1000, 0x03, 0xFF),
        (0x3000, 0x01, 0xFF),
        (0x5678, 0x00, 0x00),
    ]);
    let source = factory::upload(host, 512).unwrap();
    super::super::write(&source, 0, written.as_flattened());
    let (made, array) = (
        make(host, Kind::Shared, 512).unwrap(),
        make(host, Kind::Shared, 512).unwrap(),
    );
    let (counted, turns) = missed();
    let before = [masked(), unbuilt(), stood_in()];
    super::super::AT_CALL_TESTED.set(at_call);
    let mut list = HostList::fresh(host).unwrap();
    let making = Making {
        source: source.gpu,
        count: 5,
        into: made.gpu,
        array: Some(array.gpu),
    };
    stamps::record(host, &mut list, &[(stamped.place(), stamp)]);
    let wait = [crate::list::barrier::every_access()];
    unsafe { list.list().ResourceBarrier(&wait) };
    record(host, list.list(), &table, &[making]);
    super::super::AT_CALL_TESTED.set(false);
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    assert_eq!(host.removed(), None);
    list.recycle();
    factory::give_back(source);
    factory::give_back(table.upload().clone());
    let (now, turned) = missed();
    let mut named_none = sampled(turns, turned);
    named_none.sort_unstable();
    let counts = [
        now.wrapping_sub(counted),
        masked().wrapping_sub(before[0]),
        unbuilt().wrapping_sub(before[1]),
        stood_in().wrapping_sub(before[2]),
    ];
    (
        words(made.cpu, 320),
        words(array.cpu, 264),
        counts,
        named_none,
    )
}

/// On the card, with `RAVANA_RT_AT_CALL` on: of the five instances of
/// [`instances_are_made_on_the_card`], the two naming no bottom level the
/// table holds name no structure, their mask 0 and no stand-in, counted
/// with their addresses in the sample, the one whose own mask was 0
/// counted apart too; the one naming a bottom level whose slot holds
/// another stamp than the table's takes its structure and its copy, no
/// stamp being read; nothing is counted as named before built or as given
/// the stand-in. With the switch at 0 the same pass gives the three naming
/// none the stand-in where it can be built, and counts the one of the
/// other stamp as named before built.
#[test]
fn instances_naming_none_are_masked_at_call_on_the_card() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    assert!(super::ready(host));
    let transform: Vec<u32> = (1..=12).collect();
    let (instances, entries, counts, named_none) = made_of_five(host, true);
    for (place, (name, mask, flags)) in [
        ([0xBBBB_0000_u32, 0], 0xFF_u32, 0x0F_u32),
        ([0, 0], 0, 0x05),
        ([0xAAAA_0000, 0], 0xFF, 0x03),
        ([0xCCCC_0000, 0], 0xFF, 0x01),
        ([0, 0], 0, 0x00),
    ]
    .into_iter()
    .enumerate()
    {
        let instance = &instances[16 * place..16 * place + 16];
        assert_eq!(instance[..12], transform);
        assert_eq!(instance[12], mask << 24 | 7, "instance {place}");
        assert_eq!(instance[13] >> 24, flags, "instance {place}");
        assert_eq!(instance[14..], name, "instance {place}");
    }
    assert_eq!(entries[0], 5);
    for (place, copy) in [NONE, NONE, 64, 128, NONE].into_iter().enumerate() {
        let entry = &entries[1 + 13 * place..14 + 13 * place];
        assert_eq!((entry[0], &entry[1..]), (copy, transform.as_slice()));
    }
    assert_eq!(counts, [2, 1, 0, 0]);
    assert_eq!(named_none, [0x1234, 0x5678]);
    let (old, _, old_counts, _) = made_of_five(host, false);
    let none = stood_words(host);
    for place in [1, 3, 4] {
        let instance = &old[16 * place..16 * place + 16];
        assert_eq!(
            (instance[12] >> 24, &instance[14..]),
            (0, &none[..]),
            "instance {place}"
        );
    }
    let given = if none == [0, 0] { 0 } else { 3 };
    assert_eq!(old_counts, [2, 1, 1, given]);
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}
