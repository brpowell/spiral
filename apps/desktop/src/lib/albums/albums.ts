import { compareLocalized } from "@/lib/i18n/appLocale";
import type { Album } from "@/types/album";
import type { CdDisc } from "@/types/cd";
import type { GroupingKeys, GroupingTags } from "@/types/grouping";
import type { Track } from "@/types/track";

// Albums are grouped in Rust (`spiral-grouping`); see `@/lib/grouping/libraryGroups`.
// This module only holds display helpers and CD-import matching.

export function albumTotalDurationSeconds(tracks: Track[]): number {
  return tracks.reduce((sum, t) => sum + (t.durationSeconds ?? 0), 0);
}

interface AlbumDiscGroup {
  discNumber: number;
  tracks: Track[];
}

/** Split album tracks into disc groups, preserving track order within each disc. */
export function groupAlbumTracksByDisc(tracks: Track[]): AlbumDiscGroup[] {
  const groups = new Map<number, Track[]>();

  for (const track of tracks) {
    const discNumber = track.discNumber ?? 1;
    const list = groups.get(discNumber);
    if (list) list.push(track);
    else groups.set(discNumber, [track]);
  }

  return [...groups.entries()]
    .sort(([a], [b]) => a - b)
    .map(([discNumber, discTracks]) => ({ discNumber, tracks: discTracks }));
}

function titlesEqual(a: string, b: string): boolean {
  return compareLocalized(a, b) === 0;
}

function discArtistForMatch(disc: CdDisc): string | null {
  const fromDisc = disc.artist?.trim();
  if (fromDisc) return fromDisc;
  for (const track of disc.tracks) {
    const artist = track.artist?.trim();
    if (artist) return artist;
  }
  return null;
}

/**
 * The tags to key with `get_grouping_keys` before matching a disc: the
 * album the disc's tracks would make, then its artist for a looser match.
 */
export function discMatchTags(disc: CdDisc): [GroupingTags, GroupingTags] {
  return [
    {
      album: disc.album ?? null,
      albumArtist: disc.artist ?? null,
      artist: disc.tracks[0]?.artist ?? disc.artist ?? null,
    },
    { album: null, albumArtist: null, artist: discArtistForMatch(disc) },
  ];
}

function albumSharesDiscTrack(album: Album, disc: CdDisc): boolean {
  const discByNumber = new Map(
    disc.tracks.map((track) => [track.number, track.title?.trim() ?? ""]),
  );
  for (const track of album.tracks) {
    if (track.trackNumber == null) continue;
    const discTitle = discByNumber.get(track.trackNumber);
    if (discTitle == null) continue;
    if (titlesEqual(track.title, discTitle)) return true;
  }
  return false;
}

/**
 * Match a loaded disc to an existing library album for metadata reuse on
 * import. `keys` are the grouping keys of {@link discMatchTags}: the album
 * key must match exactly, or the title (unknown matching unknown) must match
 * case-insensitively along with the artist or a track.
 */
export function findMatchingLibraryAlbum(
  albums: Album[],
  disc: CdDisc,
  keys: [GroupingKeys, GroupingKeys],
): Album | undefined {
  if (albums.length === 0) return undefined;
  const [albumKeys, artistKeys] = keys;

  const exact = albums.find((album) => album.key === albumKeys.albumKey);
  if (exact) return exact;

  const discTitle = albumKeys.albumTitle;
  const discArtist = artistKeys.albumArtist;
  return albums.find((album) => {
    const titleMatches =
      discTitle == null
        ? !album.titleKnown
        : album.titleKnown && titlesEqual(album.title, discTitle);
    if (!titleMatches) return false;
    const artistMatches =
      discArtist == null
        ? !album.artistKnown
        : album.artistKnown && titlesEqual(album.artist, discArtist);
    return artistMatches || albumSharesDiscTrack(album, disc);
  });
}

export interface AlbumImportMetadata {
  /** Null for the unknown album: imports stay untagged to join it. */
  album: string | null;
  albumArtist: string | null;
  defaultTrackArtist: string | null;
  year: number | null;
  genre: string | null;
  artPath: string | null;
}

/** Canonical album fields from library tracks so imports group with the existing album. */
export function albumImportMetadata(album: Album): AlbumImportMetadata {
  const rep =
    album.tracks.find((track) => track.albumArtist?.trim()) ??
    album.tracks.find((track) => track.artist?.trim()) ??
    album.tracks[0];

  return {
    album: rep?.album?.trim() || (album.titleKnown ? album.title : null),
    albumArtist: rep?.albumArtist?.trim() ?? null,
    defaultTrackArtist: rep?.artist?.trim() ?? null,
    year: album.year,
    genre:
      album.tracks.find((track) => track.genre?.trim())?.genre?.trim() ?? null,
    artPath: album.artPath,
  };
}
