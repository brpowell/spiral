import type { CdDisc, CdDiscCdText, CdTrack, DiscTocTrack } from "@/types/cd";
import { mbidFieldsFrom, type Track, type TrackListId } from "@/types/track";
import { t } from "@/lib/i18n/i18n";
import { isBlankDisc } from "./cdDiscState";

const PLACEHOLDER_TRACK_TITLE = /^Track \d+$/;

export function discNeedsCdText(disc: CdDisc): boolean {
  return disc.tracks.some((track) => PLACEHOLDER_TRACK_TITLE.test(track.title));
}

/** A tag, so it isn't translated: the same in every library. */
const VARIOUS_ARTISTS = "Various Artists";

/**
 * The artist of a disc that only names its tracks' artists. Without one, a mix
 * would be imported as an album for each of them.
 */
function artistFromTracks(tracks: CdTrack[]): string | null {
  const artists = new Set(tracks.map((track) => track.artist?.trim() || null));
  const [first] = artists;
  if (artists.size > 1) return VARIOUS_ARTISTS;
  return first ?? null;
}

export function mergeCdTextIntoDisc(
  disc: CdDisc,
  cdText: CdDiscCdText,
): CdDisc {
  const titleByNumber = new Map(
    cdText.trackTitles.map((entry) => [entry.number, entry.title]),
  );
  const artistByNumber = new Map(
    cdText.trackArtists.map((entry) => [entry.number, entry.artist]),
  );
  const album = cdText.album?.trim() ? cdText.album : disc.album;
  const artist = cdText.artist?.trim() ? cdText.artist : disc.artist;

  const tracks = disc.tracks.map((track) => ({
    ...track,
    title: titleByNumber.get(track.number) ?? track.title,
    artist:
      artistByNumber.get(track.number)?.trim() || (artist ?? track.artist),
  }));

  return {
    ...disc,
    album,
    artist: artist?.trim() ? artist : artistFromTracks(tracks),
    tracks,
  };
}

/**
 * CD rows get synthetic `cd:<track number>` ids, disjoint from library ids (UUIDs) and
 * pending-import ids (`pending:<n>`).
 */
const CD_TRACK_LIST_ID_PREFIX = "cd:";

/** Synthetic track list id for a CD row (scoped to the disc view and its queue). */
export function cdTrackListId(trackNumber: number): TrackListId {
  return `${CD_TRACK_LIST_ID_PREFIX}${trackNumber}`;
}

export function isCdTrackListId(id: TrackListId): boolean {
  return id.startsWith(CD_TRACK_LIST_ID_PREFIX);
}

export function cdTrackNumberFromListId(id: TrackListId): number {
  return Number(id.slice(CD_TRACK_LIST_ID_PREFIX.length));
}

export function cdTracksForList(disc: CdDisc): Track[] {
  return disc.tracks.map((track) => cdTrackToListRow(track, disc));
}

function cdTrackToListRow(track: CdTrack, disc: CdDisc): Track {
  const artist =
    track.artist?.trim() || disc.artist?.trim() || t("common:unknownArtist");
  return {
    id: cdTrackListId(track.number),
    title: track.title,
    artist,
    album: disc.album ?? null,
    albumArtist: disc.artist?.trim() || artist,
    trackNumber: track.number,
    totalTracks: disc.tracks.length,
    discNumber: 1,
    totalDiscs: 1,
    year: disc.year ?? null,
    genre: disc.genre ?? null,
    durationSeconds: track.durationSeconds ?? null,
    sampleRate: null,
    bitrate: null,
    codec: null,
    filePath: "",
    artPath: null,
    dateAdded: "",
    playCount: 0,
    lastPlayedAt: null,
    rating: track.rating ?? 0,
    ...mbidFieldsFrom({
      recordingMbid: track.recordingMbid,
      releaseMbid: disc.releaseMbid,
      artistMbids: track.artistMbids,
      albumArtistMbids: disc.albumArtistMbids,
    }),
  };
}

/** Attach cached CD hero art to synthetic list rows for playback and now-playing UI. */
export function applyArtPathToCdTracks(
  tracks: Track[],
  artPath: string | null,
): Track[] {
  return tracks.map((track) =>
    track.artPath === artPath ? track : { ...track, artPath },
  );
}

export function albumTotalDurationSecondsFromCd(tracks: CdTrack[]): number {
  return tracks.reduce(
    (total, track) => total + (track.durationSeconds ?? 0),
    0,
  );
}

export function cdDiscTitle(disc: CdDisc): string {
  if (isBlankDisc(disc)) return t("library:cd.blank.title");
  if (disc.album?.trim()) return disc.album.trim();
  if (disc.artist?.trim()) return disc.artist.trim();
  return t("common:unknownDisc");
}

export function cdSidebarDiscLabel(disc: CdDisc | null | undefined): string {
  if (disc == null) return t("common:unknownDisc");
  return cdDiscTitle(disc);
}

/** Wait for CD-Text when the fast disc read has no album/artist yet. */
export function isCdSidebarDiscReady(
  disc: CdDisc | null | undefined,
  cdTextAttempted: boolean,
): boolean {
  if (disc === undefined) return false;
  if (disc == null) return true;
  if (disc.album?.trim() || disc.artist?.trim()) return true;
  if (discNeedsCdText(disc)) return cdTextAttempted;
  return true;
}

export function discTocTracks(disc: CdDisc): DiscTocTrack[] {
  return disc.tracks.flatMap((track) => {
    if (track.durationSeconds == null) return [];
    return [{ number: track.number, durationSeconds: track.durationSeconds }];
  });
}
