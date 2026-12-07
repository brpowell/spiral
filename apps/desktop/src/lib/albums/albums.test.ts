import { describe, expect, it } from "vitest";
import {
  albumImportMetadata,
  discMatchTags,
  findMatchingLibraryAlbum,
  groupAlbumTracksByDisc,
} from "./albums";
import type { Album } from "@/types/album";
import type { CdDisc } from "@/types/cd";
import type { GroupingKeys } from "@/types/grouping";
import type { Track } from "@/types/track";

function track(overrides: Partial<Track> & Pick<Track, "id">): Track {
  return {
    id: overrides.id,
    title: overrides.title ?? "Song",
    artist: overrides.artist ?? null,
    album: overrides.album ?? "Album",
    albumArtist: overrides.albumArtist ?? null,
    trackNumber: overrides.trackNumber ?? null,
    totalTracks: null,
    discNumber: overrides.discNumber ?? null,
    totalDiscs: null,
    year: overrides.year ?? null,
    genre: overrides.genre ?? null,
    durationSeconds: overrides.durationSeconds ?? 180,
    sampleRate: overrides.sampleRate ?? null,
    bitrate: overrides.bitrate ?? null,
    codec: overrides.codec ?? null,
    artPath: overrides.artPath ?? null,
    filePath: overrides.filePath ?? `/music/${overrides.id}.mp3`,
    dateAdded: overrides.dateAdded ?? "2024-01-01",
    playCount: overrides.playCount ?? 0,
    lastPlayedAt: overrides.lastPlayedAt ?? null,
    rating: overrides.rating ?? 0,
  };
}

function disc(overrides: Partial<CdDisc> = {}): CdDisc {
  return {
    driveId: "drive-1",
    discId: null,
    album: "OK Computer",
    artist: "Radiohead",
    tracks: [
      {
        number: 1,
        title: "Airbag",
        artist: null,
        durationSeconds: 240,
      },
      {
        number: 2,
        title: "Paranoid Android",
        artist: null,
        durationSeconds: 380,
      },
    ],
    ...overrides,
  };
}

describe("groupAlbumTracksByDisc", () => {
  it("returns a single group when all tracks share one disc", () => {
    const tracks = [
      track({ id: "1", discNumber: 1, trackNumber: 1 }),
      track({ id: "2", discNumber: null, trackNumber: 2 }),
    ];
    expect(groupAlbumTracksByDisc(tracks)).toEqual([{ discNumber: 1, tracks }]);
  });

  it("splits tracks into ordered disc groups", () => {
    const disc1 = track({ id: "1", discNumber: 1, trackNumber: 1 });
    const disc2a = track({ id: "2", discNumber: 2, trackNumber: 1 });
    const disc2b = track({ id: "3", discNumber: 2, trackNumber: 2 });
    const tracks = [disc1, disc2a, disc2b];

    expect(groupAlbumTracksByDisc(tracks)).toEqual([
      { discNumber: 1, tracks: [disc1] },
      { discNumber: 2, tracks: [disc2a, disc2b] },
    ]);
  });
});

/** An album as the library grouping would give it. */
function libraryAlbum(tracks: Track[], overrides: Partial<Album> = {}): Album {
  return {
    key: "OK Computer\0Radiohead",
    title: "OK Computer",
    titleKnown: true,
    artist: "Radiohead",
    artistKnown: true,
    artistKey: "Radiohead",
    year: null,
    artPath: null,
    tracks,
    ...overrides,
  };
}

/** Keys as `get_grouping_keys` returns them for `discMatchTags`. */
function keys(
  albumKey: string,
  albumTitle: string | null,
  artist: string | null,
): [GroupingKeys, GroupingKeys] {
  const artistKeys = (name: string | null): GroupingKeys => ({
    albumKey: `x\0${name ?? "?"}`,
    albumTitle: null,
    albumArtistKey: name ?? "?",
    albumArtist: name,
    performers: [{ key: name ?? "?", name }],
  });
  return [{ ...artistKeys(artist), albumKey, albumTitle }, artistKeys(artist)];
}

const airbag = track({ id: "1", trackNumber: 1, title: "Airbag" });

describe("discMatchTags", () => {
  it("keys the disc's album, then its artist from the first credited track", () => {
    const [album, artist] = discMatchTags(
      disc({
        artist: null,
        tracks: [{ number: 1, title: "x", artist: " Thom " }],
      }),
    );
    expect(album).toEqual({
      album: "OK Computer",
      albumArtist: null,
      artist: " Thom ",
    });
    expect(artist.artist).toBe("Thom");
  });
});

describe("findMatchingLibraryAlbum", () => {
  it("matches an existing album by exact album key", () => {
    const album = libraryAlbum([airbag]);
    expect(
      findMatchingLibraryAlbum(
        [album],
        disc(),
        keys(album.key, "OK Computer", "Radiohead"),
      ),
    ).toBe(album);
  });

  it("matches case-insensitively when disc metadata differs in casing", () => {
    const album = libraryAlbum([airbag]);
    const match = findMatchingLibraryAlbum(
      [album],
      disc({ album: "ok computer", artist: "RADIOHEAD" }),
      keys("ok computer\0RADIOHEAD", "ok computer", "RADIOHEAD"),
    );
    expect(match).toBe(album);
  });

  it("matches a partial import when disc artist metadata is missing", () => {
    const album = libraryAlbum([airbag]);
    const match = findMatchingLibraryAlbum(
      [album],
      disc({ artist: null }),
      keys("OK Computer\0?", "OK Computer", null),
    );
    expect(match).toBe(album);
  });

  it("matches the unknown album only to a disc with no album", () => {
    const unknown = libraryAlbum([airbag], {
      key: "u\0Radiohead",
      title: "Unknown Album",
      titleKnown: false,
    });
    expect(
      findMatchingLibraryAlbum(
        [unknown],
        disc({ album: null }),
        keys("other", null, "Radiohead"),
      ),
    ).toBe(unknown);
    // Translated text in the disc's tags is a real title, not the unknown album.
    expect(
      findMatchingLibraryAlbum(
        [unknown],
        disc({ album: "Unknown Album" }),
        keys("other", "Unknown Album", "Radiohead"),
      ),
    ).toBeUndefined();
  });
});

describe("albumImportMetadata", () => {
  it("reuses album artist metadata when library tracks only have track artist", () => {
    const album = libraryAlbum([
      track({ id: "1", album: "OK Computer", artist: "Radiohead" }),
    ]);
    const metadata = albumImportMetadata(album);
    expect(metadata.album).toBe("OK Computer");
    expect(metadata.albumArtist).toBeNull();
    expect(metadata.defaultTrackArtist).toBe("Radiohead");
  });

  it("leaves the album untagged for the unknown album", () => {
    const album = libraryAlbum([track({ id: "1", album: " " })], {
      title: "Unknown Album",
      titleKnown: false,
    });
    expect(albumImportMetadata(album).album).toBeNull();
  });
});
