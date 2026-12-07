import type { TrackMetadataUpdate } from "@/types/metadata";
import type { MusicBrainzTrackSlot } from "@/types/musicbrainz";
import { mbidFieldsFrom, type Track } from "@/types/track";
import { t } from "@/lib/i18n/i18n";
import { getGroupingKeys } from "@/lib/tauri";
import { matchRecordingMbid } from "@/lib/musicbrainz/musicBrainzReleaseRecordings";
import {
  isTrackEditorFieldMixed,
  sharedString,
  type TrackEditorFormField,
} from "@/lib/tracks/trackMetadataForm";

export interface AlbumEditorForm {
  title: string;
  artist: string;
  year: string;
  genre: string;
  /** MusicBrainz release UUID. */
  releaseMbid: string;
}

export type AlbumEditorMixedField =
  Extract<TrackEditorFormField, "genre"> | "releaseMbid";

export function albumToForm(album: {
  title: string;
  /** False for the unknown album: its translated title is not a tag. */
  titleKnown?: boolean;
  artist: string;
  /** False for the unknown artist: its translated name is not a tag. */
  artistKnown?: boolean;
  year: number | null;
  tracks: Track[];
}): AlbumEditorForm {
  return {
    title: album.titleKnown === false ? "" : album.title,
    artist: album.artistKnown === false ? "" : album.artist,
    year: album.year != null ? String(album.year) : "",
    genre: sharedString(album.tracks, (track) => track.genre),
    releaseMbid: sharedString(album.tracks, (track) => track.releaseMbid ?? ""),
  };
}

export function parseOptionalInt(value: string): number | null {
  const trimmed = value.trim();
  if (!trimmed) return null;
  const n = Number.parseInt(trimmed, 10);
  return Number.isFinite(n) ? n : null;
}

export function albumFormsEqual(
  a: AlbumEditorForm,
  b: AlbumEditorForm,
): boolean {
  return (
    a.title === b.title &&
    a.artist === b.artist &&
    a.year === b.year &&
    a.genre === b.genre &&
    a.releaseMbid === b.releaseMbid
  );
}

export function isReleaseMbidMixed(tracks: Track[]): boolean {
  if (tracks.length <= 1) return false;
  const first = tracks[0].releaseMbid?.trim() || "";
  return tracks.some((track) => (track.releaseMbid?.trim() || "") !== first);
}

export function albumMixedFieldPlaceholder(
  tracks: Track[],
  field: AlbumEditorMixedField,
  form: AlbumEditorForm,
): string | undefined {
  if (tracks.length <= 1 || form[field] !== "") return undefined;
  const mixed =
    field === "releaseMbid"
      ? isReleaseMbidMixed(tracks)
      : isTrackEditorFieldMixed(tracks, field);
  return mixed ? t("library:editor.mixedValues") : undefined;
}

export type AlbumReleaseRecordingOptions =
  | { releaseChanged: false }
  | { releaseChanged: true; tracklist: MusicBrainzTrackSlot[] | null };

/**
 * When the album release MBID changes, stamp or clear each track's recording
 * from the release tracklist. Unchanged release leaves recordings alone
 * (`undefined` = do not write).
 */
function recordingMbidForAlbumSave(
  track: Track,
  form: AlbumEditorForm,
  options: AlbumReleaseRecordingOptions,
): string | null | undefined {
  if (!options.releaseChanged) {
    return undefined;
  }
  if (!form.releaseMbid.trim()) {
    return null;
  }
  if (options.tracklist == null) {
    return null;
  }
  return matchRecordingMbid(track, options.tracklist);
}

export function buildTrackAlbumMetadata(
  track: Track,
  form: AlbumEditorForm,
  originalForm: AlbumEditorForm,
  artPath: string | null,
  artChanged: boolean,
  recordingOptions: AlbumReleaseRecordingOptions = { releaseChanged: false },
): TrackMetadataUpdate {
  const pickString = (
    field: "genre",
    current: string | null,
  ): string | null => {
    if (form[field] === originalForm[field]) return current;
    const trimmed = form[field].trim();
    return trimmed || null;
  };

  const releaseMbidChanged = form.releaseMbid !== originalForm.releaseMbid;
  // Caller decides when to rematch (release change, or backfill from cache).
  const nextRecording = recordingMbidForAlbumSave(
    track,
    form,
    recordingOptions,
  );

  return {
    title: track.title,
    artist: track.artist,
    album: form.title.trim() || null,
    albumArtist: form.artist.trim() || null,
    year: parseOptionalInt(form.year),
    trackNumber: track.trackNumber,
    totalTracks: track.totalTracks,
    discNumber: track.discNumber,
    totalDiscs: track.totalDiscs,
    genre: pickString("genre", track.genre),
    artPath,
    artChanged,
    lyricsChanged: false,
    ...mbidFieldsFrom(track),
    releaseMbid: releaseMbidChanged
      ? form.releaseMbid.trim() || null
      : (track.releaseMbid ?? null),
    ...(nextRecording !== undefined ? { recordingMbid: nextRecording } : {}),
  };
}

/**
 * The album key `track` will have once the form's album tags are saved: the
 * tags {@link buildTrackAlbumMetadata} writes, keyed by Rust.
 */
export async function albumKeyAfterSave(
  track: Track,
  form: AlbumEditorForm,
): Promise<string> {
  const metadata = buildTrackAlbumMetadata(track, form, form, null, false);
  const [keys] = await getGroupingKeys([
    {
      title: metadata.title,
      artist: metadata.artist,
      album: metadata.album,
      albumArtist: metadata.albumArtist,
    },
  ]);
  return keys.albumKey;
}
