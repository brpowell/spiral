//! Runs `spec.json`, the grouping rules as cases. See its `about`.

use serde::Deserialize;
use spiral_grouping::{
    album_artist_key, album_key, group_albums, group_artists, normalize_name, performer_keys,
    pick_album_front, split_artist_field, ArtRef, ArtistMode, GroupTrack, ALBUM_KEY_SEPARATOR,
    RULES_VERSION, UNKNOWN,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Spec {
    #[allow(dead_code)]
    about: Vec<String>,
    rules_version: u32,
    unknown: String,
    album_key_separator: String,
    normalize: Vec<NormalizeCase>,
    split: Vec<SplitCase>,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NormalizeCase {
    input: String,
    output: Option<String>,
    why: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SplitCase {
    input: Option<String>,
    output: Vec<String>,
    why: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    name: String,
    #[allow(dead_code)]
    about: String,
    tracks: Vec<Track>,
    expect: Expect,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Track {
    id: String,
    title: String,
    #[serde(default)]
    artist: Option<String>,
    #[serde(default)]
    album: Option<String>,
    #[serde(default)]
    album_artist: Option<String>,
    #[serde(default)]
    disc_number: Option<i64>,
    #[serde(default)]
    track_number: Option<i64>,
    #[serde(default)]
    year: Option<i64>,
    #[serde(default)]
    art: Vec<Art>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Art {
    kind: String,
    artwork: String,
}

impl GroupTrack for Track {
    fn title(&self) -> &str {
        &self.title
    }
    fn artist(&self) -> Option<&str> {
        self.artist.as_deref()
    }
    fn album(&self) -> Option<&str> {
        self.album.as_deref()
    }
    fn album_artist(&self) -> Option<&str> {
        self.album_artist.as_deref()
    }
    fn disc_number(&self) -> Option<i64> {
        self.disc_number
    }
    fn track_number(&self) -> Option<i64> {
        self.track_number
    }
    fn year(&self) -> Option<i64> {
        self.year
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Expect {
    albums: Vec<ExpectAlbum>,
    discography: BTreeMap<String, Vec<String>>,
    performers: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    track_keys: BTreeMap<String, ExpectKeys>,
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExpectAlbum {
    key: String,
    title: String,
    artist: String,
    year: Option<i64>,
    front: Option<String>,
    tracks: Vec<String>,
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExpectKeys {
    album: String,
    album_artist: String,
    performers: Vec<String>,
}

fn load() -> Spec {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/spec.json");
    let text = std::fs::read_to_string(path).expect("read spec.json");
    serde_json::from_str(&text).expect("parse spec.json")
}

#[test]
fn constants_match_the_spec() {
    let spec = load();
    assert_eq!(spec.rules_version, RULES_VERSION);
    assert_eq!(spec.unknown, UNKNOWN);
    assert_eq!(spec.album_key_separator, ALBUM_KEY_SEPARATOR.to_string());
}

#[test]
fn normalize() {
    for case in load().normalize {
        assert_eq!(
            normalize_name(&case.input),
            case.output,
            "{:?}: {}",
            case.input,
            case.why
        );
    }
}

#[test]
fn split() {
    for case in load().split {
        assert_eq!(
            split_artist_field(case.input.as_deref()),
            case.output,
            "{:?}: {}",
            case.input,
            case.why
        );
    }
}

fn artists(tracks: &[Track], mode: ArtistMode) -> BTreeMap<String, BTreeSet<String>> {
    group_artists(tracks, mode)
        .into_iter()
        .map(|artist| {
            let ids = artist
                .tracks
                .iter()
                .map(|&i| tracks[i].id.clone())
                .collect();
            (artist.key, ids)
        })
        .collect()
}

fn id_sets(map: BTreeMap<String, Vec<String>>) -> BTreeMap<String, BTreeSet<String>> {
    map.into_iter()
        .map(|(key, ids)| (key, ids.into_iter().collect()))
        .collect()
}

#[test]
fn cases() {
    let spec = load();
    assert!(!spec.cases.is_empty());
    let mut names = BTreeSet::new();
    for case in spec.cases {
        let name = case.name.as_str();
        assert!(names.insert(case.name.clone()), "duplicate case {name}");
        let tracks = &case.tracks;

        let mut albums: Vec<ExpectAlbum> = group_albums(tracks)
            .into_iter()
            .map(|album| {
                let front = pick_album_front(album.tracks.iter().map(|&i| {
                    tracks[i].art.iter().map(|art| ArtRef {
                        kind: &art.kind,
                        artwork: &art.artwork,
                    })
                }));
                ExpectAlbum {
                    front: front.map(str::to_owned),
                    tracks: album.tracks.iter().map(|&i| tracks[i].id.clone()).collect(),
                    key: album.key,
                    title: album.title,
                    artist: album.artist,
                    year: album.year,
                }
            })
            .collect();
        let mut expected = case.expect.albums;
        albums.sort_by(|a, b| a.key.cmp(&b.key));
        expected.sort_by(|a, b| a.key.cmp(&b.key));
        assert_eq!(albums, expected, "{name}: albums");

        assert_eq!(
            artists(tracks, ArtistMode::Discography),
            id_sets(case.expect.discography),
            "{name}: discography"
        );
        assert_eq!(
            artists(tracks, ArtistMode::Performers),
            id_sets(case.expect.performers),
            "{name}: performers"
        );

        for (id, keys) in case.expect.track_keys {
            let track = tracks
                .iter()
                .find(|t| t.id == id)
                .unwrap_or_else(|| panic!("{name}: no track {id}"));
            let actual = ExpectKeys {
                album: album_key(track),
                album_artist: album_artist_key(track),
                performers: performer_keys(track),
            };
            assert_eq!(actual, keys, "{name}: keys of {id}");
        }
    }
}
