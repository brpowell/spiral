/** Mirrors the burn job in `src-tauri/src/cd/burn`. */

/** Carries a whole `CdBurnState` every time something changes. */
export const CD_BURN_STATE_EVENT = "cd-burn-state";
/** Something asked Spiral to quit while a burn was running, and was refused. */
export const CD_BURN_QUIT_HELD_EVENT = "cd-burn-quit-held";

export interface CdBurnTrackText {
  title: string;
  performer: string;
}

/** What goes on the disc as CD-Text. Empty strings mean "not set". */
export interface CdBurnDiscText extends CdBurnTrackText {
  tracks: CdBurnTrackText[];
}

export interface CdBurnRequest {
  driveId: string;
  text: CdBurnDiscText;
  /** Files in burn order. The tracks of one group play without gaps. */
  groups: { path: string; durationSeconds: number | null }[][];
  testFirst: boolean;
  verifyAudio: boolean;
  /** One of `CdBurnerCheck.writeSpeeds`; null is the drive's maximum. */
  speed: number | null;
}

export interface CdBurnDowngrade {
  dropped: ("gapless" | "cdText")[];
}

/** What a burn on a drive and its disc would be, before it is started. */
export interface CdBurnerCheck {
  mode: "gaplessWithCdText" | "gapless" | "trackAtOnce";
  downgrade: CdBurnDowngrade | null;
  canTestBurn: boolean;
  /** Units of 1000 bytes/s, fastest first. Empty when the drive doesn't say. */
  writeSpeeds: number[];
  capacitySectors: number | null;
  manufacturer: string | null;
}

/** A CD-Text field that doesn't go on the disc as it was entered. */
export interface CdBurnTextChange {
  /** 0 for the disc, 1–99 for a track. */
  track: number;
  field:
    | "title"
    | "performer"
    | "songwriter"
    | "composer"
    | "genre"
    | "catalogNumber"
    | "isrc";
  kind:
    | "transliterated"
    | "truncatedForSpace"
    | "droppedUnreadable"
    | "droppedInvalid"
    | "droppedForSpace";
  /** What goes on the disc instead; absent when the field is left out. */
  written?: string;
}

export type CdBurnErrorCode =
  | "unavailable"
  | "invalidPlan"
  | "driveCantBurn"
  | "notACd"
  | "discNotBlank"
  | "noDisc"
  | "driveInUse"
  | "tooLong"
  | "testBurnUnsupported"
  | "cancelled"
  | "trackUnreadable"
  | "trackTooShort"
  | "storage"
  | "source"
  | "cueSheetRejected"
  | "commandRejected"
  | "writeFailed"
  | "underrun"
  | "calibration"
  | "finishingFailed"
  | "writeProtected"
  | "discChanged"
  | "driveReset"
  | "driveNotReady"
  | "driveFault"
  | "driveGone"
  | "timeout"
  | "unknown";

export interface CdBurnPhase {
  name:
    | "checking"
    | "preparingAudio"
    | "calibrating"
    | "leadIn"
    | "track"
    | "leadOut"
    | "finishing"
    | "verifying";
  /** Only for `track`. */
  number?: number;
  of?: number;
}

export interface CdBurnError {
  code: CdBurnErrorCode;
  /** English, for the logs. The UI translates `code`. */
  message: string;
  phase: CdBurnPhase;
  /** Where on the disc; negative before track 1. */
  sector: number | null;
  /** The track to blame, counted from 1. */
  track: number | null;
  retry: "none" | "sameDisc" | "newDisc" | "newDiscOrLowerSpeed" | "checkDrive";
  /** The laser was on, so the disc is most likely unusable. */
  discSpoiled: boolean;
}

export type CdBurnCheckResult = "passed" | "failed" | "unreadable" | "skipped";

/** What came of reading the finished disc back. */
export interface CdBurnVerification {
  trackList: CdBurnCheckResult;
  cdText: CdBurnCheckResult;
  audio: CdBurnCheckResult;
}

export type CdBurnPass = "test" | "burn";

export interface CdBurnSpeed {
  requested: number | null;
  actual: number;
}

export type CdBurnLogEvent =
  | { kind: "pass"; pass: CdBurnPass }
  | { kind: "phase"; phase: CdBurnPhase }
  | ({ kind: "speed" } & CdBurnSpeed)
  | ({ kind: "downgrade" } & CdBurnDowngrade)
  | { kind: "underrunPauses"; count: number }
  | { kind: "discEjected" }
  | { kind: "discReturned" }
  | ({ kind: "error" } & CdBurnError)
  | ({ kind: "verified" } & CdBurnVerification);

export interface CdBurnLogLine {
  /** Milliseconds since the burn was started. */
  atMs: number;
  event: CdBurnLogEvent;
}

export interface CdBurnState {
  id: string;
  /** Can change while the drive works. */
  driveId: string;
  driveName: string;
  discTitle: string;
  trackCount: number;
  testFirst: boolean;
  verifyAudio: boolean;
  /** `needsDisc`: the test burn is done and the drive pushed the disc out. */
  status: "running" | "needsDisc" | "finished" | "failed" | "cancelled";
  pass: CdBurnPass;
  phase: CdBurnPhase;
  /** Share of the current step that is done, 0 to 1; null when unknown. */
  progress: number | null;
  /** For the current step. */
  secondsLeft: number | null;
  buffer: { drivePercent: number | null; ourPercent: number } | null;
  underrunPauses: number;
  speed: CdBurnSpeed | null;
  downgrades: CdBurnDowngrade[];
  textChanges: CdBurnTextChange[];
  /** Asked to stop; the drive is winding down. */
  cancelling: boolean;
  /** False once the drive is closing the disc. */
  canCancel: boolean;
  cancelSpoilsDisc: boolean;
  /** Why the disc that was put back can't be used. */
  discProblem: CdBurnError | null;
  error: CdBurnError | null;
  verification: CdBurnVerification | null;
  log: CdBurnLogLine[];
}
