import { describe, expect, it } from "vitest";
import type { LibraryGroupingPayload } from "@/types/grouping";
import type { Track } from "@/types/track";
import {
  buildLibraryGroups,
  EMPTY_LIBRARY_GROUPS,
  trackGroupKeysFromTags,
  tracksShareAlbum,
} from "./libraryGroups";

function track(id: string, overrides: Partial<Track> = {}): Track {
  return {
    id,
    title: id,
    discNumber: null,
    trackNumber: null,
    artPath: null,
    ...overrides,
  } as Track;
}

const UNKNOWN = "\u0001unknown";

// As get_library_grouping returns it: indexes into trackIds, unknown parts
// as null display fields.
function payload(): LibraryGroupingPayload {
  return {
    rulesVersion: 1,
    trackIds: ["t1", "t2", "t3", "t4"],
    albums: [
      {
        key: `${UNKNOWN}\0${UNKNOWN}`,
        title: null,
        artist: null,
        artistKey: UNKNOWN,
        year: null,
        artTrack: null,
        tracks: [3],
      },
      {
        key: "Tie\0X",
        title: "Tie",
        artist: "X",
        artistKey: "X",
        year: 2001,
        artTrack: 1,
        // Rust's album order: titles by code point within one position.
        tracks: [0, 1, 2],
      },
    ],
    discography: [
      { key: UNKNOWN, name: null, tracks: [3] },
      { key: "X", name: "X", tracks: [0, 1, 2] },
    ],
    performers: [
      { key: UNKNOWN, name: null, tracks: [3] },
      { key: "X", name: "X", tracks: [0, 1, 2] },
      { key: "Y", name: "Y", tracks: [2] },
    ],
    trackAlbums: [1, 1, 1, 0],
    trackPerformers: [[1], [1], [2, 1], [0]],
  };
}

const library = [
  track("t1", { title: "b", trackNumber: 1 }),
  track("t2", { title: "Á", trackNumber: 1, artPath: "/front.jpg" }),
  track("t3", { title: "a", trackNumber: 2 }),
  track("t4"),
];

describe("buildLibraryGroups", () => {
  it("is empty before the first grouping", () => {
    expect(buildLibraryGroups(null, library)).toBe(EMPTY_LIBRARY_GROUPS);
  });

  it("translates the unknown placeholders and keeps the keys", () => {
    const groups = buildLibraryGroups(payload(), library);
    const unknown = groups.albumsByKey.get(`${UNKNOWN}\0${UNKNOWN}`)!;
    expect(unknown.title).toBe("Unknown Album");
    expect(unknown.titleKnown).toBe(false);
    expect(unknown.artist).toBe("Unknown Artist");
    expect(unknown.artistKey).toBe(UNKNOWN);
    const artist = groups.discographyByKey.get(UNKNOWN)!;
    expect(artist.name).toBe("Unknown Artist");
    expect(artist.known).toBe(false);
  });

  it("collates titles at one disc and track position, and shows the picked art", () => {
    const groups = buildLibraryGroups(payload(), library);
    const tie = groups.albumsByKey.get("Tie\0X")!;
    // "b" and "Á" share track 1: localized order there, then track 2.
    expect(tie.tracks.map((t) => t.title)).toEqual(["Á", "b", "a"]);
    expect(tie.year).toBe(2001);
    expect(tie.artPath).toBe("/front.jpg");
  });

  it("gives each track its keys, performers in credit order", () => {
    const groups = buildLibraryGroups(payload(), library);
    const keys = groups.trackKeys.get("t3")!;
    expect(keys.albumKey).toBe("Tie\0X");
    expect(keys.albumArtistKey).toBe("X");
    expect(keys.performers.map((p) => p.key)).toEqual(["Y", "X"]);
    expect(groups.trackKeys.get("t4")!.albumKnown).toBe(false);
  });

  it("sorts albums and artists by display name", () => {
    const groups = buildLibraryGroups(payload(), library);
    expect(groups.albums.map((a) => a.title)).toEqual(["Tie", "Unknown Album"]);
    expect(groups.performers.map((a) => a.name)).toEqual([
      "Unknown Artist",
      "X",
      "Y",
    ]);
  });

  it("drops tracks the library no longer has", () => {
    const groups = buildLibraryGroups(payload(), library.slice(1));
    expect(groups.albumsByKey.get("Tie\0X")!.tracks.map((t) => t.id)).toEqual([
      "t2",
      "t3",
    ]);
  });
});

describe("tracksShareAlbum", () => {
  it("compares the tracks' album keys", () => {
    const groups = buildLibraryGroups(payload(), library);
    expect(tracksShareAlbum(groups, [library[0], library[2]])).toBe(true);
    expect(tracksShareAlbum(groups, [library[0], library[3]])).toBe(false);
    expect(tracksShareAlbum(groups, [library[0], track("cd:1")])).toBe(false);
  });
});

describe("trackGroupKeysFromTags", () => {
  it("marks unknown parts from get_grouping_keys", () => {
    const keys = trackGroupKeysFromTags({
      albumKey: `${UNKNOWN}\0${UNKNOWN}`,
      albumTitle: null,
      albumArtistKey: UNKNOWN,
      albumArtist: null,
      performers: [{ key: UNKNOWN, name: null }],
    });
    expect(keys.albumKnown).toBe(false);
    expect(keys.albumArtistKnown).toBe(false);
    expect(keys.performers).toEqual([
      { key: UNKNOWN, name: "Unknown Artist", known: false },
    ]);
  });
});
