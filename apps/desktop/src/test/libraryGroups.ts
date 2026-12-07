import {
  buildLibraryGroups,
  type LibraryGroups,
} from "@/lib/grouping/libraryGroups";
import type { LibraryGroupingPayload } from "@/types/grouping";
import type { Track } from "@/types/track";

/** An album as a test states it: keys are given, never derived. */
export interface TestAlbum {
  key: string;
  /** null: the unknown album. */
  title: string | null;
  /** null: the unknown artist. Defaults to "A". */
  artist?: string | null;
  artistKey?: string;
  year?: number | null;
  /** In album order. */
  tracks: Track[];
  /** The track whose art shows for the album. */
  artTrack?: Track;
}

/** An artist as a test states it. */
export interface TestArtist {
  key: string;
  name?: string | null;
  tracks: Track[];
}

/**
 * Library groups as `get_library_grouping` would return them for the given
 * albums and artists, joined with their tracks. Performers default to one
 * per discography artist.
 */
export function testGroups({
  albums,
  discography,
  performers,
}: {
  albums: TestAlbum[];
  discography?: TestArtist[];
  performers?: TestArtist[];
}): LibraryGroups {
  const library = albums.flatMap((album) => album.tracks);
  const index = new Map(library.map((track, i) => [track.id, i]));
  const at = (tracks: Track[]) => tracks.map((track) => index.get(track.id)!);
  const disco =
    discography ??
    [
      ...new Map(
        albums.map((album) => [album.artistKey ?? album.artist ?? "A", album]),
      ),
    ].map(([key]) => ({
      key,
      tracks: albums
        .filter((album) => (album.artistKey ?? album.artist ?? "A") === key)
        .flatMap((album) => album.tracks),
    }));
  const perf = performers ?? disco;
  const toPayload = (artist: TestArtist) => ({
    key: artist.key,
    name: artist.name === undefined ? artist.key : artist.name,
    tracks: at(artist.tracks),
  });

  const payload: LibraryGroupingPayload = {
    rulesVersion: 1,
    trackIds: library.map((track) => track.id),
    albums: albums.map((album) => ({
      key: album.key,
      title: album.title,
      artist: album.artist === undefined ? "A" : album.artist,
      artistKey: album.artistKey ?? album.artist ?? "A",
      year: album.year ?? null,
      artTrack: album.artTrack ? index.get(album.artTrack.id)! : null,
      tracks: at(album.tracks),
    })),
    discography: disco.map(toPayload),
    performers: perf.map(toPayload),
    trackAlbums: library.map((track) =>
      albums.findIndex((album) => album.tracks.includes(track)),
    ),
    trackPerformers: library.map((track) =>
      perf.flatMap((artist, i) => (artist.tracks.includes(track) ? [i] : [])),
    ),
  };
  return buildLibraryGroups(payload, library);
}
