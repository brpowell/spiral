import { compareLocalized } from "@/lib/i18n/appLocale";
import { t } from "@/lib/i18n/i18n";
import type { Album } from "@/types/album";
import type { Artist } from "@/types/artist";
import type {
  ArtistGroupPayload,
  GroupingKeys,
  LibraryGroupingPayload,
} from "@/types/grouping";
import type { Track, TrackId, TrackListId } from "@/types/track";

/**
 * Albums and artists for the UI. The grouping itself (keys, membership,
 * album order, year and front pick) comes from Rust (`spiral-grouping`, via
 * `get_library_grouping`); this only joins it with the tracks the app holds,
 * translates the unknown placeholders and sorts for display.
 */

/** A library track's grouping keys. */
export interface TrackGroupKeys {
  albumKey: string;
  /** False when the track has no album tag (the unknown album). */
  albumKnown: boolean;
  /** The discography artist key. */
  albumArtistKey: string;
  /** False when the album artist is unknown. */
  albumArtistKnown: boolean;
  /** Performer keys and display names, in credit order. */
  performers: { key: string; name: string; known: boolean }[];
}

export interface LibraryGroups {
  /** Sorted by title for display. */
  albums: Album[];
  /** Discography-mode artists, sorted by name for display. */
  discography: Artist[];
  /** Performers-mode artists, sorted by name for display. */
  performers: Artist[];
  albumsByKey: ReadonlyMap<string, Album>;
  discographyByKey: ReadonlyMap<string, Artist>;
  performersByKey: ReadonlyMap<string, Artist>;
  trackKeys: ReadonlyMap<TrackId, TrackGroupKeys>;
}

export const EMPTY_LIBRARY_GROUPS: LibraryGroups = {
  albums: [],
  discography: [],
  performers: [],
  albumsByKey: new Map(),
  discographyByKey: new Map(),
  performersByKey: new Map(),
  trackKeys: new Map(),
};

export function unknownAlbumTitle(): string {
  return t("common:unknownAlbum");
}

export function unknownArtistName(): string {
  return t("common:unknownArtist");
}

/**
 * Rust orders an album's tracks by disc and track number, then title by code
 * point. As the crate asks, re-sort each run of tracks with the same disc and
 * track number by the localized title comparison.
 */
function collateEqualPositions(tracks: Track[]): Track[] {
  const out: Track[] = [];
  let run: Track[] = [];
  const samePosition = (a: Track, b: Track) =>
    (a.discNumber ?? 1) === (b.discNumber ?? 1) &&
    a.trackNumber === b.trackNumber;
  const flush = () => {
    if (run.length > 1) run.sort((a, b) => compareLocalized(a.title, b.title));
    out.push(...run);
    run = [];
  };
  for (const track of tracks) {
    if (run.length > 0 && !samePosition(run[0], track)) flush();
    run.push(track);
  }
  flush();
  return out;
}

function resolveTracks(
  indexes: number[],
  trackIds: TrackId[],
  byId: ReadonlyMap<TrackListId, Track>,
): Track[] {
  const tracks: Track[] = [];
  for (const index of indexes) {
    const track = byId.get(trackIds[index]);
    if (track) tracks.push(track);
  }
  return tracks;
}

/**
 * An artist's tracks for display and "Play all": album by album (by title,
 * so same-titled albums stay apart by key), then disc, track number and title.
 * Rust returns them in library order, which keeps neither discs nor albums
 * together.
 */
function sortArtistTracks(
  tracks: Track[],
  albumOf: (track: Track) => Album | undefined,
): Track[] {
  const position = (n: number | null | undefined) =>
    n ?? Number.MAX_SAFE_INTEGER;
  return [...tracks].sort((a, b) => {
    const albumA = albumOf(a);
    const albumB = albumOf(b);
    return (
      compareLocalized(albumA?.title ?? "", albumB?.title ?? "") ||
      (albumA?.key ?? "").localeCompare(albumB?.key ?? "") ||
      (a.discNumber ?? 1) - (b.discNumber ?? 1) ||
      position(a.trackNumber) - position(b.trackNumber) ||
      compareLocalized(a.title, b.title)
    );
  });
}

function buildArtists(
  groups: ArtistGroupPayload[],
  trackIds: TrackId[],
  byId: ReadonlyMap<TrackListId, Track>,
  albumOf: (track: Track) => Album | undefined,
): Artist[] {
  return groups.map((group) => ({
    key: group.key,
    name: group.name ?? unknownArtistName(),
    known: group.name != null,
    // Artist portraits are applied separately (applyArtistImages); an artist
    // without one shows the placeholder, never album art.
    artPath: null,
    tracks: sortArtistTracks(
      resolveTracks(group.tracks, trackIds, byId),
      albumOf,
    ),
  }));
}

function byKey<T extends { key: string }>(items: T[]): Map<string, T> {
  return new Map(items.map((item) => [item.key, item]));
}

function sortedBy<T>(items: T[], name: (item: T) => string): T[] {
  return [...items].sort((a, b) => compareLocalized(name(a), name(b)));
}

/**
 * Join Rust's grouping with the library's tracks. Tracks the payload names
 * but the library no longer has are left out; groups left empty stay (the
 * next payload drops them).
 */
export function buildLibraryGroups(
  payload: LibraryGroupingPayload | null,
  library: Track[],
): LibraryGroups {
  if (payload == null) return EMPTY_LIBRARY_GROUPS;
  const byId = new Map<TrackListId, Track>();
  for (const track of library) byId.set(track.id, track);
  const { trackIds } = payload;

  const albums: Album[] = payload.albums.map((group) => {
    const tracks = collateEqualPositions(
      resolveTracks(group.tracks, trackIds, byId),
    );
    const artTrack =
      group.artTrack != null ? byId.get(trackIds[group.artTrack]) : undefined;
    return {
      key: group.key,
      title: group.title ?? unknownAlbumTitle(),
      titleKnown: group.title != null,
      artist: group.artist ?? unknownArtistName(),
      artistKnown: group.artist != null,
      artistKey: group.artistKey,
      year: group.year,
      artPath: artTrack?.artPath ?? null,
      tracks,
    };
  });
  const albumByTrack = new Map<TrackListId, Album>();
  trackIds.forEach((id, index) => {
    const album = albums[payload.trackAlbums[index]];
    if (album) albumByTrack.set(id, album);
  });
  const albumOf = (track: Track) => albumByTrack.get(track.id);
  const discography = buildArtists(
    payload.discography,
    trackIds,
    byId,
    albumOf,
  );
  const performers = buildArtists(payload.performers, trackIds, byId, albumOf);

  const trackKeys = new Map<TrackId, TrackGroupKeys>();
  trackIds.forEach((id, index) => {
    const album = payload.albums[payload.trackAlbums[index]];
    if (!album) return;
    trackKeys.set(id, {
      albumKey: album.key,
      albumKnown: album.title != null,
      albumArtistKey: album.artistKey,
      albumArtistKnown: album.artist != null,
      performers: (payload.trackPerformers[index] ?? []).map((i) => {
        const artist = performers[i];
        return { key: artist.key, name: artist.name, known: artist.known };
      }),
    });
  });

  return {
    albums: sortedBy(albums, (album) => album.title),
    discography: sortedBy(discography, (artist) => artist.name),
    performers: sortedBy(performers, (artist) => artist.name),
    albumsByKey: byKey(albums),
    discographyByKey: byKey(discography),
    performersByKey: byKey(performers),
    trackKeys,
  };
}

/** Keys from `get_grouping_keys`, for tags that are not library tracks. */
export function trackGroupKeysFromTags(keys: GroupingKeys): TrackGroupKeys {
  return {
    albumKey: keys.albumKey,
    albumKnown: keys.albumTitle != null,
    albumArtistKey: keys.albumArtistKey,
    albumArtistKnown: keys.albumArtist != null,
    performers: keys.performers.map((p) => ({
      key: p.key,
      name: p.name ?? unknownArtistName(),
      known: p.name != null,
    })),
  };
}

/** A library track's album key, or null for a track the grouping lacks. */
export function albumKeyForTrack(
  groups: LibraryGroups,
  trackId: TrackListId,
): string | null {
  return groups.trackKeys.get(trackId)?.albumKey ?? null;
}

/** A library track's album, or undefined for a track the grouping lacks. */
export function albumForTrack(
  groups: LibraryGroups,
  trackId: TrackListId,
): Album | undefined {
  const key = albumKeyForTrack(groups, trackId);
  return key != null ? groups.albumsByKey.get(key) : undefined;
}

/** Whether every track is in the same album (true for none or one). */
export function tracksShareAlbum(
  groups: LibraryGroups,
  tracks: Track[],
): boolean {
  if (tracks.length <= 1) return true;
  const key = albumKeyForTrack(groups, tracks[0].id);
  return (
    key != null &&
    tracks.every((track) => albumKeyForTrack(groups, track.id) === key)
  );
}
