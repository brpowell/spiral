import { useMemo } from "react";
import { useTagGroupKeys } from "@/hooks/useTagGroupKeys";
import type { TrackGroupKeys } from "@/lib/grouping/libraryGroups";
import { useLibraryGroups } from "@/store/useLibraryGroupingStore";
import type { Track } from "@/types/track";

/**
 * One track's grouping keys: from the library grouping, or for a track
 * outside the library (a CD's) from its tags. Undefined until known.
 */
export function useTrackGroupKeys(
  track: Track | null | undefined,
): TrackGroupKeys | undefined {
  const groups = useLibraryGroups();
  const libraryKeys = track ? groups.trackKeys.get(track.id) : undefined;
  const tagTracks = useMemo(
    () => (track && !libraryKeys ? [track] : []),
    [libraryKeys, track],
  );
  const tagKeys = useTagGroupKeys(tagTracks);
  return libraryKeys ?? (track ? tagKeys.get(track.id) : undefined);
}
