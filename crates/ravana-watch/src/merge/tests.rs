use super::{Landings, land};
use crate::quiet::{BLOCK, block_of};
use crate::tests::{Changed, Shown, Watched, reported, serial};

/// A small, repeatable source of noise.
struct Noise(u64);

impl Noise {
    /// A number below `bound`.
    fn below(&mut self, bound: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % u64::try_from(bound).unwrap()).unwrap()
    }

    /// `len` bytes from a small alphabet, so equal bytes are common.
    fn bytes(&mut self, len: usize) -> Vec<u8> {
        (0..len)
            .map(|_| u8::try_from(self.below(3)).unwrap())
            .collect()
    }
}

/// The game's memory at `address`, `len` bytes.
fn memory(address: usize, len: usize) -> Vec<u8> {
    let mut out = vec![0; len];
    assert!(ravana_sys::safe::read(address, &mut out));
    out
}

/// Lands random pieces at `base` (one block) and checks them against the
/// model: the game's byte where the card kept the held byte, the card's
/// byte where it changed it; the held bytes become the card's.
fn lands_like_the_model(base: usize, own_view: bool) {
    let mut noise = Noise(0x1234_5678_9ABC_DEF1);
    let mut landings = Landings::default();
    for round in 0..200 {
        let start = noise.below(BLOCK - 64);
        let len = (noise.below(BLOCK - start) + 1).min(9_000);
        let title = noise.bytes(len);
        assert!(ravana_sys::safe::write(base + start, &title));
        let now = noise.bytes(len);
        let mut held = noise.bytes(len);
        let want: Vec<u8> = title
            .iter()
            .zip(now.iter().zip(&held))
            .map(|(&game, (&card, &kept))| if card == kept { game } else { card })
            .collect();
        let split = noise.below(len);
        let parts = [(0, split), (split, len)];
        let landed = land(
            base + start,
            &now,
            &mut held,
            &parts,
            true,
            7,
            50,
            &mut landings,
        );
        assert_eq!(landed.own_view, own_view, "round {round}");
        assert_eq!(landed.missing, 0);
        assert_eq!(memory(base + start, len), want, "round {round}");
        assert_eq!(held, now);
        landings.flush(50);
    }
}

/// Pieces land as the model says through Ravana's own view of a guarded
/// section, which stays read-only and reports the landed block once after
/// the job's notes; a block one copy alone landed in names that copy.
#[test]
fn lands_through_own_views() {
    let _serial = serial();
    let _settings = Changed::plain(true);
    let shown = Shown::new(1, 1);
    let (start, end) = shown.range(0);
    reported(start, end).unwrap();
    reported(start, end).unwrap();
    lands_like_the_model(start, true);
    reported(start, end).unwrap();
    reported(start, end).unwrap();
    let mut landings = Landings::default();
    let now = [9_u8; 64];
    let mut held = [0_u8; 64];
    land(
        start + 128,
        &now,
        &mut held,
        &[(0, 64)],
        true,
        7,
        51,
        &mut landings,
    );
    assert!(!ravana_sys::vm::writable(start, 1));
    assert_eq!(memory(start + 128, 64), vec![9; 64]);
    let noted = landings.flush(51);
    assert_eq!(noted.blocks.len(), 1);
    assert_eq!(noted.blocks[0].0, block_of(start));
    assert_eq!(noted.blocks[0].2, Some(7));
    let mut found = Vec::new();
    crate::ask::query(start, end, true, &mut found).unwrap();
    assert_eq!(found, vec![(block_of(start), noted.stamp)]);
    assert!(crate::guards::landed_lately(start + 128, 64, 51, 1));
}

/// Pieces land as the model says at the game's address where there is no
/// own view: write-watched memory.
#[test]
fn lands_at_the_games_address() {
    let _serial = serial();
    let _settings = Changed::plain(true);
    let memory = Watched::new(1);
    lands_like_the_model(memory.base, false);
}
