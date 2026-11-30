//! Interface movies: the uncompressed tag streams the game's interface
//! runtime plays. Only what prompts need is read: the class table, the
//! sprites and what they place, and the shapes; shapes are written as solid
//! fills of straight and curved edges, and a movie is written back with
//! shapes replaced and every other tag kept byte for byte.

use std::collections::HashMap;
use std::ops::Range;

/// The end of a tag stream.
const END: u16 = 0;

/// The end of a frame.
const SHOW_FRAME: u16 = 1;

/// Places a character, in the first form.
const PLACE_OBJECT: u16 = 4;

/// Removes a character, in the first form.
const REMOVE_OBJECT: u16 = 5;

/// A button, in the first form.
const DEFINE_BUTTON: u16 = 7;

/// Places or changes a character.
const PLACE_OBJECT_2: u16 = 26;

/// Removes the character at a depth.
const REMOVE_OBJECT_2: u16 = 28;

/// A shape, in the first form.
const DEFINE_SHAPE: u16 = 2;

/// A shape, in the second form.
const DEFINE_SHAPE_2: u16 = 22;

/// A shape with colours that carry alpha.
const DEFINE_SHAPE_3: u16 = 32;

/// A shape with line styles of the fourth form.
const DEFINE_SHAPE_4: u16 = 83;

/// Every shape tag.
const SHAPES: [u16; 4] = [DEFINE_SHAPE, DEFINE_SHAPE_2, DEFINE_SHAPE_3, DEFINE_SHAPE_4];

/// A button, in the second form.
const DEFINE_BUTTON_2: u16 = 34;

/// A sprite: a timeline of its own.
const DEFINE_SPRITE: u16 = 39;

/// Places or changes a character, with filters and blending.
const PLACE_OBJECT_3: u16 = 70;

/// Names the classes characters are exported as.
const SYMBOL_CLASS: u16 = 76;

/// The length field of a tag header that says a 32-bit length follows.
const LONG: u16 = 0x3F;

/// A placement flag: it changes the character already at its depth.
const MOVES: u8 = 0x01;

/// A placement flag: it names a character.
const HAS_CHARACTER: u8 = 0x02;

/// A placement flag: it masks the depths below it.
const CLIPS: u8 = 0x40;

/// A style-change record's flag: it moves the pen.
const MOVE_TO: u32 = 0x01;

/// A style-change record's flag: it sets fill style 0.
const SETS_FILL_0: u32 = 0x02;

/// Bytes of a movie's header before its frame rectangle.
pub const HEADER_BYTES: usize = 8;

/// The widest signed field a rectangle holds.
const WIDEST_FIELD: u32 = 31;

/// The widest signed field an edge record holds.
const WIDEST_EDGE: u32 = 17;

/// The most fill styles one shape array counts in a byte.
const MOST_SHORT_FILLS: usize = 0xFE;

/// A point in twips, x right and y down.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Point {
    /// Right.
    pub x: i32,
    /// Down.
    pub y: i32,
}

/// One edge of a contour, from where the last one ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Segment {
    /// A straight edge to the point.
    Line(Point),
    /// A quadratic curve through its control point to its end.
    Quad(Point, Point),
}

impl Segment {
    /// Where it ends.
    #[must_use]
    pub const fn end(self) -> Point {
        match self {
            Self::Line(to) | Self::Quad(_, to) => to,
        }
    }
}

/// A closed outline: a start and the edges back to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contour {
    /// Where it starts and ends.
    pub start: Point,
    /// Its edges in order.
    pub segments: Vec<Segment>,
}

impl Contour {
    /// Every point it names, control points included.
    pub fn points(&self) -> impl Iterator<Item = Point> + '_ {
        std::iter::once(self.start).chain(self.segments.iter().flat_map(|segment| match *segment {
            Segment::Line(to) => [to, to],
            Segment::Quad(control, to) => [control, to],
        }))
    }

    /// Whether its last edge ends where it starts.
    #[must_use]
    pub fn closed(&self) -> bool {
        self.segments
            .last()
            .is_none_or(|last| last.end() == self.start)
    }
}

/// One colour of a shape and the contours it fills; contours of one
/// colour must not overlap, and a hole runs the other way to the contour
/// it cuts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fill {
    /// Red, green, blue and alpha.
    pub rgba: [u8; 4],
    /// The outlines it fills.
    pub contours: Vec<Contour>,
}

/// A written `DefineShape3` body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShapeBody {
    /// The shape's character id.
    pub id: u16,
    /// The body, id first.
    pub bytes: Vec<u8>,
}

/// What a placement does at its depth.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// Places the character.
    Place(u16),
    /// Places the character as a mask over deeper ones.
    Mask(u16),
    /// Replaces what is there with the character.
    Replace(u16),
    /// Moves or recolours what is there.
    Modify,
    /// Removes what is there.
    Remove,
    /// A placement this module does not read.
    Unread,
}

/// One placement of a timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    /// The frame it happens in, from 0.
    pub frame: u16,
    /// The depth it acts at.
    pub depth: u16,
    /// What it does.
    pub change: Change,
}

/// A sprite and its timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sprite {
    /// Its character id.
    pub id: u16,
    /// Its placements, frame by frame.
    pub placements: Vec<Placement>,
}

/// Why bytes were not read or written as a movie.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum GfxError {
    /// The header is not an uncompressed movie of this length.
    #[error("not an uncompressed movie of its own length")]
    NotAMovie,
    /// A tag or a field runs past its end.
    #[error("a tag or field runs past its end")]
    Truncated,
    /// A replacement names no shape, or one defined more than once.
    #[error("a replacement names no shape defined once")]
    UnknownShape,
    /// A shape's contours are open, or a coordinate does not fit.
    #[error("a shape cannot be written")]
    Unwritable,
}

/// One tag of a stream: its code, where its header starts, and its body.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Tag {
    /// Its code.
    code: u16,
    /// Where its header starts.
    start: usize,
    /// Its body.
    body: Range<usize>,
}

/// The little-endian `u16` at `at`.
fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

/// The little-endian `u32` at `at`.
fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

/// The tags in `range` of `bytes`, up to and including the end tag.
fn tags(bytes: &[u8], range: Range<usize>) -> Result<Vec<Tag>, GfxError> {
    let mut found = Vec::new();
    let mut at = range.start;
    while at < range.end {
        let head = u16_at(bytes, at).ok_or(GfxError::Truncated)?;
        let code = head >> 6;
        let (body, length) = if head & LONG == LONG {
            let length = u32_at(bytes, at + 2).ok_or(GfxError::Truncated)?;
            (
                at + 6,
                usize::try_from(length).map_err(|_| GfxError::Truncated)?,
            )
        } else {
            (at + 2, usize::from(head & LONG))
        };
        let end = body
            .checked_add(length)
            .filter(|&end| end <= range.end)
            .ok_or(GfxError::Truncated)?;
        found.push(Tag {
            code,
            start: at,
            body: body..end,
        });
        if code == END {
            break;
        }
        at = end;
    }
    Ok(found)
}

/// The placements among `tags` of `bytes`, frame by frame.
fn placements(bytes: &[u8], tags: &[Tag]) -> Result<Vec<Placement>, GfxError> {
    let mut found = Vec::new();
    let mut frame = 0u16;
    for tag in tags {
        let body = bytes.get(tag.body.clone()).ok_or(GfxError::Truncated)?;
        let read = |at| u16_at(body, at).ok_or(GfxError::Truncated);
        let (depth, change) = match tag.code {
            SHOW_FRAME => {
                frame = frame.saturating_add(1);
                continue;
            }
            PLACE_OBJECT => (read(2)?, Change::Place(read(0)?)),
            PLACE_OBJECT_2 => {
                let flags = *body.first().ok_or(GfxError::Truncated)?;
                let change = match (flags & MOVES != 0, flags & HAS_CHARACTER != 0) {
                    (false, true) if flags & CLIPS != 0 => Change::Mask(read(3)?),
                    (false, true) => Change::Place(read(3)?),
                    (true, true) => Change::Replace(read(3)?),
                    (_, false) => Change::Modify,
                };
                (read(1)?, change)
            }
            PLACE_OBJECT_3 => (read(2)?, Change::Unread),
            REMOVE_OBJECT => (read(2)?, Change::Remove),
            REMOVE_OBJECT_2 => (read(0)?, Change::Remove),
            _ => continue,
        };
        found.push(Placement {
            frame,
            depth,
            change,
        });
    }
    Ok(found)
}

/// Whether `header` starts an uncompressed movie `length` bytes long.
#[must_use]
pub fn names_movie(header: [u8; HEADER_BYTES], length: usize) -> bool {
    let [a, b, c, _, size @ ..] = header;
    matches!([a, b, c], [b'G', b'F', b'X'] | [b'F', b'W', b'S'])
        && usize::try_from(u32::from_le_bytes(size)).is_ok_and(|size| size == length)
}

/// An uncompressed movie with its top-level tags listed.
#[derive(Debug)]
pub struct Movie<'a> {
    /// All of it.
    bytes: &'a [u8],
    /// Where the first tag starts.
    first: usize,
    /// Its top-level tags.
    tags: Vec<Tag>,
}

impl<'a> Movie<'a> {
    /// Lists the tags of `bytes`.
    ///
    /// # Errors
    ///
    /// Returns why when they are not an uncompressed movie of their own
    /// length, or a tag runs past the end.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, GfxError> {
        let header = bytes.first_chunk().ok_or(GfxError::NotAMovie)?;
        if !names_movie(*header, bytes.len()) {
            return Err(GfxError::NotAMovie);
        }
        let field = usize::from(bytes.get(HEADER_BYTES).ok_or(GfxError::Truncated)? >> 3);
        let first = HEADER_BYTES + (5 + 4 * field).div_ceil(8) + 4;
        let tags = tags(bytes, first..bytes.len())?;
        Ok(Self { bytes, first, tags })
    }

    /// The bodies of the top-level tags with `code`.
    fn bodies(&self, code: u16) -> impl Iterator<Item = &'a [u8]> + '_ {
        let bytes = self.bytes;
        self.tags
            .iter()
            .filter(move |tag| tag.code == code)
            .filter_map(move |tag| bytes.get(tag.body.clone()))
    }

    /// How many shape tags, of any form, define each shape id.
    #[must_use]
    pub fn shape_counts(&self) -> HashMap<u16, usize> {
        let mut counts = HashMap::new();
        let shapes = self.tags.iter().filter(|tag| SHAPES.contains(&tag.code));
        for id in shapes.filter_map(|tag| u16_at(self.bytes.get(tag.body.clone())?, 0)) {
            *counts.entry(id).or_insert(0) += 1;
        }
        counts
    }

    /// Whether it defines buttons, whose records place characters this
    /// module does not read.
    #[must_use]
    pub fn has_buttons(&self) -> bool {
        self.tags
            .iter()
            .any(|tag| matches!(tag.code, DEFINE_BUTTON | DEFINE_BUTTON_2))
    }

    /// The placements of its own timeline.
    ///
    /// # Errors
    ///
    /// Returns why when a placement is too short for its fields.
    pub fn timeline(&self) -> Result<Vec<Placement>, GfxError> {
        placements(self.bytes, &self.tags)
    }

    /// Its sprites.
    ///
    /// # Errors
    ///
    /// Returns why when a sprite's tags run past its body or a placement is
    /// too short for its fields.
    pub fn sprites(&self) -> Result<Vec<Sprite>, GfxError> {
        self.bodies(DEFINE_SPRITE)
            .map(|body| {
                let own = tags(body, 4..body.len())?;
                Ok(Sprite {
                    id: u16_at(body, 0).ok_or(GfxError::Truncated)?,
                    placements: placements(body, &own)?,
                })
            })
            .collect()
    }

    /// The class each exported character is named, without its NUL.
    ///
    /// # Errors
    ///
    /// Returns why when a class table is cut short.
    pub fn classes(&self) -> Result<Vec<(u16, &'a [u8])>, GfxError> {
        let mut found = Vec::new();
        for body in self.bodies(SYMBOL_CLASS) {
            let count = u16_at(body, 0).ok_or(GfxError::Truncated)?;
            let mut rest = body.get(2..).ok_or(GfxError::Truncated)?;
            for _ in 0..count {
                let id = u16_at(rest, 0).ok_or(GfxError::Truncated)?;
                let named = rest.get(2..).ok_or(GfxError::Truncated)?;
                let end = named
                    .iter()
                    .position(|&byte| byte == 0)
                    .ok_or(GfxError::Truncated)?;
                found.push((id, named.get(..end).ok_or(GfxError::Truncated)?));
                rest = named.get(end + 1..).ok_or(GfxError::Truncated)?;
            }
        }
        Ok(found)
    }

    /// A copy in which each body replaces the shape it names, of whatever
    /// form, as a `DefineShape3`, and every other tag is as it was, with
    /// the header's length its own.
    ///
    /// # Errors
    ///
    /// Returns why when a body names no shape defined exactly once, or two
    /// bodies name one shape.
    pub fn with_shapes(&self, bodies: &[ShapeBody]) -> Result<Vec<u8>, GfxError> {
        let counts = self.shape_counts();
        let mut by_id = HashMap::with_capacity(bodies.len());
        for body in bodies {
            if counts.get(&body.id) != Some(&1) || by_id.insert(body.id, body).is_some() {
                return Err(GfxError::UnknownShape);
            }
        }
        let mut out = Vec::with_capacity(self.bytes.len() + bodies.len() * 256);
        out.extend_from_slice(self.bytes.get(..self.first).ok_or(GfxError::Truncated)?);
        for tag in &self.tags {
            let body = self
                .bytes
                .get(tag.body.clone())
                .ok_or(GfxError::Truncated)?;
            let replaced = SHAPES
                .contains(&tag.code)
                .then(|| u16_at(body, 0).and_then(|id| by_id.get(&id)))
                .flatten();
            match replaced {
                Some(shape) => {
                    let length =
                        u32::try_from(shape.bytes.len()).map_err(|_| GfxError::Unwritable)?;
                    out.extend(((DEFINE_SHAPE_3 << 6) | LONG).to_le_bytes());
                    out.extend(length.to_le_bytes());
                    out.extend_from_slice(&shape.bytes);
                }
                None => out.extend_from_slice(
                    self.bytes
                        .get(tag.start..tag.body.end)
                        .ok_or(GfxError::Truncated)?,
                ),
            }
        }
        let length = u32::try_from(out.len()).map_err(|_| GfxError::Unwritable)?;
        out.get_mut(4..8)
            .ok_or(GfxError::Truncated)?
            .copy_from_slice(&length.to_le_bytes());
        Ok(out)
    }
}

/// Bits written most significant first.
#[derive(Debug, Default)]
struct Bits {
    /// What is written so far.
    bytes: Vec<u8>,
    /// Bits still free in the last byte.
    free: u32,
}

impl Bits {
    /// Writes the low `count` bits of `value`.
    fn put(&mut self, value: u32, count: u32) {
        for bit in (0..count).rev() {
            if self.free == 0 {
                self.bytes.push(0);
                self.free = 8;
            }
            self.free -= 1;
            if let Some(last) = self.bytes.last_mut() {
                *last |= u8::from((value >> bit) & 1 == 1) << self.free;
            }
        }
    }

    /// Writes `value` in `count` bits, two's complement.
    fn signed(&mut self, value: i32, count: u32) {
        self.put(value.cast_unsigned(), count);
    }

    /// Ends the byte in progress, so the next write starts a new one.
    fn align(&mut self) {
        self.free = 0;
    }
}

/// The bits a signed field needs to hold every value.
fn signed_bits(values: &[i32]) -> u32 {
    values
        .iter()
        .map(|&value| 33 - (value ^ (value >> 31)).leading_zeros())
        .max()
        .unwrap_or(1)
}

/// The bits an unsigned field needs to hold `value`.
fn unsigned_bits(value: usize) -> u32 {
    value.bit_width()
}

/// The difference from `from` to `to`.
fn delta(from: Point, to: Point) -> Option<[i32; 2]> {
    Some([to.x.checked_sub(from.x)?, to.y.checked_sub(from.y)?])
}

/// Writes one edge record from `at`.
fn edge(bits: &mut Bits, at: Point, segment: Segment) -> Result<(), GfxError> {
    let (straight, deltas) = match segment {
        Segment::Line(to) => {
            let [x, y] = delta(at, to).ok_or(GfxError::Unwritable)?;
            if x == 0 && y == 0 {
                return Ok(());
            }
            (true, vec![x, y])
        }
        Segment::Quad(control, to) => {
            let [cx, cy] = delta(at, control).ok_or(GfxError::Unwritable)?;
            let [x, y] = delta(control, to).ok_or(GfxError::Unwritable)?;
            (false, vec![cx, cy, x, y])
        }
    };
    let count = signed_bits(&deltas).max(2);
    if count > WIDEST_EDGE {
        return Err(GfxError::Unwritable);
    }
    bits.put(if straight { 0b11 } else { 0b10 }, 2);
    bits.put(count - 2, 4);
    if straight {
        bits.put(1, 1);
    }
    for value in deltas {
        bits.signed(value, count);
    }
    Ok(())
}

/// A `DefineShape3` body for `id` that fills each of `fills` in its solid
/// colour, every edge carrying its colour as fill style 0 and none as fill
/// style 1, with no lines. No fills give an empty shape.
///
/// # Errors
///
/// Returns why when a contour is open, there are more fills than a byte
/// counts, or a coordinate does not fit its field.
pub fn shape(id: u16, fills: &[Fill]) -> Result<ShapeBody, GfxError> {
    let contours = || fills.iter().flat_map(|fill| &fill.contours);
    if fills.len() > MOST_SHORT_FILLS || !contours().all(Contour::closed) {
        return Err(GfxError::Unwritable);
    }
    let points = || contours().flat_map(Contour::points);
    let bounds = [
        points().map(|p| p.x).min().unwrap_or(0),
        points().map(|p| p.x).max().unwrap_or(0),
        points().map(|p| p.y).min().unwrap_or(0),
        points().map(|p| p.y).max().unwrap_or(0),
    ];
    let mut bits = Bits {
        bytes: id.to_le_bytes().to_vec(),
        free: 0,
    };
    let field = signed_bits(&bounds);
    if field > WIDEST_FIELD {
        return Err(GfxError::Unwritable);
    }
    bits.put(field, 5);
    for value in bounds {
        bits.signed(value, field);
    }
    bits.align();
    let count = u8::try_from(fills.len()).map_err(|_| GfxError::Unwritable)?;
    bits.bytes.push(count);
    for fill in fills {
        bits.bytes.push(0);
        bits.bytes.extend(fill.rgba);
    }
    let fill_bits = unsigned_bits(fills.len());
    bits.bytes.push(0);
    bits.bytes
        .push(u8::try_from(fill_bits << 4).map_err(|_| GfxError::Unwritable)?);
    for (index, fill) in (1u32..).zip(fills) {
        for (number, contour) in fill.contours.iter().enumerate() {
            let flags = if number == 0 {
                SETS_FILL_0 | MOVE_TO
            } else {
                MOVE_TO
            };
            bits.put(0, 1);
            bits.put(flags, 5);
            let field = signed_bits(&[contour.start.x, contour.start.y]);
            bits.put(field, 5);
            bits.signed(contour.start.x, field);
            bits.signed(contour.start.y, field);
            if number == 0 {
                bits.put(index, fill_bits);
            }
            let mut at = contour.start;
            for &segment in &contour.segments {
                edge(&mut bits, at, segment)?;
                at = segment.end();
            }
        }
    }
    bits.put(0, 6);
    Ok(ShapeBody {
        id,
        bytes: bits.bytes,
    })
}

#[cfg(test)]
mod tests;
