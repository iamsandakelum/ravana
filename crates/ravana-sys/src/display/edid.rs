//! What a display's EDID says of variable refresh, spec 15 3.8.1, read with
//! no maker's kit: the explicit blocks in its extensions first, AMD's
//! FreeSync block and the HDMI Forum's VRR block in a CTA-861 extension and
//! an Adaptive-Sync block in a DisplayID one; then an EDID 1.4 base block's
//! continuous frequency with its range limits; then the range limits alone,
//! which many fixed-rate monitors carry too. Which evidence counts depends
//! on the connector and on the maker of the card that draws: FreeSync over
//! HDMI is AMD's own protocol, while other makers' cards take variable
//! refresh over HDMI only as HDMI 2.1 VRR, and over DisplayPort or a
//! built-in panel as Adaptive-Sync. Pure: the bytes come from the registry
//! or a test.

/// Bytes of an EDID block.
const BLOCK: usize = 128;

/// The tag of a display descriptor giving the range limits.
const RANGE_LIMITS: u8 = 0xFD;

/// The tag of a display descriptor giving the display's name.
const NAME: u8 = 0xFC;

/// The tag of a display descriptor giving the display's serial number.
const SERIAL: u8 = 0xFF;

/// The serial numbers makers put in a base block's bytes 12 to 15 in place
/// of one: zero, and one in every byte.
const NO_NUMBERS: [u32; 2] = [0, 0x0101_0101];

/// The first byte of a base block's detailed timings, the display's
/// preferred mode's first among them.
const TIMINGS: usize = 54;

/// The bytes of a detailed timing or display descriptor.
const DESCRIPTOR: usize = 18;

/// The tag of a CTA-861 extension block.
const CTA: u8 = 0x02;

/// The tag of a DisplayID extension block.
const DISPLAY_ID: u8 = 0x70;

/// A CTA-861 data block's tag for a maker's own block.
const VENDOR_BLOCK: u8 = 3;

/// AMD's IEEE id, 00-00-1A, as a maker's block holds it, lowest byte first.
const AMD_ID: [u8; 3] = [0x1A, 0x00, 0x00];

/// The bit of AMD's block's feature byte that says FreeSync is supported.
const FREESYNC_SUPPORTED: u8 = 1;

/// The first version of AMD's block whose highest rate may take ten bits.
const AMD_WIDE: u8 = 3;

/// The HDMI Forum's IEEE id, C4-5D-D8, as a maker's block holds it.
const HDMI_FORUM_ID: [u8; 3] = [0xD8, 0x5D, 0xC4];

/// The DisplayID 2.x tag of an Adaptive-Sync block.
const ADAPTIVE_SYNC: u8 = 0x2B;

/// The first DisplayID version, 2.0, with Adaptive-Sync blocks.
const DISPLAY_ID_2: u8 = 0x20;

/// The PCI vendor id of AMD's cards.
pub const AMD: u32 = 0x1002;

/// The PCI vendor id of NVIDIA's cards.
pub const NVIDIA: u32 = 0x10DE;

/// What a display's variable refresh over HDMI needs when only AMD's
/// protocol carries it there.
const HDMI_ONLY_AMD: &str = "this display's variable refresh over HDMI works only with AMD cards: connect it by DisplayPort, or set a refresh that is a multiple of the frame rate";

/// What says a display waits for frames within a range, strongest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Evidence {
    /// AMD's block in a CTA-861 extension.
    FreeSync,
    /// The HDMI Forum's block in a CTA-861 extension, with a VRR range.
    HdmiVrr,
    /// An Adaptive-Sync block in a DisplayID extension.
    AdaptiveSync,
    /// An EDID 1.4 base block's continuous frequency, with its range limits.
    Continuous,
    /// Range limits alone: a guess, which the driver or a measure settles.
    RangeOnly,
}

impl Evidence {
    /// How it is called in lines and rows.
    pub const fn words(self) -> &'static str {
        match self {
            Self::FreeSync => "FreeSync",
            Self::HdmiVrr => "HDMI VRR",
            Self::AdaptiveSync => "Adaptive-Sync",
            Self::Continuous => "continuous",
            Self::RangeOnly => "range only",
        }
    }
}

/// A refresh range and what gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Found {
    /// What gives it.
    pub evidence: Evidence,
    /// The lowest and highest refresh rates, in hertz.
    pub range: (u32, u32),
}

/// What an EDID says of a display.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Edid {
    /// The display's name from its name descriptor; empty without one.
    pub name: String,
    /// The display's serial number as its serial descriptor writes it;
    /// empty without one.
    pub serial: String,
    /// The serial number its base block gives in bytes 12 to 15; none for
    /// the numbers makers write in place of one.
    pub number: Option<u32>,
    /// The mode its first detailed timing gives, the one the display
    /// prefers; none when a descriptor stands there instead.
    pub preferred: Option<Timing>,
    /// The lowest and highest vertical rates its range limits give, in
    /// hertz.
    pub limits: Option<(u32, u32)>,
    /// Whether it is an EDID 1.4 base block saying the display runs at any
    /// rate within its range limits.
    pub continuous: bool,
    /// The ranges its extensions' blocks give, in the order found.
    pub blocks: Vec<Found>,
}

impl Edid {
    /// Every range it gives, strongest evidence first: the blocks, FreeSync,
    /// then HDMI VRR, then Adaptive-Sync, then the range limits, as
    /// continuous frequency where the base block says so, else as a range
    /// alone.
    pub fn evidence(&self) -> Vec<Found> {
        let mut found = self.blocks.clone();
        found.sort_by_key(|found| found.evidence);
        if let Some(range) = self.limits {
            let evidence = if self.continuous {
                Evidence::Continuous
            } else {
                Evidence::RangeOnly
            };
            found.push(Found { evidence, range });
        }
        found
    }
}

/// A mode as an EDID's detailed timing gives it. A detailed timing's clock
/// stops at 655.35 MHz, so a display's fastest modes past it, 240 Hz at
/// 2560x1600 among them, are given elsewhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Timing {
    /// Its width in pixels.
    pub width: u32,
    /// Its height in lines.
    pub height: u32,
    /// Its refresh rate in hertz as a numerator and a denominator: its
    /// pixel clock over the pixels a frame takes with its blanking.
    pub refresh: (u32, u32),
}

impl Timing {
    /// Its refresh rate in hertz.
    pub fn hertz(&self) -> f64 {
        let (numerator, denominator) = self.refresh;
        f64::from(numerator) / f64::from(denominator.max(1))
    }
}

/// How a display is wired, as variable refresh cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Connector {
    /// DisplayPort, outside or carried in USB-C.
    DisplayPort,
    /// The PC's own panel.
    Panel,
    /// HDMI.
    Hdmi,
    /// Anything else: DVI, wireless, indirect displays, or not known.
    Other,
}

impl Connector {
    /// The connector of Windows' output technology `technology`
    /// (`DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY`): DisplayPort outside (10)
    /// or in a USB tunnel (18); the PC's own panel embedded by DisplayPort
    /// (11) or UDI (13), or internal; HDMI (5); else other, LVDS (6) among
    /// them, as a panel's variable refresh is embedded DisplayPort's.
    pub const fn of(technology: u32) -> Self {
        match technology {
            10 | 18 => Self::DisplayPort,
            11 | 13 | 0x8000_0000 => Self::Panel,
            5 => Self::Hdmi,
            _ => Self::Other,
        }
    }

    /// How it is called in lines and rows.
    pub const fn words(self) -> &'static str {
        match self {
            Self::DisplayPort => "DisplayPort",
            Self::Panel => "built-in panel",
            Self::Hdmi => "HDMI",
            Self::Other => "other",
        }
    }
}

/// What variable refresh a display has over its connector, drawn by a card
/// of one maker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Verdict {
    /// The strongest range that counts and its evidence; none when none
    /// counts, and frames then wait for every refresh at once.
    pub variable: Option<Found>,
    /// Whether AMD's block came over HDMI to a card of another maker.
    pub amd_over_hdmi: bool,
}

impl Verdict {
    /// The verdict for a display giving `found`, strongest first, over
    /// `connector`, drawn by a card of PCI vendor `vendor`, spec 15 3.8.1:
    /// over DisplayPort or the PC's own panel every evidence counts on every
    /// card; over HDMI the HDMI Forum's block on every card and AMD's block
    /// only on AMD's cards, the range limits on none; elsewhere nothing.
    pub fn of(found: &[Found], connector: Connector, vendor: u32) -> Self {
        let counts = |found: &&Found| match connector {
            Connector::DisplayPort | Connector::Panel => true,
            Connector::Hdmi => {
                found.evidence == Evidence::HdmiVrr
                    || (found.evidence == Evidence::FreeSync && vendor == AMD)
            }
            Connector::Other => false,
        };
        Self {
            variable: found.iter().find(counts).copied(),
            amd_over_hdmi: connector == Connector::Hdmi
                && vendor != AMD
                && found
                    .iter()
                    .any(|found| found.evidence == Evidence::FreeSync),
        }
    }

    /// The advice it calls for: where nothing counts and AMD's block came
    /// over HDMI to another maker's card, that only AMD's cards can use it.
    pub const fn words(&self) -> Option<&'static str> {
        if self.variable.is_none() && self.amd_over_hdmi {
            Some(HDMI_ONLY_AMD)
        } else {
            None
        }
    }
}

/// The EDID in `bytes`: its base block's name, serial numbers, preferred
/// mode, range limits and continuous frequency, and the variable refresh
/// blocks its CTA-861 and DisplayID extensions hold; none without a whole
/// base block.
pub fn parse(bytes: &[u8]) -> Option<Edid> {
    let base: &[u8; BLOCK] = bytes.get(..BLOCK)?.try_into().ok()?;
    let number = u32::from_le_bytes([base[12], base[13], base[14], base[15]]);
    let mut edid = Edid {
        continuous: base[18] == 1 && base[19] >= 4 && base[24] & 1 != 0,
        number: (!NO_NUMBERS.contains(&number)).then_some(number),
        preferred: timing(&base[TIMINGS..TIMINGS + DESCRIPTOR]),
        ..Edid::default()
    };
    for descriptor in base[TIMINGS..126].as_chunks::<DESCRIPTOR>().0 {
        read_descriptor(descriptor, &mut edid);
    }
    for index in 1..=usize::from(base[126]) {
        let Some(block) = bytes
            .get(index * BLOCK..(index + 1) * BLOCK)
            .and_then(|block| <&[u8; BLOCK]>::try_from(block).ok())
        else {
            break;
        };
        match block[0] {
            CTA => read_cta(block, &mut edid.blocks),
            DISPLAY_ID => read_display_id(block, &mut edid.blocks),
            _ => {}
        }
    }
    Some(edid)
}

/// Takes the name, the serial number or the range limits from the 18-byte
/// display descriptor `descriptor` into `edid`.
fn read_descriptor(descriptor: &[u8], edid: &mut Edid) {
    let [0, 0, 0, tag, flags, lowest, highest, ..] = *descriptor else {
        return;
    };
    match tag {
        NAME => edid.name = descriptor_text(descriptor),
        SERIAL => edid.serial = descriptor_text(descriptor),
        RANGE_LIMITS => {
            let lowest = u32::from(lowest) + if flags & 3 == 3 { 255 } else { 0 };
            let highest = u32::from(highest) + if flags & 2 == 2 { 255 } else { 0 };
            edid.limits = Some((lowest, highest));
        }
        _ => {}
    }
}

/// The mode the detailed timing `descriptor` gives: its pixel clock in
/// tens of kilohertz in its first two bytes, its width and horizontal
/// blanking in the next three, its height and vertical blanking in the
/// three after; none for a display descriptor, whose clock is zero, and
/// for an interlaced mode, which Ravana never offers.
fn timing(descriptor: &[u8]) -> Option<Timing> {
    let &[
        clock_low,
        clock_high,
        width,
        h_blank,
        h_high,
        height,
        v_blank,
        v_high,
        ..,
    ] = descriptor
    else {
        return None;
    };
    let clock = u32::from(u16::from_le_bytes([clock_low, clock_high])) * 10_000;
    let joined = |low: u8, high: u8| u32::from(low) | (u32::from(high & 0xF) << 8);
    let (width, height) = (joined(width, h_high >> 4), joined(height, v_high >> 4));
    let total = (width + joined(h_blank, h_high)) * (height + joined(v_blank, v_high));
    let interlaced = descriptor.get(17).is_some_and(|flags| flags & 0x80 != 0);
    (clock > 0 && width > 0 && height > 0 && !interlaced).then_some(Timing {
        width,
        height,
        refresh: (clock, total),
    })
}

/// The text of the display descriptor `descriptor`: its bytes from the
/// fifth to a line's end, trimmed.
fn descriptor_text(descriptor: &[u8]) -> String {
    let raw: String = descriptor
        .get(5..)
        .unwrap_or_default()
        .iter()
        .take_while(|&&byte| byte != b'\n')
        .map(|&byte| char::from(byte))
        .collect();
    raw.trim().to_owned()
}

/// Takes the variable refresh blocks of the CTA-861 extension `block` into
/// `found`: its data blocks run from byte 4 to the offset in byte 2, each
/// with a header of tag in bits 7:5 and length in bits 4:0.
fn read_cta(block: &[u8; BLOCK], found: &mut Vec<Found>) {
    let end = usize::from(block[2]).min(BLOCK - 1);
    let mut at = 4;
    while at < end {
        let header = block[at];
        let length = usize::from(header & 0x1F);
        let Some(payload) = block
            .get(at + 1..at + 1 + length)
            .filter(|_| at + length < end)
        else {
            break;
        };
        if header >> 5 == VENDOR_BLOCK {
            read_vendor(payload, found);
        }
        at += 1 + length;
    }
}

/// The highest rate in AMD's block `payload` of `version`, whose seventh
/// byte gives it in eight bits: from version 3, ten bits from its
/// fourteenth byte and the low two of its fifteenth, where they give one.
fn amd_highest(payload: &[u8], version: u8, highest: u8) -> u32 {
    match payload.get(13..15) {
        Some(&[low, high]) if version >= AMD_WIDE && (low != 0 || high & 3 != 0) => {
            (u32::from(high & 3) << 8) | u32::from(low)
        }
        _ => u32::from(highest),
    }
}

/// Takes the range of a maker's block `payload` into `found`: AMD's, after
/// the id its version and its feature byte, whose lowest bit must say
/// FreeSync is supported, then the lowest and highest rates in hertz, the
/// highest in ten bits from version 3; the HDMI Forum's, its lowest rate
/// in the low 6 bits of its ninth byte and its highest in that byte's top
/// 2 bits over the tenth.
fn read_vendor(payload: &[u8], found: &mut Vec<Found>) {
    let range = match payload {
        [a, b, c, version, features, lowest, highest, ..]
            if [*a, *b, *c] == AMD_ID && features & FREESYNC_SUPPORTED != 0 =>
        {
            Some((
                Evidence::FreeSync,
                u32::from(*lowest),
                amd_highest(payload, *version, *highest),
            ))
        }
        [a, b, c, _, _, _, _, _, packed, low, ..] if [*a, *b, *c] == HDMI_FORUM_ID => Some((
            Evidence::HdmiVrr,
            u32::from(packed & 0x3F),
            (u32::from(packed & 0xC0) << 2) | u32::from(*low),
        )),
        _ => None,
    };
    if let Some((evidence, lowest, highest)) = range
        && lowest > 0
        && highest > lowest
    {
        found.push(Found {
            evidence,
            range: (lowest, highest),
        });
    }
}

/// Takes the Adaptive-Sync ranges of the DisplayID extension `block` into
/// `found`: a section from byte 1, of version 2.0 or later, its data blocks
/// from byte 5 for the bytes its byte 2 counts, each with a tag, a revision
/// and a length before its payload.
fn read_display_id(block: &[u8; BLOCK], found: &mut Vec<Found>) {
    if block[1] < DISPLAY_ID_2 {
        return;
    }
    let end = (5 + usize::from(block[2])).min(BLOCK - 1);
    let mut at = 5;
    while at + 3 <= end {
        let (tag, revision, length) = (block[at], block[at + 1], usize::from(block[at + 2]));
        let Some(payload) = block
            .get(at + 3..at + 3 + length)
            .filter(|_| at + 3 + length <= end)
        else {
            break;
        };
        if tag == ADAPTIVE_SYNC {
            read_adaptive_sync(revision, payload, found);
        }
        at += 3 + length;
    }
}

/// Takes the ranges of an Adaptive-Sync block's `payload`, its descriptors
/// 6 bytes long and as many more as bits 6:4 of its `revision` say, into
/// `found`: the lowest rate in a descriptor's third byte, the highest one
/// more than its fourth over the low 2 bits of its fifth.
fn read_adaptive_sync(revision: u8, payload: &[u8], found: &mut Vec<Found>) {
    let size = 6 + usize::from((revision >> 4) & 7);
    for descriptor in payload.chunks_exact(size) {
        let [_, _, lowest, highest, high, ..] = *descriptor else {
            continue;
        };
        let lowest = u32::from(lowest);
        let highest = 1 + u32::from(highest) + u32::from(high & 3) * 256;
        if lowest > 0 && highest > lowest {
            found.push(Found {
                evidence: Evidence::AdaptiveSync,
                range: (lowest, highest),
            });
        }
    }
}

#[cfg(test)]
mod tests;
