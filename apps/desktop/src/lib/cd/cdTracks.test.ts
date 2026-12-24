import { describe, expect, it } from "vitest";
import { cdDiscTitle, cdTracksForList, mergeCdTextIntoDisc } from "./cdTracks";
import type { CdDisc } from "@/types/cd";

function disc(partial: Partial<CdDisc> = {}): CdDisc {
  return {
    driveId: "drive-1",
    album: null,
    artist: null,
    tracks: [
      {
        number: 1,
        title: "Track 1",
        artist: null,
        durationSeconds: 180,
      },
    ],
    ...partial,
  };
}

describe("mergeCdTextIntoDisc", () => {
  const merge = (artist: string | null, trackArtists: (string | null)[]) => {
    const numbered = trackArtists.map((name, index) => ({
      number: index + 1,
      artist: name,
    }));
    const merged = mergeCdTextIntoDisc(
      disc({
        tracks: numbered.map(({ number }) => ({
          number,
          title: `Track ${number}`,
          artist: null,
          durationSeconds: 60,
        })),
      }),
      {
        driveId: "drive-1",
        album: "Mix",
        artist,
        trackTitles: [],
        trackArtists: numbered.flatMap(({ number, artist: name }) =>
          name == null ? [] : [{ number, artist: name }],
        ),
      },
    );
    return [merged.artist, merged.tracks.map((track) => track.artist)];
  };

  it("gives each track its own artist, or else the disc's", () => {
    expect(merge("Band", ["Band feat. Zoë", null])).toEqual([
      "Band",
      ["Band feat. Zoë", "Band"],
    ]);
  });

  it("works out the artist of a disc that only names its tracks'", () => {
    expect(merge(null, ["A", "B"])).toEqual(["Various Artists", ["A", "B"]]);
    expect(merge(null, ["A", null])[0]).toBe("Various Artists");
    expect(merge(null, ["A", "A"])[0]).toBe("A");
    expect(merge(null, [null, null])[0]).toBeNull();
  });
});

describe("cdDiscTitle", () => {
  it("uses Unknown Disc when album and artist are missing", () => {
    expect(cdDiscTitle(disc())).toBe("Unknown Disc");
  });

  it("names a blank disc Blank CD", () => {
    expect(cdDiscTitle(disc({ state: "blank", tracks: [] }))).toBe("Blank CD");
  });

  it("prefers album title over artist", () => {
    expect(
      cdDiscTitle(
        disc({
          album: "CALL ME IF YOU GET LOST",
          artist: "Tyler, The Creator",
        }),
      ),
    ).toBe("CALL ME IF YOU GET LOST");
  });

  it("falls back to artist when album is missing", () => {
    expect(cdDiscTitle(disc({ artist: "Tyler, The Creator" }))).toBe(
      "Tyler, The Creator",
    );
  });
});

describe("cdTracksForList", () => {
  it("uses Unknown Artist when track and disc artists are missing", () => {
    const [row] = cdTracksForList(disc());
    expect(row.artist).toBe("Unknown Artist");
    expect(row.albumArtist).toBe("Unknown Artist");
  });

  it("prefers track artist over disc artist", () => {
    const [row] = cdTracksForList(
      disc({
        artist: "Album Artist",
        tracks: [
          {
            number: 1,
            title: "Track 1",
            artist: "Featured",
            durationSeconds: 180,
          },
        ],
      }),
    );
    expect(row.artist).toBe("Featured");
  });

  it("copies MusicBrainz IDs onto synthetic list rows", () => {
    const [row] = cdTracksForList(
      disc({
        releaseMbid: "1b3ea5f0-3c5a-4f0a-9c0e-0c1d2e3f4a5b",
        albumArtistMbids: ["89ad4ac3-39f7-470e-963a-56509c546377"],
        tracks: [
          {
            number: 1,
            title: "Track 1",
            artist: "Featured",
            durationSeconds: 180,
            recordingMbid: "550e8400-e29b-41d4-a716-446655440000",
            artistMbids: ["a74b1b3a-d5ba-4d8a-b656-e59347b6780e"],
          },
        ],
      }),
    );
    expect(row.recordingMbid).toBe("550e8400-e29b-41d4-a716-446655440000");
    expect(row.releaseMbid).toBe("1b3ea5f0-3c5a-4f0a-9c0e-0c1d2e3f4a5b");
    expect(row.artistMbids).toEqual(["a74b1b3a-d5ba-4d8a-b656-e59347b6780e"]);
    expect(row.albumArtistMbids).toEqual([
      "89ad4ac3-39f7-470e-963a-56509c546377",
    ]);
  });
});
