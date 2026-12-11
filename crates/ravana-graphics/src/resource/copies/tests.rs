//! The list of card-level textures: those gone are forgotten as more are
//! listed, whether or not anything walks the list.

use std::sync::Arc;

use super::Levels;

/// With nine of every ten textures listed let go at once, the list keeps
/// every one alive and stays within a quarter of them besides, though
/// nothing but the listing looks at it.
#[test]
fn listing_forgets_those_gone() {
    let mut levels = Levels::new();
    let mut alive = Vec::new();
    for made in 0..4_000_u32 {
        let texture = Arc::new(made);
        levels.note(&texture);
        if made % 10 == 0 {
            alive.push(texture);
        }
    }
    let listed = levels.listed();
    let standing = listed
        .iter()
        .filter(|texture| texture.strong_count() > 0)
        .count();
    assert_eq!(standing, alive.len());
    assert!(
        listed.len() <= alive.len() + alive.len() / 4,
        "{} listed for {} alive",
        listed.len(),
        alive.len()
    );
}

/// A list whose every texture went is emptied by the listings that
/// follow, each looking at the next of those listed.
#[test]
fn a_list_of_the_gone_empties() {
    let mut levels = Levels::new();
    for made in 0..100_u32 {
        levels.note(&Arc::new(made));
    }
    let kept = Arc::new(100_u32);
    for _ in 0..20 {
        levels.note(&kept);
    }
    assert!(
        levels
            .listed()
            .iter()
            .all(|texture| texture.strong_count() > 0)
    );
}
