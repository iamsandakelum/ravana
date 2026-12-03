//! The title manifest, `MicrosoftGame.config`, read tolerantly: the
//! title id, the store id and the persistent local storage quota, each the
//! first of its path. Comments, CDATA sections, declarations and
//! processing instructions are passed over; a `>` inside a quoted
//! attribute value does not end a tag; an element's text runs to its first
//! child tag, comments inside it skipped.

/// What the manifest says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Manifest {
    /// `Game/TitleId`, hexadecimal; 0 when missing.
    pub title_id: u32,
    /// `Game/StoreId`; empty when missing.
    pub store_id: String,
    /// `Game/PersistentLocalStorage/SizeMB` in bytes; 0 when missing.
    pub quota: u64,
}

/// The paths read, in the order of [`Manifest`]'s fields.
const PATHS: [&[&str]; 3] = [
    &["Game", "TitleId"],
    &["Game", "StoreId"],
    &["Game", "PersistentLocalStorage", "SizeMB"],
];

/// Reads the manifest's text.
pub fn read(text: &str) -> Manifest {
    let mut found: [Option<String>; 3] = [None, None, None];
    let mut path: Vec<&str> = Vec::new();
    let mut at = text.find('<').unwrap_or(text.len());
    while let Some(start) = text
        .get(at..)
        .and_then(|rest| rest.find('<'))
        .map(|offset| at + offset)
    {
        let rest = &text[start..];
        if let Some(skip) = passed_over(rest) {
            at = start + skip;
            continue;
        }
        let end = tag_length(rest);
        at = start + end;
        let tag = rest.get(1..end.saturating_sub(1)).unwrap_or_default();
        if let Some(closing) = tag.strip_prefix('/') {
            let name = first_word(closing);
            if let Some(last) = path.iter().rposition(|&open| open == name) {
                path.truncate(last);
            }
            continue;
        }
        let self_closing = tag.trim_end().ends_with('/');
        path.push(first_word(tag.trim_end().trim_end_matches('/')));
        for (slot, wanted) in found.iter_mut().zip(PATHS) {
            if slot.is_none() && path == wanted {
                *slot = Some(if self_closing {
                    String::new()
                } else {
                    element_text(&text[at..])
                });
            }
        }
        if self_closing {
            path.pop();
        }
    }
    let [title_id, store_id, size] = found;
    Manifest {
        title_id: title_id
            .and_then(|text| {
                let digits = text.trim_start_matches("0x").trim_start_matches("0X");
                u32::from_str_radix(digits, 16).ok()
            })
            .unwrap_or(0),
        store_id: store_id.unwrap_or_default(),
        quota: size
            .and_then(|text| text.parse::<u64>().ok())
            .map_or(0, |megabytes| megabytes << 20),
    }
}

/// The length of a comment, CDATA section, declaration or processing
/// instruction at the start of `rest`, which the walk passes over.
fn passed_over(rest: &str) -> Option<usize> {
    let close = if rest.starts_with("<!--") {
        "-->"
    } else if rest.starts_with("<![CDATA[") {
        "]]>"
    } else if rest.starts_with("<!") || rest.starts_with("<?") {
        return Some(tag_length(rest));
    } else {
        return None;
    };
    Some(rest.find(close).map_or(rest.len(), |at| at + close.len()))
}

/// The length of the tag at the start of `rest`, to just past the first
/// `>` that is not inside a quoted attribute value.
fn tag_length(rest: &str) -> usize {
    let mut quote: Option<char> = None;
    for (at, character) in rest.char_indices().skip(1) {
        match (quote, character) {
            (None, '"' | '\'') => quote = Some(character),
            (Some(open), _) if character == open => quote = None,
            (None, '>') => return at + 1,
            _ => {}
        }
    }
    rest.len()
}

/// The first word of a tag: its element name.
fn first_word(tag: &str) -> &str {
    tag.split_whitespace().next().unwrap_or_default()
}

/// An element's text: what comes before its first child tag, comments
/// skipped, trimmed, with entities decoded (`&amp;` last).
fn element_text(after: &str) -> String {
    let mut text = String::new();
    let mut rest = after;
    loop {
        let stop = rest.find('<').unwrap_or(rest.len());
        text.push_str(&rest[..stop]);
        rest = &rest[stop..];
        if rest.starts_with("<!--") {
            let skip = passed_over(rest).unwrap_or(rest.len());
            rest = &rest[skip..];
        } else {
            break;
        }
    }
    text.trim()
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::{Manifest, read};

    /// Case 8.2.1: a `>` inside quoted attribute values does not end the
    /// tag.
    #[test]
    fn quoted_attributes_keep_their_tags() {
        let text = r#"<Game configVersion="1"><ShellVisuals DefaultDisplayName="A > B" Description='x>y'/><TitleId>639AA8DD</TitleId><PersistentLocalStorage><SizeMB>64</SizeMB></PersistentLocalStorage></Game>"#;
        assert_eq!(
            read(text),
            Manifest {
                title_id: 0x639A_A8DD,
                store_id: String::new(),
                quota: 64 << 20,
            }
        );
    }

    /// Case 8.2.2: a byte-order mark, a declaration, a commented-out id, a
    /// CDATA section, an escaped store id, a size under another element and
    /// a size followed by a comment; and an empty size.
    #[test]
    fn tolerates_what_generators_write() {
        let text = "\u{feff}<?xml version=\"1.0\"?>\n<Game>\n<!-- <TitleId>00000000</TitleId> -->\n<![CDATA[<TitleId>1</TitleId>]]>\n<TitleId>639AA8DD</TitleId>\n<StoreId>9&amp;C</StoreId>\n<Other><SizeMB>7</SizeMB></Other>\n<PersistentLocalStorage><SizeMB>1024</SizeMB><!-- quota --></PersistentLocalStorage>\n</Game>";
        assert_eq!(
            read(text),
            Manifest {
                title_id: 0x639A_A8DD,
                store_id: String::from("9&C"),
                quota: 1024 << 20,
            }
        );
        let empty =
            "<Game><PersistentLocalStorage><SizeMB></SizeMB></PersistentLocalStorage></Game>";
        assert_eq!(read(empty).quota, 0);
    }

    /// Case 8.2.3: comments inside fields are skipped.
    #[test]
    fn comments_inside_fields() {
        let text = "<Game><TitleId><!-- generated -->639AA8DD</TitleId><StoreId>9&amp;<!-- keep -->C</StoreId><PersistentLocalStorage><SizeMB><!-- n -->1024</SizeMB></PersistentLocalStorage></Game>";
        assert_eq!(
            read(text),
            Manifest {
                title_id: 0x639A_A8DD,
                store_id: String::from("9&C"),
                quota: 1024 << 20,
            }
        );
    }
}
