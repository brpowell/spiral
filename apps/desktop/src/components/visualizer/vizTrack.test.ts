import { describe, expect, it } from "vitest";
import { vizTrackCredits } from "./vizTrack";
import type { TrackGroupKeys } from "@/lib/grouping/libraryGroups";

describe("vizTrackCredits", () => {
  const keys = (
    performers: { key: string; name: string; known: boolean }[],
  ): TrackGroupKeys => ({
    albumKey: "a",
    albumKnown: true,
    albumArtistKey: "x",
    albumArtistKnown: true,
    performers,
  });

  it("keeps the performers' credit order and keys", () => {
    expect(
      vizTrackCredits(
        keys([
          { key: "Portishead", name: "Portishead", known: true },
          { key: "Massive Attack", name: "Massive Attack", known: true },
        ]),
      ),
    ).toEqual([
      { name: "Portishead", key: "Portishead" },
      { name: "Massive Attack", key: "Massive Attack" },
    ]);
  });

  it("leaves out the unknown artist", () => {
    expect(
      vizTrackCredits(keys([{ key: "?", name: "Unknown", known: false }])),
    ).toEqual([]);
  });

  it("returns no artists until the keys are known", () => {
    expect(vizTrackCredits(undefined)).toEqual([]);
  });
});
