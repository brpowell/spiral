import type { Album } from "@/types/album";
import type { CdWriteCapabilities } from "@/types/cd";
import type { CdBurnDiscText, CdBurnState } from "@/types/cdBurn";
import type { Playlist } from "@/types/playlist";
import type { Track } from "@/types/track";

/** Sectors per second of CD audio. */
export const CD_SECTORS_PER_SECOND = 75;

/** Silence before track 1, and before the first track of every later group. */
export const CD_GROUP_PREGAP_SECONDS = 2;

/**
 * What a drive leaves between any two tracks when it can't burn gapless, plus
 * the sectors that a track takes from the gaps around it.
 */
const TRACK_AT_ONCE_GAP_SECONDS = 154 / CD_SECTORS_PER_SECOND;

/** The least a CD track can be. */
const MIN_TRACK_SECONDS = 4;
const MAX_TRACKS = 99;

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

/** Which entry a single drag moved, from the order before and after it. */
export function movedBurnEntryId(
  before: readonly string[],
  after: readonly string[],
): string | null {
  if (before.length !== after.length) return null;
  let first = 0;
  while (first < before.length && before[first] === after[first]) first++;
  if (first === before.length) return null;
  let last = before.length - 1;
  while (last > first && before[last] === after[last]) last--;
  // Moved down: the first changed slot's old entry now sits at the end.
  if (after[last] === before[first]) return before[first];
  // Moved up: the last changed slot's old entry now sits at the start.
  if (after[first] === before[last]) return before[last];
  return null;
}

/**
 * Where a track lands after a drag, from the flat order the drag left.
 * Next to a neighbour from its own group it stays in the group, only moved.
 * Anywhere else it lands right after the track above it (splitting that
 * track's group if it's mid-group), or before everything at the very top.
 */
export function burnDropTargetFromOrder(
  groups: BurnGroup[],
  order: readonly string[],
  entryId: string,
): BurnDropTarget | null {
  const at = order.indexOf(entryId);
  const source = findTrack(groups, entryId);
  if (at < 0 || !source || groups.length === 0) return null;
  const sourceGroup = groups[source.groupIndex];
  const above = at > 0 ? findTrack(groups, order[at - 1]) : null;
  const below = at < order.length - 1 ? findTrack(groups, order[at + 1]) : null;

  if (above?.groupIndex === source.groupIndex) {
    return { groupId: sourceGroup.id, index: above.trackIndex + 1 };
  }
  if (below?.groupIndex === source.groupIndex) {
    return { groupId: sourceGroup.id, index: below.trackIndex };
  }
  if (!above) return { groupId: groups[0].id, index: 0 };
  return {
    groupId: groups[above.groupIndex].id,
    index: above.trackIndex + 1,
  };
}

/** The burn list as track-list rows: one per entry, numbered as on the disc. */
export function burnListRows(groups: BurnGroup[]): Track[] {
  let number = 0;
  return groups.flatMap((group) =>
    group.tracks.map((track) => {
      number++;
      return {
        id: track.entryId,
        title: burnTrackTitle(track),
        artist: burnTrackPerformer(track),
        album: track.album,
        albumArtist: track.albumArtist,
        trackNumber: number,
        totalTracks: null,
        discNumber: null,
        totalDiscs: null,
        year: null,
        genre: null,
        durationSeconds: track.durationSeconds,
        sampleRate: null,
        bitrate: null,
        codec: null,
        filePath: track.filePath,
        artPath: null,
        dateAdded: "",
        playCount: 0,
        lastPlayedAt: null,
        rating: 0,
      } satisfies Track;
    }),
  );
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
 * track of each later group, none between tracks inside a group unless the
 * drive can't leave that out. The writer works out the exact sectors, which
 * never come to more than this for the same track lengths.
 */
export function burnLayout(
  groups: BurnGroup[],
  { gapless = true }: { gapless?: boolean } = {},
): BurnLayout {
  const tracks: BurnLayoutTrack[] = [];
  let position = 0;
  for (const group of groups) {
    group.tracks.forEach((track, index) => {
      if (!gapless) position += TRACK_AT_ONCE_GAP_SECONDS;
      else if (index === 0) position += CD_GROUP_PREGAP_SECONDS;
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

/** Why no disc can hold this list, apart from its length. */
export type BurnListProblem =
  { kind: "tooManyTracks" } | { kind: "trackTooShort"; number: number };

export function burnListProblem(groups: BurnGroup[]): BurnListProblem | null {
  const tracks = groups.flatMap((group) => group.tracks);
  if (tracks.length > MAX_TRACKS) return { kind: "tooManyTracks" };
  const short = tracks.findIndex(
    ({ durationSeconds }) =>
      durationSeconds != null && durationSeconds < MIN_TRACK_SECONDS,
  );
  return short < 0 ? null : { kind: "trackTooShort", number: short + 1 };
}

/** The CD-Text a burn of this list writes; edits win over the defaults. */
export function burnDiscText({
  groups,
  discTitle,
  discPerformer,
}: {
  groups: BurnGroup[];
  discTitle: string | null;
  discPerformer: string | null;
}): CdBurnDiscText {
  const defaults = defaultBurnDiscText(groups);
  return {
    title: discTitle ?? defaults.title ?? "",
    performer: discPerformer ?? defaults.performer ?? "",
    tracks: groups.flatMap((group) =>
      group.tracks.map((track) => ({
        title: burnTrackTitle(track),
        performer: burnTrackPerformer(track) ?? "",
      })),
    ),
  };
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

/** What a burn has to give up on this drive, from what the drive reports. */
export type BurnDowngrade = "none" | "noCdText" | "trackAtOnce";

/** Nothing until the drive has been asked; the writer fills this in. */
export function burnDowngrade(
  capabilities: CdWriteCapabilities | null | undefined,
): BurnDowngrade {
  if (!capabilities) return "none";
  if (!capabilities.sessionAtOnce) return "trackAtOnce";
  if (!capabilities.cdText) return "noCdText";
  return "none";
}

export interface BurnRowProgress {
  /** Still to be written, the one being written included. */
  pendingIds?: ReadonlySet<string>;
  /** Being written right now. */
  activeId: string | null;
  writtenIds?: ReadonlySet<string>;
}

/**
 * How far a burn got through the list, row by row, marked as a rip marks a
 * CD's tracks. Nothing is marked when the list isn't the one being burned, or
 * when the burn didn't make it.
 */
export function burnRowProgress(
  burn: CdBurnState,
  rowIds: string[],
): BurnRowProgress {
  const none: BurnRowProgress = { activeId: null };
  if (rowIds.length !== burn.trackCount || rowIds.length === 0) return none;
  const all = new Set(rowIds);
  const waiting: BurnRowProgress = { pendingIds: all, activeId: null };
  switch (burn.status) {
    case "failed":
    case "cancelled":
      return none;
    case "finished":
      return { activeId: null, writtenIds: all };
    case "needsDisc":
      return waiting;
    case "running":
      break;
  }
  // A test burn writes nothing.
  if (burn.pass === "test") return waiting;
  const { phase } = burn;
  switch (phase.name) {
    case "track": {
      const index = Math.min(
        Math.max((phase.number ?? 1) - 1, 0),
        rowIds.length - 1,
      );
      return {
        pendingIds: new Set(rowIds.slice(index)),
        activeId: rowIds[index],
        writtenIds: index > 0 ? new Set(rowIds.slice(0, index)) : undefined,
      };
    }
    case "leadOut":
    case "finishing":
    case "verifying":
      return { activeId: null, writtenIds: all };
    default:
      return waiting;
  }
}
