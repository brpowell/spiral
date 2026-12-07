import { useEffect, useMemo, useState } from "react";
import {
  trackGroupKeysFromTags,
  type TrackGroupKeys,
} from "@/lib/grouping/libraryGroups";
import { getGroupingKeys } from "@/lib/tauri";
import type { Track, TrackListId } from "@/types/track";

const EMPTY: ReadonlyMap<TrackListId, TrackGroupKeys> = new Map();

/**
 * Grouping keys, from Rust, for tracks that are not in the library (a CD's):
 * what album and artists their tags make. Empty until the first answer.
 */
export function useTagGroupKeys(
  tracks: Track[],
): ReadonlyMap<TrackListId, TrackGroupKeys> {
  const tags = useMemo(
    () =>
      tracks.map((track) => ({
        title: track.title,
        artist: track.artist,
        album: track.album,
        albumArtist: track.albumArtist,
      })),
    [tracks],
  );
  // The tags and the ids they belong to, by value: the same disc in another
  // drive has the same tags but other ids.
  const tagsKey = JSON.stringify([tracks.map((track) => track.id), tags]);
  const [keys, setKeys] = useState(EMPTY);

  useEffect(() => {
    let cancelled = false;
    void getGroupingKeys(tags)
      .then((result) => {
        if (cancelled) return;
        const next = new Map<TrackListId, TrackGroupKeys>();
        result.forEach((k, i) =>
          next.set(tracks[i].id, trackGroupKeysFromTags(k)),
        );
        setKeys(next);
      })
      .catch((err: unknown) => console.error("get_grouping_keys failed", err));
    return () => {
      cancelled = true;
    };
    // tagsKey stands for tags and tracks' ids by value.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tagsKey]);

  return keys;
}
