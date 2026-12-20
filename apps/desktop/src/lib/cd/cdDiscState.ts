import type { CdDisc } from "@/types/cd";

const SECTORS_PER_SECOND = 75;

/** Only audio discs get CD-Text, a disc id lookup, overrides and a track list. */
export function isAudioDisc(disc: CdDisc): boolean {
  return (disc.state ?? "audio") === "audio";
}

export function isBlankDisc(disc: CdDisc | null | undefined): boolean {
  return disc?.state === "blank";
}

/** Writable audio time on a blank disc, in whole seconds; null when unknown. */
export function discFreeSeconds(disc: CdDisc): number | null {
  if (disc.freeSectors == null || disc.freeSectors <= 0) return null;
  return Math.floor(disc.freeSectors / SECTORS_PER_SECOND);
}
