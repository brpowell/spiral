import type { TrackId } from "./track";

/**
 * The library's albums and artists as `get_library_grouping` returns them,
 * grouped by the shared `spiral-grouping` crate. Tracks are indexes into
 * `trackIds`. A display field is `null` where the crate's key part is the
 * unknown placeholder: show translated text for it.
 */
export interface LibraryGroupingPayload {
  rulesVersion: number;
  trackIds: TrackId[];
  /** Sorted by key. */
  albums: AlbumGroupPayload[];
  /** Artists in discography mode, sorted by key. */
  discography: ArtistGroupPayload[];
  /** Artists in performers mode, sorted by key. */
  performers: ArtistGroupPayload[];
  /** Per track: its album's index in `albums`. */
  trackAlbums: number[];
  /** Per track: indexes into `performers`, in credit order. */
  trackPerformers: number[][];
}

export interface AlbumGroupPayload {
  key: string;
  title: string | null;
  artist: string | null;
  /** The album's discography artist key (the unknown placeholder included). */
  artistKey: string;
  year: number | null;
  /** The first track, in album order, linking the album's front pick. */
  artTrack: number | null;
  /** In album order (disc, track number, title by code point). */
  tracks: number[];
}

export interface ArtistGroupPayload {
  key: string;
  name: string | null;
  /** In library order. */
  tracks: number[];
}

/** Tags that are not a library track yet, for `get_grouping_keys`. */
export interface GroupingTags {
  title?: string | null;
  artist: string | null;
  album: string | null;
  albumArtist: string | null;
}

/** The grouping keys of one set of {@link GroupingTags}. */
export interface GroupingKeys {
  albumKey: string;
  /** `null` when the album is unknown. */
  albumTitle: string | null;
  albumArtistKey: string;
  /** `null` when the album artist is unknown. */
  albumArtist: string | null;
  /** Performers in credit order; never empty. */
  performers: { key: string; name: string | null }[];
}
