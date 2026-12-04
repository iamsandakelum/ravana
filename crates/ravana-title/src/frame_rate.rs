//! Where the known build reads its own frame rate: three reads that give
//! the title its frame time, frame interval, limiter and shortest
//! simulation step. Each is recorded as an RVA, a length and the BLAKE3
//! hash of the build's bytes there; the bytes themselves are not kept.

/// What a site reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SiteKind {
    /// A load of the frame-rate setting from the title's settings.
    SettingLoad,
    /// The read of the shortest simulation step's rate.
    SimulationRate,
}

/// One site of a build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateSite {
    /// Its RVA.
    pub rva: u32,
    /// What it reads.
    pub kind: SiteKind,
    /// How many bytes its hash covers.
    pub length: usize,
    /// The BLAKE3 hash of its stock bytes, in lowercase hex.
    pub hash: &'static str,
}

/// The known build's three sites.
pub const SITES: [RateSite; 3] = [
    RateSite {
        rva: 0x1e0_fc62,
        kind: SiteKind::SettingLoad,
        length: 56,
        hash: "cd1788fdbef9991dd4f69d96f68c438bd9b739b149e532c4839db140f95ad6e7",
    },
    RateSite {
        rva: 0x224_359a,
        kind: SiteKind::SettingLoad,
        length: 58,
        hash: "dbf806417dd47b8d671825844b93516843e04d5c43cc3bc157cd473d9b905e50",
    },
    RateSite {
        rva: 0x224_1fdb,
        kind: SiteKind::SimulationRate,
        length: 25,
        hash: "8f23569c5501b2bf3c68aab953ce563647a47e6d2c872e4273b51a9d7f2365f1",
    },
];

#[cfg(test)]
mod tests {
    use super::SITES;

    /// Every site's hash is 64 lowercase hex digits, and the sites are
    /// apart.
    #[test]
    fn sites_are_well_formed() {
        for site in SITES {
            assert_eq!(site.hash.len(), 64);
            assert!(
                site.hash
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            );
        }
        for (index, site) in SITES.iter().enumerate() {
            for other in &SITES[index + 1..] {
                let (first, second) = if site.rva < other.rva {
                    (site, other)
                } else {
                    (other, site)
                };
                assert!(u64::from(first.rva) + first.length as u64 <= u64::from(second.rva));
            }
        }
    }
}
