//! The typed views of one unsigned 32-bit channel the lowering takes as
//! such, by program: the cascade shadows' tile classifier and its two
//! classification passes keep each tile's packed flag word in a view
//! formatted `R32_UINT` at dword 480 of the table in user data 4, and, with
//! their switch on, the raster classification's count of each class's
//! tiles and the tiled renderer that marks the tiles it drew read the same
//! view. Through a handle of four floats such a word passes as a float,
//! whose bits a NaN's payload or a subnormal need not keep; through a
//! handle of one unsigned integer it passes bit for bit.

/// By short key, the user-data dword holding the table's start and the
/// table's dword the view lies at.
const WORD_VIEWS: [(u64, (u8, u32)); 3] = [
    (0x9991_E29F_EAA2_6E3E, (4, 480)),
    (0x6735_3810_417F_6C19, (4, 480)),
    (0x4E9B_58CC_637D_9272, (4, 480)),
];

/// By short key, the programs reading the same view taken so while their
/// switch is on: the raster classification's count of each class's tiles,
/// 64 threads a tile at a time, and the tiled cascade renderer whose lanes
/// mark the tiles they drew.
const MORE_WORD_VIEWS: [(u64, (u8, u32)); 2] = [
    (0xEAE3_498E_6553_AFA8, (4, 480)),
    (0x191E_CAED_66EE_A3B1, (4, 480)),
];

/// The place of the one-word typed view of the program of short key
/// `key`, those of [`MORE_WORD_VIEWS`] where `more`: the user-data dword
/// holding its table's start and its dword in that table; none for
/// another program.
pub(crate) fn word_view(key: u64, more: bool) -> Option<(u8, u32)> {
    let more: &[(u64, (u8, u32))] = if more { &MORE_WORD_VIEWS } else { &[] };
    WORD_VIEWS
        .iter()
        .chain(more)
        .find(|&&(found, _)| found == key)
        .map(|&(_, place)| place)
}
