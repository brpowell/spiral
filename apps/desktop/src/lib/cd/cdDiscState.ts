import type { CdDisc } from "@/types/cd";

const SECTORS_PER_SECOND = 75;

/** Only audio discs get CD-Text, a disc id lookup, overrides and a track list. */
export function isAudioDisc(disc: CdDisc): boolean {
  return (disc.state ?? "audio") === "audio";
}

export function isBlankDisc(disc: CdDisc | null | undefined): boolean {
  return disc?.state === "blank";
}

/** Bytes a sector holds as data, which is how discs are labelled. */
const DATA_SECTOR_BYTES = 2048;

/** A disc's size the way it's printed on one: 700 MB and 80 minutes. */
export function discCapacity(sectors: number): {
  megabytes: number;
  minutes: number;
} {
  const megabytes = (sectors * DATA_SECTOR_BYTES) / 1024 ** 2;
  return {
    megabytes: Math.round(megabytes / 10) * 10,
    minutes: Math.round(sectors / SECTORS_PER_SECOND / 60),
  };
}

/** Writable audio time on a blank disc, in whole seconds; null when unknown. */
export function discFreeSeconds(disc: CdDisc): number | null {
  if (disc.freeSectors == null || disc.freeSectors <= 0) return null;
  return Math.floor(disc.freeSectors / SECTORS_PER_SECOND);
}
