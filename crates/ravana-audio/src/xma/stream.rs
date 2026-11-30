//! XMA2 streams: 2 KiB packets, each opening with a 32-bit header (frames
//! that start in it, bits that finish the previous frame, metadata, packets
//! of other streams to skip before this stream's next one), carrying frames
//! of 512 samples per channel. A frame starts with its length in bits and
//! ends with a bit saying whether another frame starts after it in the same
//! packet; a frame that runs past its packet goes on after the header of the
//! stream's next packet. A frame is followed in its packet only where both
//! its last bit and the header's count say so, and one that ran past its
//! packet by the header's count of bits that finish it: the edges of the
//! game's streams hold data that is no frame, which either alone would read
//! on into.

/// Bytes of a packet.
pub(crate) const PACKET_BYTES: usize = 2048;

/// Bits of a packet.
const PACKET_BITS: usize = PACKET_BYTES * 8;

/// Bits of a packet's header.
const HEADER_BITS: usize = 32;

/// Bits of a frame's length field.
pub(crate) const LENGTH_BITS: usize = 15;

/// A packet's header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Header {
    /// Frames that start in the packet.
    pub(crate) frames: u32,
    /// Bits after the header that finish the previous packet's frame.
    pub(crate) first_frame_bit: u32,
    /// Packets of other streams before this stream's next packet.
    pub(crate) skip: u32,
}

/// The header of packet `index` of `input`.
pub(crate) fn header(input: &[u8], index: usize) -> Option<Header> {
    let start = index.checked_mul(PACKET_BYTES)?;
    let bytes: [u8; 4] = input.get(start..start + 4)?.try_into().ok()?;
    let word = u32::from_be_bytes(bytes);
    Some(Header {
        frames: word >> 26,
        first_frame_bit: (word >> 11) & 0x7FFF,
        skip: word & 0xFF,
    })
}

/// Where the first frame starting in packet `index` or a later packet of
/// the stream begins, in bits from the input's start.
pub(crate) fn first_frame(input: &[u8], mut index: usize) -> Option<usize> {
    loop {
        let packet = header(input, index)?;
        if packet.frames > 0 {
            return Some(index * PACKET_BITS + HEADER_BITS + packet.first_frame_bit as usize);
        }
        index = index + 1 + packet.skip as usize;
    }
}

/// A frame read from a stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Frame {
    /// Where it starts, in bits from the input's start.
    pub(crate) start: usize,
    /// Its bits from its length field on, from the top bit of the first
    /// byte.
    pub(crate) data: Vec<u8>,
    /// Its length in bits.
    pub(crate) bits: usize,
    /// Where the next frame starts, when the input holds one.
    pub(crate) next: Option<usize>,
}

/// A position in a stream that steps over packet headers and other
/// streams' packets.
#[derive(Debug)]
struct Cursor<'a> {
    /// The stream's packets.
    input: &'a [u8],
    /// The next bit, from the input's start.
    position: usize,
}

impl Cursor<'_> {
    /// The next bit, stepping into the stream's next packet at a packet's
    /// end; `None` past the input.
    fn bit(&mut self) -> Option<u8> {
        let byte = self.input.get(self.position / 8)?;
        let value = (byte >> (7 - self.position % 8)) & 1;
        self.position += 1;
        if self.position.is_multiple_of(PACKET_BITS) {
            let packet = self.position / PACKET_BITS - 1;
            let skip = header(self.input, packet).map_or(0, |found| found.skip as usize);
            self.position = (packet + 1 + skip) * PACKET_BITS + HEADER_BITS;
        }
        Some(value)
    }

    /// The next `count` bits as a number, most significant first.
    fn bits(&mut self, count: usize) -> Option<u32> {
        (0..count).try_fold(0_u32, |value, _| Some(value << 1 | u32::from(self.bit()?)))
    }
}

/// A frame's bits gathered out of its packets, most significant first.
#[derive(Debug)]
struct Gathered {
    /// Whole bytes so far.
    data: Vec<u8>,
    /// Bits not yet in a whole byte, in the low bits.
    pending: u64,
    /// How many bits `pending` holds, fewer than 8 between copies.
    held: u32,
    /// Bits gathered so far.
    bits: usize,
}

impl Gathered {
    /// Room for a frame of `bits` bits.
    fn with_bits(bits: usize) -> Self {
        Self {
            data: Vec::with_capacity(bits.div_ceil(8)),
            pending: 0,
            held: 0,
            bits: 0,
        }
    }

    /// Appends the `count` bits of `input` from bit `at`, 32 at a time;
    /// `None` when the input ends before them.
    fn copy(&mut self, input: &[u8], at: usize, count: usize) -> Option<()> {
        if at + count > input.len() * 8 {
            return None;
        }
        let mut done = 0;
        while done < count {
            let take = (count - done).min(32);
            let width = u32::try_from(take).unwrap_or(32);
            self.pending = (self.pending << width) | u64::from(bits_at(input, at + done, take));
            self.held += width;
            while self.held >= 8 {
                self.held -= 8;
                self.data.push((self.pending >> self.held).to_le_bytes()[0]);
            }
            done += take;
        }
        self.bits += count;
        Some(())
    }

    /// The bytes, the last padded with zero bits.
    fn finish(mut self) -> Vec<u8> {
        if self.held > 0 {
            self.data
                .push((self.pending << (8 - self.held)).to_le_bytes()[0]);
        }
        self.data
    }
}

/// The `count` bits of `input` from bit `at`, at most 32; zeros past its
/// end.
fn bits_at(input: &[u8], at: usize, count: usize) -> u32 {
    let rest = input.get(at / 8..).unwrap_or_default();
    let mut window = [0_u8; 8];
    let available = rest.len().min(8);
    window[..available].copy_from_slice(&rest[..available]);
    u32::try_from((u64::from_be_bytes(window) << (at % 8)) >> (64 - count)).unwrap_or(0)
}

/// The frame starting at bit `at` of `input`, the stream's packets.
pub(crate) fn read_frame(input: &[u8], at: usize) -> Option<Frame> {
    if at % PACKET_BITS < HEADER_BITS {
        return None;
    }
    let start_packet = at / PACKET_BITS;
    let mut cursor = Cursor {
        input,
        position: at,
    };
    let length = cursor.bits(LENGTH_BITS)? as usize;
    if length <= LENGTH_BITS {
        return None;
    }
    let mut gathered = Gathered::with_bits(length);
    let mut position = at;
    let mut last_packet = start_packet;
    while gathered.bits < length {
        let count = (PACKET_BITS - position % PACKET_BITS).min(length - gathered.bits);
        gathered.copy(input, position, count)?;
        last_packet = position / PACKET_BITS;
        position += count;
        if position.is_multiple_of(PACKET_BITS) {
            let skip =
                header(input, position / PACKET_BITS - 1).map_or(0, |found| found.skip as usize);
            position = (position / PACKET_BITS + skip) * PACKET_BITS + HEADER_BITS;
        }
    }
    let data = gathered.finish();
    let last = data
        .get((length - 1) / 8)
        .map_or(0, |byte| (byte >> (7 - (length - 1) % 8)) & 1);
    let end = position;
    let next = if last_packet != start_packet {
        header(input, last_packet)
            .filter(|found| found.frames > 0)
            .map_or_else(
                || next_packet_first_frame(input, last_packet),
                |found| {
                    Some(last_packet * PACKET_BITS + HEADER_BITS + found.first_frame_bit as usize)
                },
            )
    } else if last == 1
        && end / PACKET_BITS == start_packet
        && !last_to_start(input, start_packet, at)
    {
        Some(end)
    } else {
        next_packet_first_frame(input, start_packet)
    };
    Some(Frame {
        start: at,
        data,
        bits: length,
        next: next.filter(|&position| position / 8 < input.len()),
    })
}

/// Whether the frame at bit `at` is the last of those packet `index`'s
/// header counts as starting in it, found by walking its frames from the
/// first; a walk that does not land on `at` counts as the last.
fn last_to_start(input: &[u8], index: usize, at: usize) -> bool {
    let Some(packet) = header(input, index) else {
        return true;
    };
    let mut frame = index * PACKET_BITS + HEADER_BITS + packet.first_frame_bit as usize;
    let mut started = 1;
    while frame < at {
        match length_at(input, frame) {
            Some(length) if length > LENGTH_BITS => frame += length,
            _ => return true,
        }
        started += 1;
    }
    frame != at || started >= packet.frames
}

/// The length field of a frame at bit `at` that lies inside one packet.
fn length_at(input: &[u8], at: usize) -> Option<usize> {
    let &[high, middle, low] = input.get(at / 8..at / 8 + 3)? else {
        return None;
    };
    let window = (u32::from(high) << 16) | (u32::from(middle) << 8) | u32::from(low);
    Some(((window >> (9 - at % 8)) & 0x7FFF) as usize)
}

/// The first frame of the stream's packets after packet `index`.
fn next_packet_first_frame(input: &[u8], index: usize) -> Option<usize> {
    let skip = header(input, index)?.skip as usize;
    first_frame(input, index + 1 + skip)
}

#[cfg(test)]
mod tests {
    use super::{PACKET_BYTES, first_frame, header, read_frame};

    /// Writes `value` as `count` bits at bit `at` of `bytes`.
    fn put(bytes: &mut [u8], at: usize, count: usize, value: u32) {
        for index in 0..count {
            let bit = (value >> (count - 1 - index)) & 1;
            let position = at + index;
            bytes[position / 8] |= u8::try_from(bit).unwrap() << (7 - position % 8);
        }
    }

    /// Two packets: three frames, the second running into the second
    /// packet, the third starting after it.
    fn stream() -> Vec<u8> {
        let mut bytes = vec![0_u8; 2 * PACKET_BYTES];
        put(&mut bytes, 0, 32, 2 << 26);
        put(&mut bytes, 32, 15, 100);
        put(&mut bytes, 32 + 99, 1, 1);
        put(&mut bytes, 132, 15, 16_300);
        put(&mut bytes, 16_384, 32, 1 << 26 | 48 << 11);
        put(&mut bytes, 16_384 + 32 + 47, 1, 0);
        put(&mut bytes, 16_384 + 80, 15, 200);
        bytes
    }

    /// Packet headers read as their fields.
    #[test]
    fn headers() {
        let bytes = stream();
        assert_eq!(header(&bytes, 0).map(|found| found.frames), Some(2));
        assert_eq!(
            header(&bytes, 1).map(|found| found.first_frame_bit),
            Some(48)
        );
        assert_eq!(first_frame(&bytes, 1), Some(16_384 + 80));
    }

    /// Frames are found one after another across the packet boundary.
    #[test]
    fn frames() {
        let bytes = stream();
        let first = read_frame(&bytes, 32).unwrap();
        assert_eq!((first.bits, first.next), (100, Some(132)));
        let second = read_frame(&bytes, 132).unwrap();
        assert_eq!(second.bits, 16_300);
        assert_eq!(second.next, Some(16_384 + 80));
        let third = read_frame(&bytes, 16_384 + 80).unwrap();
        assert_eq!(third.bits, 200);
        assert_eq!(third.next, None);
        assert_eq!(read_frame(&bytes, 8), None);
    }

    /// A frame is followed in its packet only where its last bit and the
    /// header's count both say so, else in the next packet; a frame that
    /// ran on into the next packet is followed where that header says.
    #[test]
    fn frames_follow_where_bit_and_header_agree() {
        let mut bytes = vec![0_u8; 3 * PACKET_BYTES];
        put(&mut bytes, 0, 32, 1 << 26 | 1 << 8);
        put(&mut bytes, 32, 15, 100);
        put(&mut bytes, 32 + 99, 1, 1);
        put(&mut bytes, 132, 15, 30_000);
        put(&mut bytes, 16_384, 32, 1 << 26 | 1 << 8);
        put(&mut bytes, 16_416, 15, 16_400);
        put(&mut bytes, 32_768, 32, 1 << 26 | 50 << 11 | 1 << 8);
        assert_eq!(read_frame(&bytes, 32).unwrap().next, Some(16_416));
        assert_eq!(
            read_frame(&bytes, 16_416).unwrap().next,
            Some(32_768 + 32 + 50)
        );
        let mut quiet = vec![0_u8; 2 * PACKET_BYTES];
        put(&mut quiet, 0, 32, 2 << 26 | 1 << 8);
        put(&mut quiet, 32, 15, 100);
        put(&mut quiet, 16_384, 32, 1 << 26 | 1 << 8);
        put(&mut quiet, 16_416, 15, 200);
        assert_eq!(read_frame(&quiet, 32).unwrap().next, Some(16_416));
    }
}
