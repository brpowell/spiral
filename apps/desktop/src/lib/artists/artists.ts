import type { LibraryGroups } from "@/lib/grouping/libraryGroups";
import { t } from "@/lib/i18n/i18n";
import type { Album } from "@/types/album";
import type { Artist } from "@/types/artist";
import type { Track } from "@/types/track";

// Artists are grouped in Rust (`spiral-grouping`); see `@/lib/grouping/libraryGroups`.

export type ArtistBrowseMode = "discography" | "performers";

export const ARTIST_BROWSE_MODES: {
  value: ArtistBrowseMode;
  label: string;
  description: string;
}[] = [
  {
    value: "discography",
    label: t("library:artistBrowse.discography.label"),
    description: t("library:artistBrowse.discography.description"),
  },
  {
    value: "performers",
    label: t("library:artistBrowse.performers.label"),
    description: t("library:artistBrowse.performers.description"),
  },
];

/** The artists of a browse mode, sorted for display. */
export function artistsForMode(
  groups: LibraryGroups,
  mode: ArtistBrowseMode,
): Artist[] {
  return mode === "performers" ? groups.performers : groups.discography;
}

/** An artist of a browse mode by key. */
export function artistByKey(
  groups: LibraryGroups,
  mode: ArtistBrowseMode,
  key: string,
): Artist | undefined {
  return (
    mode === "performers" ? groups.performersByKey : groups.discographyByKey
  ).get(key);
}

function trackIdSet(artist: Artist): Set<string> {
  return new Set(artist.tracks.map((track) => track.id));
}

/**
 * The artist's albums: in discography mode the albums whose album artist is
 * the artist, in performers mode every album with a track crediting them.
 */
export function albumsForArtist(
  albums: Album[],
  artist: Artist,
  mode: ArtistBrowseMode,
): Album[] {
  if (mode === "discography") {
    return albums.filter((a) => a.artistKey === artist.key);
  }
  const credited = trackIdSet(artist);
  return albums.filter((a) => a.tracks.some((t) => credited.has(t.id)));
}

/** Tracks on the album credited to this artist for the given browse mode. */
export function artistTrackCountOnAlbum(
  album: Album,
  artist: Artist,
  mode: ArtistBrowseMode,
): number {
  if (mode === "discography") {
    return album.artistKey === artist.key ? album.tracks.length : 0;
  }
  const credited = trackIdSet(artist);
  return album.tracks.filter((t) => credited.has(t.id)).length;
}

export function artistTotalDurationSeconds(tracks: Track[]): number {
  return tracks.reduce((sum, t) => sum + (t.durationSeconds ?? 0), 0);
}
