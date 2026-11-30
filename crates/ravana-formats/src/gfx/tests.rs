use super::{
    Change, Contour, DEFINE_SHAPE_3, DEFINE_SPRITE, END, Fill, GfxError, Movie, PLACE_OBJECT_2,
    PLACE_OBJECT_3, Placement, Point, REMOVE_OBJECT_2, SHOW_FRAME, SYMBOL_CLASS, Segment,
    names_movie, shape,
};

/// A tag with a short header.
fn short(code: u16, body: &[u8]) -> Vec<u8> {
    let head = (code << 6) | u16::try_from(body.len()).unwrap();
    [&head.to_le_bytes()[..], body].concat()
}

/// A tag with a long header.
fn long(code: u16, body: &[u8]) -> Vec<u8> {
    let head = (code << 6) | 0x3F;
    let length = u32::try_from(body.len()).unwrap();
    [&head.to_le_bytes()[..], &length.to_le_bytes(), body].concat()
}

/// A movie of `tags`, with a one-byte frame rectangle.
fn movie(tags: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = b"GFX\x0a\0\0\0\0\x00\x00\x1e\x01\x00".to_vec();
    for tag in tags {
        bytes.extend(tag);
    }
    let length = u32::try_from(bytes.len()).unwrap();
    bytes[4..8].copy_from_slice(&length.to_le_bytes());
    bytes
}

/// A placement of `character` at `depth`.
fn place(depth: u16, character: u16) -> Vec<u8> {
    let mut body = vec![0x02];
    body.extend(depth.to_le_bytes());
    body.extend(character.to_le_bytes());
    short(PLACE_OBJECT_2, &body)
}

/// A sprite of `tags`.
fn sprite(id: u16, tags: &[Vec<u8>]) -> Vec<u8> {
    let mut body = [id.to_le_bytes(), 1u16.to_le_bytes()].concat();
    for tag in tags {
        body.extend(tag);
    }
    body.extend(short(END, &[]));
    long(DEFINE_SPRITE, &body)
}

/// A class table naming `classes`.
fn classes(classes: &[(u16, &str)]) -> Vec<u8> {
    let mut body = u16::try_from(classes.len()).unwrap().to_le_bytes().to_vec();
    for (id, name) in classes {
        body.extend(id.to_le_bytes());
        body.extend(name.bytes());
        body.push(0);
    }
    long(SYMBOL_CLASS, &body)
}

/// A point.
fn at(x: i32, y: i32) -> Point {
    Point { x, y }
}

/// A closed polygon through `points`.
fn polygon(points: &[(i32, i32)]) -> Contour {
    let start = at(points[0].0, points[0].1);
    let mut segments: Vec<Segment> = points[1..]
        .iter()
        .map(|&(x, y)| Segment::Line(at(x, y)))
        .collect();
    segments.push(Segment::Line(start));
    Contour { start, segments }
}

/// Bits read most significant first.
struct Reader<'a> {
    bytes: &'a [u8],
    bit: usize,
}

impl Reader<'_> {
    fn get(&mut self, count: u32) -> u32 {
        let mut value = 0;
        for _ in 0..count {
            let byte = self.bytes[self.bit / 8];
            value = (value << 1) | u32::from((byte >> (7 - self.bit % 8)) & 1);
            self.bit += 1;
        }
        value
    }

    fn signed(&mut self, count: u32) -> i32 {
        let value = self.get(count);
        let shift = 32 - count;
        (value << shift).cast_signed() >> shift
    }

    fn align(&mut self) {
        self.bit = self.bit.next_multiple_of(8);
    }
}

/// A shape read back: its bounds, its colours, and each contour with the
/// fill it was given.
type ReadBack = ([i32; 4], Vec<[u8; 4]>, Vec<(u32, Contour)>);

/// What a written shape reads back as.
fn read_back(bytes: &[u8]) -> ReadBack {
    let mut reader = Reader {
        bytes: &bytes[2..],
        bit: 0,
    };
    let field = reader.get(5);
    let bounds = [0; 4].map(|_| reader.signed(field));
    reader.align();
    let byte = |reader: &mut Reader<'_>| u8::try_from(reader.get(8)).unwrap();
    let count = byte(&mut reader);
    let colours = (0..count)
        .map(|_| {
            assert_eq!(byte(&mut reader), 0);
            [0; 4].map(|_| byte(&mut reader))
        })
        .collect();
    assert_eq!(byte(&mut reader), 0);
    let fill_bits = reader.get(4);
    assert_eq!(reader.get(4), 0);
    let mut contours: Vec<(u32, Contour)> = Vec::new();
    let mut fill = 0;
    let mut pen = at(0, 0);
    loop {
        if reader.get(1) == 0 {
            let flags = reader.get(5);
            if flags == 0 {
                break;
            }
            assert_eq!(flags & !0b11, 0);
            if flags & 1 != 0 {
                let field = reader.get(5);
                pen = at(reader.signed(field), reader.signed(field));
            }
            if flags & 2 != 0 {
                fill = reader.get(fill_bits);
            }
            contours.push((
                fill,
                Contour {
                    start: pen,
                    segments: Vec::new(),
                },
            ));
            continue;
        }
        let straight = reader.get(1) == 1;
        let field = reader.get(4) + 2;
        let segment = if straight {
            assert_eq!(reader.get(1), 1);
            pen = at(pen.x + reader.signed(field), pen.y + reader.signed(field));
            Segment::Line(pen)
        } else {
            let control = at(pen.x + reader.signed(field), pen.y + reader.signed(field));
            pen = at(
                control.x + reader.signed(field),
                control.y + reader.signed(field),
            );
            Segment::Quad(control, pen)
        };
        contours.last_mut().unwrap().1.segments.push(segment);
    }
    (bounds, colours, contours)
}

/// Tags with short and long headers are listed, sprites' placements read
/// frame by frame, and the class table name by name.
#[test]
fn reads_tags_sprites_and_classes() {
    let shape_tag = short(DEFINE_SHAPE_3, &[7, 0, 1, 2]);
    let moves = short(PLACE_OBJECT_2, &[0x01, 3, 0]);
    let three = short(PLACE_OBJECT_3, &[0, 0, 4, 0]);
    let remove = short(REMOVE_OBJECT_2, &[2, 0]);
    let bytes = movie(&[
        shape_tag,
        sprite(
            9,
            &[place(1, 7), short(SHOW_FRAME, &[]), moves, three, remove],
        ),
        classes(&[(9, "pkg.Main_Button_30"), (7, "pkg.Other")]),
        short(END, &[]),
    ]);
    let parsed = Movie::parse(&bytes).unwrap();
    assert_eq!(parsed.shape_counts().get(&7), Some(&1));
    assert!(!parsed.has_buttons());
    let sprites = parsed.sprites().unwrap();
    assert_eq!(sprites.len(), 1);
    assert_eq!(sprites[0].id, 9);
    let place_one = Placement {
        frame: 0,
        depth: 1,
        change: Change::Place(7),
    };
    assert_eq!(
        sprites[0].placements,
        [
            place_one,
            Placement {
                frame: 1,
                depth: 3,
                change: Change::Modify,
            },
            Placement {
                frame: 1,
                depth: 4,
                change: Change::Unread,
            },
            Placement {
                frame: 1,
                depth: 2,
                change: Change::Remove,
            },
        ]
    );
    let named = parsed.classes().unwrap();
    assert_eq!(
        named,
        [(9, &b"pkg.Main_Button_30"[..]), (7, &b"pkg.Other"[..])]
    );
    assert_eq!(parsed.timeline().unwrap(), []);
}

/// Bytes that are no movie, or whose tags run past the end, are refused.
#[test]
fn refuses_what_is_no_movie() {
    let bytes = movie(&[short(END, &[])]);
    assert!(Movie::parse(&bytes).is_ok());
    let mut wrong = bytes.clone();
    wrong[0] = b'C';
    assert_eq!(Movie::parse(&wrong).unwrap_err(), GfxError::NotAMovie);
    let mut longer = bytes.clone();
    longer.push(0);
    assert_eq!(Movie::parse(&longer).unwrap_err(), GfxError::NotAMovie);
    let cut = movie(&[long(DEFINE_SHAPE_3, &[1, 0, 2])]);
    let mut cut = cut[..cut.len() - 1].to_vec();
    let length = u32::try_from(cut.len()).unwrap();
    cut[4..8].copy_from_slice(&length.to_le_bytes());
    assert_eq!(Movie::parse(&cut).unwrap_err(), GfxError::Truncated);
    for size in 0..bytes.len() {
        let mut prefix = bytes[..size].to_vec();
        if prefix.len() >= 8 {
            let length = u32::try_from(prefix.len()).unwrap();
            prefix[4..8].copy_from_slice(&length.to_le_bytes());
        }
        let _ = Movie::parse(&prefix);
    }
    let header: [u8; 8] = bytes[..8].try_into().unwrap();
    assert!(names_movie(header, bytes.len()));
    assert!(!names_movie(header, bytes.len() + 1));
}

/// Replacing a shape keeps every other tag byte for byte and writes the
/// new length; a body naming no shape is refused.
#[test]
fn replaces_shapes_only() {
    let other = short(DEFINE_SHAPE_3, &[8, 0, 9, 9]);
    let bytes = movie(&[
        short(DEFINE_SHAPE_3, &[7, 0, 1, 2]),
        other.clone(),
        classes(&[(7, "a")]),
        short(END, &[]),
    ]);
    let parsed = Movie::parse(&bytes).unwrap();
    let square = Fill {
        rgba: [0xFF; 4],
        contours: vec![polygon(&[(0, 0), (100, 0), (100, 100), (0, 100)])],
    };
    let body = shape(7, &[square]).unwrap();
    let written = parsed.with_shapes(std::slice::from_ref(&body)).unwrap();
    let again = Movie::parse(&written).unwrap();
    assert_eq!(again.shape_counts().len(), 2);
    let expected = movie(&[
        long(DEFINE_SHAPE_3, &body.bytes),
        other,
        classes(&[(7, "a")]),
        short(END, &[]),
    ]);
    assert_eq!(written, expected);
    let stray = shape(5, &[]).unwrap();
    assert_eq!(
        parsed.with_shapes(&[stray]).unwrap_err(),
        GfxError::UnknownShape
    );
    assert_eq!(
        parsed.with_shapes(&[body.clone(), body]).unwrap_err(),
        GfxError::UnknownShape
    );
}

/// A shape reads back as the fills and contours it was given, with
/// bounds that hold every control point.
#[test]
fn shapes_read_back() {
    let curve = Contour {
        start: at(0, 0),
        segments: vec![
            Segment::Line(at(600, 0)),
            Segment::Quad(at(900, -300), at(600, 600)),
            Segment::Line(at(0, 0)),
        ],
    };
    let hole = polygon(&[(100, 100), (100, 200), (200, 200), (200, 100)]);
    let mark = polygon(&[(-40, 10), (-20, 10), (-20, 30)]);
    let fills = [
        Fill {
            rgba: [0, 0, 0, 0xFF],
            contours: vec![curve.clone(), hole.clone()],
        },
        Fill {
            rgba: [0xFF, 0xFF, 0xFF, 0xFF],
            contours: vec![mark.clone()],
        },
        Fill {
            rgba: [0x67, 0x67, 0x67, 0xFF],
            contours: vec![],
        },
    ];
    let body = shape(42, &fills).unwrap();
    assert_eq!(&body.bytes[..2], &42u16.to_le_bytes());
    let (bounds, colours, contours) = read_back(&body.bytes);
    assert_eq!(bounds, [-40, 900, -300, 600]);
    assert_eq!(
        colours,
        [[0, 0, 0, 0xFF], [0xFF; 4], [0x67, 0x67, 0x67, 0xFF]]
    );
    assert_eq!(contours, [(1, curve), (1, hole), (2, mark)]);
}

/// An open contour, or an edge too long for its record, is refused; no
/// fills give an empty shape.
#[test]
fn refuses_shapes_it_cannot_write() {
    let open = Contour {
        start: at(0, 0),
        segments: vec![Segment::Line(at(10, 0))],
    };
    let fill = |contour| Fill {
        rgba: [0; 4],
        contours: vec![contour],
    };
    assert_eq!(shape(1, &[fill(open)]).unwrap_err(), GfxError::Unwritable);
    let far = polygon(&[(0, 0), (70_000, 0), (0, 10)]);
    assert_eq!(shape(1, &[fill(far)]).unwrap_err(), GfxError::Unwritable);
    let empty = shape(3, &[]).unwrap();
    let (bounds, colours, contours) = read_back(&empty.bytes);
    assert_eq!(bounds, [0; 4]);
    assert!(colours.is_empty() && contours.is_empty());
}
