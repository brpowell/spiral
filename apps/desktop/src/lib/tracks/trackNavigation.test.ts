import { describe, expect, it } from "vitest";
import type { TrackGroupKeys } from "@/lib/grouping/libraryGroups";
import {
  artistLinksForTrack,
  hasNavigableAlbum,
  isAlbumInLibrary,
  linkableArtistKey,
} from "./trackNavigation";

function keys(overrides: Partial<TrackGroupKeys> = {}): TrackGroupKeys {
  return {
    albumKey: "Album\0Alice; Bob",
    albumKnown: true,
    albumArtistKey: "Alice; Bob",
    albumArtistKnown: true,
    performers: [
      { key: "Alice", name: "Alice", known: true },
      { key: "Bob", name: "Bob", known: true },
    ],
    ...overrides,
  };
}

const unknownArtist = {
  albumArtistKey: "u",
  albumArtistKnown: false,
  performers: [{ key: "u", name: "Unknown Artist", known: false }],
};

describe("artistLinksForTrack", () => {
  it("links each performer Rust credits", () => {
    expect(artistLinksForTrack(keys())).toEqual([
      { name: "Alice", key: "Alice", linkable: true },
      { name: "Bob", key: "Bob", linkable: true },
    ]);
  });

  it("respects library membership", () => {
    expect(artistLinksForTrack(keys(), new Set(["Alice"]))).toEqual([
      { name: "Alice", key: "Alice", linkable: true },
      { name: "Bob", key: "Bob", linkable: false },
    ]);
  });

  it("does not link the unknown artist or an unkeyed track", () => {
    expect(artistLinksForTrack(keys(unknownArtist))).toEqual([]);
    expect(artistLinksForTrack(undefined)).toEqual([]);
  });
});

describe("album and artist navigation", () => {
  it("links a known album only when the library has it", () => {
    const albumKeys = new Set(["Album\0Alice; Bob"]);
    expect(isAlbumInLibrary(keys(), albumKeys)).toBe(true);
    expect(isAlbumInLibrary(keys(), new Set())).toBe(false);
    expect(hasNavigableAlbum(keys({ albumKnown: false }))).toBe(false);
  });

  it("picks the artist page for the browse mode", () => {
    const artistKeys = new Set(["Alice", "Alice; Bob"]);
    expect(linkableArtistKey(keys(), artistKeys, "performers")).toBe("Alice");
    expect(linkableArtistKey(keys(), artistKeys, "discography")).toBe(
      "Alice; Bob",
    );
    expect(
      linkableArtistKey(keys(unknownArtist), new Set(["u"]), "discography"),
    ).toBeNull();
  });
});
