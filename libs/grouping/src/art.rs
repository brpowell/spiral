//! The album front pick.

use std::collections::HashMap;

/// The art link kind for a track's front cover.
pub const FRONT_KIND: &str = "front";

/// One art link of a track: a `track_artwork` row (`ArtLink` in the sync
/// protocol) without its owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ArtRef<'a> {
    pub kind: &'a str,
    /// The image's hash.
    pub artwork: &'a str,
}

/// The image to show for an album, given each track's art links with the
/// tracks in album order.
///
/// A track links at most one `front`, and the host stores both the album's
/// shared cover and a single track's own cover as `front`. So the pick is
/// the `front` image the most tracks link (the album's cover rather than one
/// track's), ties going to the one that comes first in album order, then to
/// the lowest hash (one track linking two fronts). With no
/// `front` link at all, the first track in album order with any art gives
/// its link with the lowest `(kind, artwork)`. `None` when no track has art.
pub fn pick_album_front<'a, I, L>(tracks_in_album_order: I) -> Option<&'a str>
where
    I: IntoIterator<Item = L>,
    L: IntoIterator<Item = ArtRef<'a>>,
{
    // Per front image: how many tracks link it, and the first track that does.
    let mut fronts: HashMap<&'a str, (usize, usize)> = HashMap::new();
    let mut fallback: Option<ArtRef<'a>> = None;
    for (position, links) in tracks_in_album_order.into_iter().enumerate() {
        let mut track_fronts: Vec<&'a str> = Vec::new();
        let mut track_other: Option<ArtRef<'a>> = None;
        for link in links {
            if link.kind == FRONT_KIND {
                if !track_fronts.contains(&link.artwork) {
                    track_fronts.push(link.artwork);
                }
            } else if track_other
                .is_none_or(|best| (link.kind, link.artwork) < (best.kind, best.artwork))
            {
                track_other = Some(link);
            }
        }
        for artwork in track_fronts {
            fronts.entry(artwork).or_insert((0, position)).0 += 1;
        }
        if fallback.is_none() {
            fallback = track_other;
        }
    }
    // Most tracks, then first in album order, then the lowest hash, so the
    // pick never depends on the map's iteration order.
    fronts
        .into_iter()
        .max_by(
            |(hash_a, (count_a, first_a)), (hash_b, (count_b, first_b))| {
                count_a
                    .cmp(count_b)
                    .then(first_b.cmp(first_a))
                    .then(hash_b.cmp(hash_a))
            },
        )
        .map(|(artwork, _)| artwork)
        .or(fallback.map(|link| link.artwork))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn front(artwork: &str) -> ArtRef<'_> {
        ArtRef {
            kind: FRONT_KIND,
            artwork,
        }
    }

    #[test]
    fn two_fronts_on_one_track_count_once_each() {
        // Not possible in the host schema, but the pick must not double-count.
        let tracks = vec![vec![front("a"), front("a")], vec![front("b")]];
        assert_eq!(pick_album_front(tracks), Some("a"));
    }

    #[test]
    fn two_fronts_on_the_same_track_go_to_the_lowest_hash() {
        // Equal count and first position: the hash decides, in either link order.
        for links in [vec![front("b"), front("a")], vec![front("a"), front("b")]] {
            assert_eq!(pick_album_front(vec![links]), Some("a"));
        }
        let tracks = vec![vec![front("c"), front("b")], vec![front("c"), front("b")]];
        assert_eq!(pick_album_front(tracks), Some("b"));
    }

    #[test]
    fn a_track_with_front_and_other_kinds_uses_the_front() {
        let tracks = vec![vec![
            ArtRef {
                kind: "back",
                artwork: "z",
            },
            front("f"),
        ]];
        assert_eq!(pick_album_front(tracks), Some("f"));
    }
}
