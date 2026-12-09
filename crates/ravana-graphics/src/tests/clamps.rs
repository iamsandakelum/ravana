//! Spec 06 3.10.2 on the card: when a list's pass of clamps closes. The
//! executions of one record join the open pass until something may write
//! what they read: a copy or clear of the title's, a dispatch or a draw
//! whose program stores. The title's barriers and the state it sets write
//! nothing, so they leave the pass open.

use crate::draw::batch::PLACE_BYTES;
use crate::draw::clamped::Closed;
use crate::draw::indirect::DRAW;
use crate::list::host::HostList;
use crate::memory::factory::{self, Kind};

/// Executions join one pass, each new record a place further on, while
/// the title's copies and clears stay as counted; a copy counted, then a
/// storing draw, each make the next execution open a pass whose places
/// start again; the state the title sets moves no count, so executions
/// around it join.
#[test]
fn passes_close_on_writes_alone() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let arguments = factory::make(host, Kind::Upload, 4096).unwrap();
    let mut list = HostList::fresh(host).unwrap();
    let recording = list.list().clone();
    let place = |list: &mut HostList, offset: u64| {
        let writes = list.title_writes();
        let (_, at) = list
            .indirect
            .batched(
                host,
                &recording,
                &mut list.scratch,
                (arguments.gpu, offset, DRAW, writes),
                &mut || {},
            )
            .unwrap();
        at
    };
    assert_eq!(place(&mut list, 0), 0);
    assert_eq!(place(&mut list, 16), u64::from(PLACE_BYTES));
    list.title_call();
    assert_eq!(place(&mut list, 32), 2 * u64::from(PLACE_BYTES));
    assert_eq!(place(&mut list, 16), u64::from(PLACE_BYTES));
    list.title_call();
    list.title_write();
    assert_eq!(place(&mut list, 48), 0);
    assert_eq!(place(&mut list, 0), u64::from(PLACE_BYTES));
    list.indirect.close_batch(Closed::Store);
    assert_eq!(place(&mut list, 16), 0);
    list.close().unwrap();
    host.run_now(&[list.command_list()]).unwrap();
}
