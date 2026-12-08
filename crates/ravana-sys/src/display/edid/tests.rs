use super::{AMD, Connector, Edid, Evidence, Found, HDMI_ONLY_AMD, NVIDIA, Verdict, parse};

/// The PCI vendor id of Intel's graphics.
const INTEL: u32 = 0x8086;

/// A base EDID block of version 1.`revision` with `features` in byte 24, a
/// range-limits descriptor with `flags`, `lowest` and `highest`, the name
/// NE160, and `extensions` blocks after it.
fn base(
    revision: u8,
    features: u8,
    (flags, lowest, highest): (u8, u8, u8),
    extensions: u8,
) -> Vec<u8> {
    let mut block = vec![0_u8; 128];
    block[..8].copy_from_slice(&[0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0]);
    block[18] = 1;
    block[19] = revision;
    block[24] = features;
    block[72..90].copy_from_slice(&[
        0, 0, 0, 0xFD, flags, lowest, highest, 0xB1, 0xB1, 0x76, 1, 10, 32, 32, 32, 32, 32, 32,
    ]);
    block[90..108].copy_from_slice(&[
        0, 0, 0, 0xFC, 0, b'N', b'E', b'1', b'6', b'0', b'\n', 32, 32, 32, 32, 32, 32, 32,
    ]);
    block[126] = extensions;
    block
}

/// A CTA-861 extension block holding the data blocks `blocks`.
fn cta(blocks: &[Vec<u8>]) -> Vec<u8> {
    let mut block = vec![0_u8; 128];
    block[0] = 0x02;
    block[1] = 3;
    let mut at = 4;
    for data in blocks {
        block[at..at + data.len()].copy_from_slice(data);
        at += data.len();
    }
    block[2] = u8::try_from(at).unwrap();
    block
}

/// AMD's block giving `lowest` to `highest`.
fn amd(lowest: u8, highest: u8) -> Vec<u8> {
    vec![0x60 | 0x08, 0x1A, 0x00, 0x00, 2, 1, lowest, highest, 0]
}

/// AMD's block of version 3 giving `lowest` to `highest` in ten bits,
/// FreeSync supported when `supported`.
fn amd_wide(lowest: u8, highest: u16, supported: bool) -> Vec<u8> {
    let narrow = u8::try_from(highest.min(255)).unwrap();
    let mut block = vec![
        0x60 | 0x0F,
        0x1A,
        0x00,
        0x00,
        3,
        u8::from(supported),
        lowest,
        narrow,
    ];
    block.extend([0; 6]);
    block.push(u8::try_from(highest & 0xFF).unwrap());
    block.push(u8::try_from(highest >> 8).unwrap());
    block
}

/// The HDMI Forum's block giving `lowest` to `highest`.
fn hdmi_forum(lowest: u16, highest: u16) -> Vec<u8> {
    let packed = u8::try_from((lowest & 0x3F) | ((highest >> 8) << 6)).unwrap();
    let low = u8::try_from(highest & 0xFF).unwrap();
    vec![0x60 | 0x0A, 0xD8, 0x5D, 0xC4, 1, 120, 0, 0, 0, packed, low]
}

/// A DisplayID 2.0 extension block with an Adaptive-Sync block of one
/// descriptor giving `lowest` to `highest`.
fn display_id(lowest: u8, highest: u16) -> Vec<u8> {
    let mut block = vec![0_u8; 128];
    let less = highest - 1;
    let descriptor = [
        1,
        0,
        lowest,
        u8::try_from(less & 0xFF).unwrap(),
        u8::try_from(less >> 8).unwrap(),
        0,
    ];
    block[0] = 0x70;
    block[1] = 0x20;
    block[2] = 9;
    block[5..8].copy_from_slice(&[0x2B, 0, 6]);
    block[8..14].copy_from_slice(&descriptor);
    block
}

/// The evidence of the EDID made of `blocks`.
fn evidence(blocks: &[Vec<u8>]) -> Vec<Found> {
    parse(&blocks.concat()).unwrap().evidence()
}

/// A range with its evidence.
const fn found(evidence: Evidence, lowest: u32, highest: u32) -> Found {
    Found {
        evidence,
        range: (lowest, highest),
    }
}

/// Case 66: an EDID 1.4 base block with range limits 48 to 240 and
/// continuous frequency gives (48, 240) as continuous; without the bit, or
/// in an EDID 1.3 block where the bit means another thing, as a range
/// alone. The name comes out of its descriptor.
#[test]
fn base_blocks() {
    let limits = (0x0C, 48, 240);
    let edid = parse(&base(4, 1, limits, 0)).unwrap();
    assert_eq!(edid.name, "NE160");
    assert_eq!(edid.limits, Some((48, 240)));
    assert_eq!(edid.evidence(), [found(Evidence::Continuous, 48, 240)]);
    assert_eq!(
        evidence(&[base(4, 0, limits, 0)]),
        [found(Evidence::RangeOnly, 48, 240)]
    );
    assert_eq!(
        evidence(&[base(3, 1, limits, 0)]),
        [found(Evidence::RangeOnly, 48, 240)]
    );
    assert_eq!(parse(&[0; 100]), None);
    assert_eq!(parse(&[0; 128]), Some(Edid::default()));
}

/// Case 67: a CTA-861 extension with AMD's block giving 48 and 100 gives
/// (48, 100) as FreeSync; one with the HDMI Forum's block giving lowest 40
/// and highest 120 gives (40, 120) as HDMI VRR, and a highest past 255
/// takes its top bits from the block's ninth byte. Both come before the
/// base block's range, FreeSync first.
#[test]
fn cta_blocks() {
    let limits = (0x0C, 48, 100);
    assert_eq!(
        evidence(&[base(4, 1, limits, 1), cta(&[amd(48, 100)])]),
        [
            found(Evidence::FreeSync, 48, 100),
            found(Evidence::Continuous, 48, 100)
        ]
    );
    assert_eq!(
        evidence(&[base(4, 0, limits, 1), cta(&[hdmi_forum(40, 120)])]),
        [
            found(Evidence::HdmiVrr, 40, 120),
            found(Evidence::RangeOnly, 48, 100)
        ]
    );
    assert_eq!(
        evidence(&[base(4, 0, limits, 1), cta(&[hdmi_forum(48, 300)])])[0],
        found(Evidence::HdmiVrr, 48, 300)
    );
    let both = evidence(&[
        base(4, 0, limits, 1),
        cta(&[hdmi_forum(40, 120), amd(48, 100)]),
    ]);
    assert_eq!(both[0], found(Evidence::FreeSync, 48, 100));
    assert_eq!(both[1], found(Evidence::HdmiVrr, 40, 120));
    assert_eq!(
        evidence(&[base(4, 0, limits, 1), cta(&[amd(0, 0)])]),
        [found(Evidence::RangeOnly, 48, 100)]
    );
}

/// AMD's block counts only where its feature byte says FreeSync is
/// supported, and from version 3 its highest rate takes ten bits: 48 to
/// 300 Hz.
#[test]
fn amd_blocks_by_version() {
    let limits = (0x0C, 48, 100);
    assert_eq!(
        evidence(&[base(4, 0, limits, 1), cta(&[amd_wide(48, 300, true)])])[0],
        found(Evidence::FreeSync, 48, 300)
    );
    assert_eq!(
        evidence(&[base(4, 0, limits, 1), cta(&[amd_wide(48, 144, true)])])[0],
        found(Evidence::FreeSync, 48, 144)
    );
    assert_eq!(
        evidence(&[base(4, 0, limits, 1), cta(&[amd_wide(48, 300, false)])]),
        [found(Evidence::RangeOnly, 48, 100)]
    );
}

/// Case 68: a DisplayID 2.0 extension with an Adaptive-Sync block gives
/// its range as Adaptive-Sync, its highest one more than its fourth byte
/// over its fifth's low bits; a DisplayID 1.3 section is not read for it.
#[test]
fn display_id_blocks() {
    let limits = (0x0C, 48, 165);
    assert_eq!(
        evidence(&[base(4, 0, limits, 1), display_id(48, 165)]),
        [
            found(Evidence::AdaptiveSync, 48, 165),
            found(Evidence::RangeOnly, 48, 165)
        ]
    );
    assert_eq!(
        evidence(&[base(4, 0, limits, 1), display_id(48, 360)])[0],
        found(Evidence::AdaptiveSync, 48, 360)
    );
    let mut old = display_id(48, 165);
    old[1] = 0x13;
    assert_eq!(
        evidence(&[base(4, 0, limits, 1), old]),
        [found(Evidence::RangeOnly, 48, 165)]
    );
}

/// Case 69: ranges past 255 Hz: flags 2 add 255 to the highest rate, a
/// highest byte of 0x2D giving 300; flags 3 add it to both.
#[test]
fn ranges_past_255() {
    assert_eq!(
        parse(&base(4, 0, (2, 48, 0x2D), 0)).unwrap().limits,
        Some((48, 300))
    );
    assert_eq!(
        parse(&base(4, 0, (3, 1, 0x2D), 0)).unwrap().limits,
        Some((256, 300))
    );
}

/// Windows' output technologies come out as the connectors variable
/// refresh cares about: DisplayPort outside or in USB-C, the PC's own
/// panel however embedded, HDMI, and the rest.
#[test]
fn connectors() {
    assert_eq!(Connector::of(10), Connector::DisplayPort);
    assert_eq!(Connector::of(18), Connector::DisplayPort);
    for panel in [11, 13, 0x8000_0000] {
        assert_eq!(Connector::of(panel), Connector::Panel);
    }
    assert_eq!(Connector::of(5), Connector::Hdmi);
    for other in [0, 4, 6, 15, 16, 0xFFFF_FFFF] {
        assert_eq!(Connector::of(other), Connector::Other);
    }
}

/// Case 80 and the critique's cases: FreeSync over HDMI is AMD's own, so
/// AMD's block over HDMI is not variable refresh on an NVIDIA card or
/// Intel graphics, and says to connect by DisplayPort; over DisplayPort it
/// is, as AMD's block over HDMI is on an AMD card. The HDMI Forum's block
/// counts over HDMI on every card, and beside AMD's block it wins there on
/// NVIDIA's with no advice. Range limits, continuous or not, count over
/// DisplayPort and the built-in panel but never over HDMI; over anything
/// else nothing counts.
#[test]
fn verdicts() {
    let freesync = [
        found(Evidence::FreeSync, 48, 100),
        found(Evidence::Continuous, 48, 100),
    ];
    let over_hdmi = Verdict::of(&freesync, Connector::Hdmi, NVIDIA);
    assert_eq!(over_hdmi.variable, None);
    assert_eq!(over_hdmi.words(), Some(HDMI_ONLY_AMD));
    assert_eq!(
        Verdict::of(&freesync, Connector::Hdmi, INTEL).variable,
        None
    );
    assert_eq!(
        Verdict::of(&freesync, Connector::Hdmi, INTEL).words(),
        Some(HDMI_ONLY_AMD)
    );
    let on_amd = Verdict::of(&freesync, Connector::Hdmi, AMD);
    assert_eq!(on_amd.variable, Some(freesync[0]));
    assert_eq!(on_amd.words(), None);
    let over_dp = Verdict::of(&freesync, Connector::DisplayPort, NVIDIA);
    assert_eq!(over_dp.variable, Some(freesync[0]));
    assert_eq!(over_dp.words(), None);
    let forum = [found(Evidence::HdmiVrr, 40, 120)];
    assert_eq!(
        Verdict::of(&forum, Connector::Hdmi, NVIDIA).variable,
        Some(forum[0])
    );
    let both = [freesync[0], forum[0]];
    let winner = Verdict::of(&both, Connector::Hdmi, NVIDIA);
    assert_eq!(winner.variable, Some(forum[0]));
    assert_eq!(winner.words(), None);
    let panel = [found(Evidence::Continuous, 48, 240)];
    assert_eq!(Verdict::of(&panel, Connector::Hdmi, NVIDIA).variable, None);
    assert_eq!(Verdict::of(&panel, Connector::Hdmi, NVIDIA).words(), None);
    assert_eq!(
        Verdict::of(&panel, Connector::Panel, NVIDIA).variable,
        Some(panel[0])
    );
    let guess = [found(Evidence::RangeOnly, 56, 76)];
    assert_eq!(
        Verdict::of(&guess, Connector::DisplayPort, INTEL).variable,
        Some(guess[0])
    );
    assert_eq!(Verdict::of(&freesync, Connector::Other, AMD).variable, None);
    assert_eq!(Verdict::of(&[], Connector::Panel, NVIDIA).variable, None);
}

/// The evidence's and connectors' words.
#[test]
fn words() {
    let all = [
        Evidence::FreeSync,
        Evidence::HdmiVrr,
        Evidence::AdaptiveSync,
        Evidence::Continuous,
        Evidence::RangeOnly,
    ];
    let said: Vec<&str> = all.iter().map(|evidence| evidence.words()).collect();
    assert_eq!(
        said,
        [
            "FreeSync",
            "HDMI VRR",
            "Adaptive-Sync",
            "continuous",
            "range only"
        ]
    );
    assert_eq!(Connector::Hdmi.words(), "HDMI");
    assert_eq!(Connector::Panel.words(), "built-in panel");
}

/// A display's serial number reads from its base block's bytes 12 to 15
/// and from its serial descriptor, each on its own; 0 and 0x01010101,
/// which makers write in place of a number, read as none.
#[test]
fn serial_numbers_read_from_both_places() {
    let mut block = base(4, 1, (0x0C, 48, 240), 0);
    let read = parse(&block).unwrap();
    assert_eq!((read.number, read.serial.as_str()), (None, ""));
    block[12..16].copy_from_slice(&0x1234_ABCD_u32.to_le_bytes());
    assert_eq!(parse(&block).unwrap().number, Some(0x1234_ABCD));
    for none in [0_u32, 0x0101_0101] {
        block[12..16].copy_from_slice(&none.to_le_bytes());
        assert_eq!(parse(&block).unwrap().number, None);
    }
    let mut descriptor = [0_u8; 18];
    descriptor[3] = 0xFF;
    descriptor[5..13].copy_from_slice(b"SN12345\n");
    block[108..126].copy_from_slice(&descriptor);
    block[12..16].copy_from_slice(&7_u32.to_le_bytes());
    let read = parse(&block).unwrap();
    assert_eq!((read.number, read.serial.as_str()), (Some(7), "SN12345"));
    assert_eq!(read.name, "NE160");
}

/// A detailed timing of `clock` tens of kilohertz for `width` and `height`
/// pixels, each with its blanking.
fn timing(clock: u16, (width, h_blank): (u16, u16), (height, v_blank): (u16, u16)) -> [u8; 18] {
    let low = |value: u16| u8::try_from(value & 0xFF).unwrap();
    let high = |value: u16| u8::try_from(value >> 8).unwrap();
    let mut descriptor = [0_u8; 18];
    descriptor[..2].copy_from_slice(&clock.to_le_bytes());
    descriptor[2] = low(width);
    descriptor[3] = low(h_blank);
    descriptor[4] = (high(width) << 4) | high(h_blank);
    descriptor[5] = low(height);
    descriptor[6] = low(v_blank);
    descriptor[7] = (high(height) << 4) | high(v_blank);
    descriptor
}

/// The first detailed timing gives the preferred mode: 2560x1600 with 80
/// pixels and 100 lines of blanking at 538.56 MHz is 120 Hz, the fastest a
/// detailed timing's clock reaches at that size; an interlaced one, or a
/// descriptor in its place, gives none.
#[test]
fn the_preferred_timing_reads_its_mode() {
    let mut block = base(4, 1, (0x0C, 48, 240), 0);
    assert_eq!(parse(&block).unwrap().preferred, None);
    block[54..72].copy_from_slice(&timing(53_856, (2560, 80), (1600, 100)));
    let preferred = parse(&block).unwrap().preferred.unwrap();
    assert_eq!((preferred.width, preferred.height), (2560, 1600));
    assert!((preferred.hertz() - 120.0).abs() < 1e-9, "{preferred:?}");
    block[54..72].copy_from_slice(&timing(14_850, (1920, 280), (1080, 45)));
    assert!((parse(&block).unwrap().preferred.unwrap().hertz() - 60.0).abs() < 1e-9);
    block[71] = 0x80;
    assert_eq!(parse(&block).unwrap().preferred, None);
}
