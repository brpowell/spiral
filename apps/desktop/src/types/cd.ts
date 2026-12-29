export interface CdDrive {
  id: string;
  name: string;
  hasDisc: boolean;
}

export interface CdTrack {
  number: number;
  title: string;
  artist?: string | null;
  durationSeconds?: number | null;
  /** Canonical 0–255 rating from user override; 0 / omitted = unrated. */
  rating?: number | null;
  recordingMbid?: string | null;
  artistMbids?: string[];
}

/**
 * What kind of disc is in the drive (mirrors Rust `CdDiscState`).
 * - `written`: recordable but already holds content we can't burn to.
 * - `notWritable`: closed and not erasable (pressed, or a finalized CD-R without audio).
 */
export type CdDiscState = "audio" | "blank" | "written" | "notWritable";

/** The write modes a drive offers for the inserted blank disc. */
export interface CdWriteCapabilities {
  /** Session-at-once: needed for gapless groups. */
  sessionAtOnce: boolean;
  cdText: boolean;
}

export interface CdDisc {
  driveId: string;
  /** Omitted on discs built in the frontend (e.g. from playback), which are always audio. */
  state?: CdDiscState;
  /** Writable sectors (75 per second of audio). Only known for blank discs. */
  freeSectors?: number | null;
  /** CD-RW or other erasable media. */
  rewritable?: boolean;
  /** What the drive can write to this disc; absent until the writer asks it. */
  writeCapabilities?: CdWriteCapabilities | null;
  discId?: string | null;
  album?: string | null;
  artist?: string | null;
  year?: number | null;
  genre?: string | null;
  releaseMbid?: string | null;
  albumArtistMbids?: string[];
  tracks: CdTrack[];
}

export interface CdTrackTitle {
  number: number;
  title: string;
}

export interface CdTrackArtist {
  number: number;
  artist: string;
}

/** CD-Text overlay fetched after the fast status-XML track list. */
export interface CdDiscCdText {
  driveId: string;
  album?: string | null;
  artist?: string | null;
  trackTitles: CdTrackTitle[];
  trackArtists: CdTrackArtist[];
}

export const CD_DISC_CHANGED_EVENT = "cd-disc-changed";

export interface CdDiscChangedPayload {
  drives: CdDrive[];
  /** Drives whose disc Spiral wrote to: the same disc, with new contents. */
  rewrittenDriveIds?: string[];
}

export interface DiscTrackMetadata {
  number: number;
  title: string;
  artist?: string | null;
  recordingMbid?: string | null;
  artistMbids?: string[];
}

export interface DiscMetadata {
  discId?: string | null;
  album?: string | null;
  albumArtist?: string | null;
  year?: number | null;
  genre?: string | null;
  country?: string | null;
  label?: string | null;
  releaseMbid?: string | null;
  albumArtistMbids?: string[];
  tracks: DiscTrackMetadata[];
}

export interface DiscMetadataLookup {
  discId?: string | null;
  candidates: DiscMetadata[];
  preferred?: DiscMetadata | null;
  kind?: "hit" | "miss" | "error";
}

export interface DiscMetadataCachePeek {
  lookup: DiscMetadataLookup;
  needsNetworkFetch: boolean;
}

export interface DiscTocTrack {
  number: number;
  durationSeconds: number;
}

export interface DiscTrackOverride {
  title?: string | null;
  artist?: string | null;
  rating?: number | null;
  recordingMbid?: string | null;
}

/** User metadata edits for a disc, keyed by TOC disc id. Independent of library. */
export interface DiscMetadataOverride {
  album?: string | null;
  albumArtist?: string | null;
  year?: number | null;
  genre?: string | null;
  artPath?: string | null;
  releaseMbid?: string | null;
  /** Track number as decimal string → field overrides. */
  tracks?: Record<string, DiscTrackOverride>;
}
