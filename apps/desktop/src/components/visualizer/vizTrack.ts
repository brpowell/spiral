import type { TrackGroupKeys } from "@/lib/grouping/libraryGroups";

export * from "@spiral/viz-runtime/track";

export interface VizTrackCredit {
  name: string;
  /** Key into the artist-image store. */
  key: string;
}

/**
 * Known performers in credit order (the album artist when the performer
 * credit is empty), keyed for their portraits. None until keys are known.
 */
export function vizTrackCredits(
  keys: TrackGroupKeys | undefined,
): VizTrackCredit[] {
  return (keys?.performers ?? [])
    .filter((performer) => performer.known)
    .map(({ name, key }) => ({ name, key }));
}
