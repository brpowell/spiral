import { describe, expect, it } from "vitest";
import { testGroups } from "@/test/libraryGroups";
import type { Track } from "@/types/track";
import {
  albumsForArtist,
  artistByKey,
  artistsForMode,
  artistTrackCountOnAlbum,
} from "./artists";

function track(id: string): Track {
  return { id, title: id, durationSeconds: 60 } as Track;
}

// A compilation by Various Artists with a track by Alice, and Alice's own
// album. Keys are given as Rust (spiral-grouping) would make them.
const onComp = track("1");
const byBob = track("2");
const studio = [track("3"), track("4")];
const groups = testGroups({
  albums: [
    {
      key: "Comp\0Various Artists",
      title: "Comp",
      artist: "Various Artists",
      tracks: [onComp, byBob],
    },
    { key: "Studio\0Alice", title: "Studio", artist: "Alice", tracks: studio },
  ],
  performers: [
    { key: "Alice", tracks: [onComp, ...studio] },
    { key: "Bob", tracks: [byBob] },
  ],
});

describe("artistsForMode", () => {
  it("lists each mode's artists by name", () => {
    expect(artistsForMode(groups, "discography").map((a) => a.key)).toEqual([
      "Alice",
      "Various Artists",
    ]);
    expect(artistsForMode(groups, "performers").map((a) => a.key)).toEqual([
      "Alice",
      "Bob",
    ]);
  });
});

describe("albumsForArtist", () => {
  it("matches discography albums on the album artist key", () => {
    const alice = artistByKey(groups, "discography", "Alice")!;
    expect(
      albumsForArtist(groups.albums, alice, "discography").map((a) => a.title),
    ).toEqual(["Studio"]);
  });

  it("links performer albums by track credit", () => {
    const alice = artistByKey(groups, "performers", "Alice")!;
    expect(
      albumsForArtist(groups.albums, alice, "performers").map((a) => a.title),
    ).toEqual(["Comp", "Studio"]);
  });
});

describe("artistTrackCountOnAlbum", () => {
  it("counts the artist's credited tracks", () => {
    const comp = groups.albumsByKey.get("Comp\0Various Artists")!;
    const alice = artistByKey(groups, "performers", "Alice")!;
    expect(artistTrackCountOnAlbum(comp, alice, "performers")).toBe(1);
    const various = artistByKey(groups, "discography", "Various Artists")!;
    expect(artistTrackCountOnAlbum(comp, various, "discography")).toBe(2);
    expect(artistTrackCountOnAlbum(comp, alice, "discography")).toBe(0);
  });
});
