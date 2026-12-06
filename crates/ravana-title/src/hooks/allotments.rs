//! Where the game hands a streamed buffer's address to the card in ways
//! its buffer object's card address does not cover: thirteen loads of the
//! buffer's processor memory, its field at 0x18, as the address a root
//! view setter is given, and the making of an unordered-access buffer over
//! another buffer's bytes, the compute graph's constants. With streamed
//! buffers read from allotments the loads read the card address, its field
//! at 0x38, which is the processor memory's own for every other buffer they
//! meet, and the buffer made over another's bytes shares its allotment.

use super::Function;

/// An instruction rewritten in place: its offset from the image's base,
/// the bytes it holds and the bytes written over them, as long.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rewrite {
    /// Its offset from the image's base.
    pub offset: usize,
    /// The bytes it holds in the known build.
    pub old: &'static [u8],
    /// The bytes written in their place.
    pub new: &'static [u8],
}

/// The game's code a streamed buffer's allotment needs changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AllotmentSites {
    /// In a buffer: the address the card reads, eight bytes, or for a
    /// constant buffer the view record made of it.
    pub card_address_at: usize,
    /// The loads of a buffer's field at 0x18 given to a root view setter,
    /// each made to load its field at 0x38.
    pub loads: &'static [Rewrite],
    /// `alias(slot, key, source) -> byte`: an unordered-access buffer made
    /// over the bytes of the buffer object `source`.
    pub alias: Function,
}

/// `mov rdx, [rax+18h]`, made `mov rdx, [rax+38h]`.
const RAX: Rewrite = Rewrite {
    offset: 0,
    old: &[0x48, 0x8B, 0x50, 0x18],
    new: &[0x48, 0x8B, 0x50, 0x38],
};

/// `rax`'s load at `offset`.
const fn rax_at(offset: usize) -> Rewrite {
    Rewrite { offset, ..RAX }
}

/// Build 1.0.2.1's.
pub(super) const ALLOTMENT_SITES_1_0_2_1: AllotmentSites = AllotmentSites {
    card_address_at: 0x38,
    loads: &[
        rax_at(0x3_3EF9),
        Rewrite {
            offset: 0x3_433E,
            old: &[0x49, 0x8B, 0x51, 0x18],
            new: &[0x49, 0x8B, 0x51, 0x38],
        },
        rax_at(0x9D_3995),
        rax_at(0xEF_5F6F),
        Rewrite {
            offset: 0x142_01C5,
            old: &[0x48, 0x8B, 0x56, 0x18],
            new: &[0x48, 0x8B, 0x56, 0x38],
        },
        Rewrite {
            offset: 0x39D_B069,
            old: &[0x49, 0x8B, 0x57, 0x18],
            new: &[0x49, 0x8B, 0x57, 0x38],
        },
        Rewrite {
            offset: 0x39D_B2F6,
            old: &[0x48, 0x8B, 0x57, 0x18],
            new: &[0x48, 0x8B, 0x57, 0x38],
        },
        rax_at(0x3A0_0EFC),
        Rewrite {
            offset: 0x43C_5937,
            old: &[0x49, 0x8B, 0x54, 0x24, 0x18],
            new: &[0x49, 0x8B, 0x54, 0x24, 0x38],
        },
        Rewrite {
            offset: 0x4B9_5C27,
            old: &[0x48, 0x8B, 0x57, 0x18],
            new: &[0x48, 0x8B, 0x57, 0x38],
        },
        rax_at(0x4E9_6CBB),
        rax_at(0x4F8_01C6),
        rax_at(0x325_A33B),
    ],
    alias: Function {
        offset: 0x6E_B570,
        start: &[0x41, 0x56, 0x56, 0x57, 0x53],
        moved: &[],
    },
};

impl AllotmentSites {
    /// The offset of the first site that does not hold what the known
    /// build holds there, the alias's start or a load's old bytes, in the
    /// image at `base`; none when all do.
    pub fn verify(&self, base: usize, holds: impl Fn(usize, &[u8]) -> bool) -> Option<usize> {
        if !holds(base + self.alias.offset, self.alias.start) {
            return Some(self.alias.offset);
        }
        self.loads
            .iter()
            .find(|load| !holds(base + load.offset, load.old))
            .map(|load| load.offset)
    }
}

#[cfg(test)]
mod tests {
    use super::ALLOTMENT_SITES_1_0_2_1;

    /// The end of the known build's code, from the image's base.
    const CODE_END: usize = 0x5F4_1000;

    /// Every site lies in the code: each load's new bytes as long as its
    /// old, the same instruction with its displacement 0x18 made 0x38, and
    /// the alias a function whose start a jump fits in; the card address
    /// lies where a load's new displacement reads.
    #[test]
    fn sites_lie_in_the_code_and_change_one_displacement() {
        let sites = ALLOTMENT_SITES_1_0_2_1;
        assert_eq!(sites.loads.len(), 13);
        for load in sites.loads {
            assert!(load.offset < CODE_END);
            assert_eq!(load.old.len(), load.new.len());
            let last = load.old.len() - 1;
            assert_eq!(load.old[..last], load.new[..last]);
            assert_eq!((load.old[last], load.new[last]), (0x18, 0x38));
            assert_eq!(usize::from(load.new[last]), sites.card_address_at);
        }
        assert!(sites.alias.offset < CODE_END);
        assert!((5..=19).contains(&sites.alias.start.len()));
    }
}
