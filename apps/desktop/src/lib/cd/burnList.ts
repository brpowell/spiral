import type { Album } from "@/types/album";
import type { Playlist } from "@/types/playlist";
import type { Track } from "@/types/track";

/** Sectors per second of CD audio. */
export const CD_SECTORS_PER_SECOND = 75;

/** Silence before track 1, and before the first track of every later group. */
export const CD_GROUP_PREGAP_SECONDS = 2;

/** One track on the burn list: a snapshot of the library track, plus CD-Text edits. */
export interface BurnTrack {
  /** Unique on the list; the same library track may be added twice. */
  entryId: string;
  trackId: string;
  filePath: string;
  title: string;
  artist: string | null;
  album: string | null;
  albumArtist: string | null;
  durationSeconds: number | null;
  /** CD-Text title for this burn only; null keeps {@link title}. */
  cdTextTitle: string | null;
  /** CD-Text performer for this burn only; null keeps {@link artist}. */
  cdTextPerformer: string | null;
}

/** Where a group came from: decides its header and the disc's default CD-Text. */
export type BurnGroupKind = "album" | "playlist" | "track";

/**
 * Tracks burned back to back with no gap between them. An album or playlist
 * added whole is one group; a single track is a group of its own.
 */
export interface BurnGroup {
  id: string;
  kind: BurnGroupKind;
  /** The album or playlist title; for a single track, its album. */
  title: string | null;
  /** The album artist; none for a playlist. */
  performer: string | null;
  tracks: BurnTrack[];
}

/** Where a dragged track lands: before `index` in group `groupId`. */
export interface BurnDropTarget {
  groupId: string;
  index: number;
}

export interface BurnGroupSource {
  kind: BurnGroupKind;
  title: string | null;
  performer: string | null;
  tracks: Track[];
}

type IdFactory = () => string;

const defaultId: IdFactory = () => crypto.randomUUID();

export function burnTrackFromTrack(
  track: Track,
  newId: IdFactory = defaultId,
): BurnTrack {
  return {
    entryId: newId(),
    trackId: track.id,
    filePath: track.filePath,
    title: track.title,
    artist: track.artist,
    album: track.album,
    albumArtist: track.albumArtist,
    durationSeconds: track.durationSeconds,
    cdTextTitle: null,
    cdTextPerformer: null,
  };
}

/** A new group from an album, a playlist or one track; null when it has no tracks. */
export function burnGroupFromSource(
  source: BurnGroupSource,
  newId: IdFactory = defaultId,
): BurnGroup | null {
  if (source.tracks.length === 0) return null;
  return {
    id: newId(),
    kind: source.kind,
    title: source.title,
    performer: source.performer,
    tracks: source.tracks.map((track) => burnTrackFromTrack(track, newId)),
  };
}

/** One group per track, each keeping the track's album as its title. */
export function burnGroupsFromTracks(
  tracks: Track[],
  newId: IdFactory = defaultId,
): BurnGroup[] {
  return tracks.map((track) => ({
    id: newId(),
    kind: "track",
    title: track.album,
    performer: track.albumArtist ?? track.artist,
    tracks: [burnTrackFromTrack(track, newId)],
  }));
}

function findTrack(
  groups: BurnGroup[],
  entryId: string,
): { groupIndex: number; trackIndex: number } | null {
  for (let groupIndex = 0; groupIndex < groups.length; groupIndex++) {
    const trackIndex = groups[groupIndex].tracks.findIndex(
      (track) => track.entryId === entryId,
    );
    if (trackIndex >= 0) return { groupIndex, trackIndex };
  }
  return null;
}

/** Drop a track; a group left empty goes too. Other groups stay whole. */
export function removeBurnTrack(
  groups: BurnGroup[],
  entryId: string,
): BurnGroup[] {
  const found = findTrack(groups, entryId);
  if (!found) return groups;
  return groups.flatMap((group, groupIndex) => {
    if (groupIndex !== found.groupIndex) return [group];
    const tracks = group.tracks.filter((track) => track.entryId !== entryId);
    return tracks.length > 0 ? [{ ...group, tracks }] : [];
  });
}

/**
 * Split a group before `index`: two groups that keep the group's title, with
 * a pregap between them. Empty halves are left out.
 */
function splitGroup(
  group: BurnGroup,
  index: number,
  newId: IdFactory,
): BurnGroup[] {
  const before = group.tracks.slice(0, index);
  const after = group.tracks.slice(index);
  const parts: BurnGroup[] = [];
  if (before.length > 0) parts.push({ ...group, tracks: before });
  if (after.length > 0) {
    parts.push({
      ...group,
      id: before.length > 0 ? newId() : group.id,
      tracks: after,
    });
  }
  return parts;
}

/**
 * Move a track. Inside its own group it only changes places. Dropped
 * anywhere else it leaves the group, which splits where it was, and becomes
 * a group of its own; dropped inside another group, that group splits around
 * it.
 */
export function moveBurnTrack(
  groups: BurnGroup[],
  entryId: string,
  target: BurnDropTarget,
  newId: IdFactory = defaultId,
): BurnGroup[] {
  const found = findTrack(groups, entryId);
  if (!found) return groups;
  const source = groups[found.groupIndex];
  const moving = source.tracks[found.trackIndex];

  if (target.groupId === source.id) {
    const tracks = [...source.tracks];
    tracks.splice(found.trackIndex, 1);
    // `index` counts slots in the group as it was, with the track still in it.
    const to =
      target.index > found.trackIndex ? target.index - 1 : target.index;
    tracks.splice(Math.max(0, Math.min(to, tracks.length)), 0, moving);
    return groups.map((group, index) =>
      index === found.groupIndex ? { ...group, tracks } : group,
    );
  }

  if (!groups.some((group) => group.id === target.groupId)) return groups;

  const standalone: BurnGroup = {
    id: newId(),
    kind: "track",
    title: moving.album,
    performer: moving.albumArtist ?? moving.artist,
    tracks: [moving],
  };

  return groups.flatMap((group, groupIndex) => {
    if (groupIndex === found.groupIndex) {
      // Splits where the track was; the halves can no longer play gapless.
      const remaining = { ...group, tracks: [...group.tracks] };
      remaining.tracks.splice(found.trackIndex, 1);
      return splitGroup(remaining, found.trackIndex, newId);
    }
    if (group.id === target.groupId) {
      const at = Math.max(0, Math.min(target.index, group.tracks.length));
      const [before, after] = [
        group.tracks.slice(0, at),
        group.tracks.slice(at),
      ];
      const parts: BurnGroup[] = [];
      if (before.length > 0) parts.push({ ...group, tracks: before });
      parts.push(standalone);
      if (after.length > 0) {
        parts.push({
          ...group,
          id: before.length > 0 ? newId() : group.id,
          tracks: after,
        });
      }
      return parts;
    }
    return [group];
  });
}

/** One row in the flat list the burn view sorts: a group header or a track. */
export type BurnRowId = `group:${string}` | `track:${string}`;

export function burnGroupRowId(groupId: string): BurnRowId {
  return `group:${groupId}`;
}

export function burnTrackRowId(entryId: string): BurnRowId {
  return `track:${entryId}`;
}

/** Groups of two or more tracks get a header row; a lone track doesn't. */
export function burnGroupHasHeader(group: BurnGroup): boolean {
  return group.tracks.length > 1;
}

/** The rows the burn view shows, in order. */
export function burnRowIds(groups: BurnGroup[]): BurnRowId[] {
  return groups.flatMap((group) => [
    ...(burnGroupHasHeader(group) ? [burnGroupRowId(group.id)] : []),
    ...group.tracks.map((track) => burnTrackRowId(track.entryId)),
  ]);
}

/**
 * Where a track lands after a drag, from the row order the drag left: right
 * after the row above it. At the very top it goes before the first group.
 */
export function burnDropTargetFromRows(
  groups: BurnGroup[],
  rows: BurnRowId[],
  entryId: string,
): BurnDropTarget | null {
  const at = rows.indexOf(burnTrackRowId(entryId));
  if (at < 0 || groups.length === 0) return null;
  const above = at > 0 ? rows[at - 1] : null;
  if (above == null) return { groupId: groups[0].id, index: 0 };
  if (above.startsWith("group:")) {
    return { groupId: above.slice("group:".length), index: 0 };
  }
  const aboveEntryId = above.slice("track:".length);
  const found = findTrack(groups, aboveEntryId);
  if (!found) return null;
  return {
    groupId: groups[found.groupIndex].id,
    index: found.trackIndex + 1,
  };
}

export function updateBurnTrack(
  groups: BurnGroup[],
  entryId: string,
  patch: Partial<Pick<BurnTrack, "cdTextTitle" | "cdTextPerformer">>,
): BurnGroup[] {
  const found = findTrack(groups, entryId);
  if (!found) return groups;
  return groups.map((group, groupIndex) =>
    groupIndex === found.groupIndex
      ? {
          ...group,
          tracks: group.tracks.map((track) =>
            track.entryId === entryId ? { ...track, ...patch } : track,
          ),
        }
      : group,
  );
}

/** The CD-Text title a track burns with. */
export function burnTrackTitle(track: BurnTrack): string {
  return track.cdTextTitle ?? track.title;
}

/** The CD-Text performer a track burns with. */
export function burnTrackPerformer(track: BurnTrack): string | null {
  return track.cdTextPerformer ?? track.artist;
}

/** Disc CD-Text defaults: the first group's album and artist. */
export function defaultBurnDiscText(groups: BurnGroup[]): {
  title: string | null;
  performer: string | null;
} {
  const first = groups[0];
  return { title: first?.title ?? null, performer: first?.performer ?? null };
}

export interface BurnLayoutTrack {
  entryId: string;
  /** 1-based position on the disc. */
  number: number;
  /** Where the track's audio starts on the disc, in seconds. */
  startSeconds: number;
  durationSeconds: number;
}

export interface BurnLayout {
  tracks: BurnLayoutTrack[];
  /** Pregaps plus every track. */
  totalSeconds: number;
}

/**
 * An estimate of the disc layout: 2 s before track 1 and before the first
 * track of each later group, none between tracks inside a group. The writer
 * works out the exact sectors.
 */
export function burnLayout(groups: BurnGroup[]): BurnLayout {
  const tracks: BurnLayoutTrack[] = [];
  let position = 0;
  for (const group of groups) {
    group.tracks.forEach((track, index) => {
      if (index === 0) position += CD_GROUP_PREGAP_SECONDS;
      const durationSeconds = Math.max(0, track.durationSeconds ?? 0);
      tracks.push({
        entryId: track.entryId,
        number: tracks.length + 1,
        startSeconds: position,
        durationSeconds,
      });
      position += durationSeconds;
    });
  }
  return { tracks, totalSeconds: position };
}

/** Whether the list fits the free space; true while the space is unknown. */
export function burnListFits(
  totalSeconds: number,
  freeSectors: number | null | undefined,
): boolean {
  if (freeSectors == null || freeSectors <= 0) return true;
  return Math.ceil(totalSeconds * CD_SECTORS_PER_SECOND) <= freeSectors;
}

export function burnTrackCount(groups: BurnGroup[]): number {
  return groups.reduce((count, group) => count + group.tracks.length, 0);
}

/** An album added whole: its tracks in album order, its title and artist when known. */
export function albumBurnSource(album: Album): BurnGroupSource {
  return {
    kind: "album",
    title: album.titleKnown ? album.title : null,
    performer: album.artistKnown ? album.artist : null,
    tracks: album.tracks,
  };
}

/** A playlist added whole, in playlist order. Playlists have no performer. */
export function playlistBurnSource(
  playlist: Playlist,
  tracks: Track[],
): BurnGroupSource {
  return { kind: "playlist", title: playlist.title, performer: null, tracks };
}
