import { t, type TranslationKey } from "@/lib/i18n/i18n";
import { CD_SECTORS_PER_SECOND } from "@/lib/cd/burnList";
import { formatDurationNatural, formatTime } from "@/lib/format/format";
import type {
  CdBurnError,
  CdBurnErrorCode,
  CdBurnState,
  CdBurnTextChange,
  CdBurnVerification,
} from "@/types/cdBurn";
import type { Track } from "@/types/track";

/** The 1x speed of an audio CD, in units of 1000 bytes/s. */
const SINGLE_SPEED = 176.4;

/** A drive's speed the way discs and drives are labelled, e.g. "24x". */
export function burnSpeedLabel(speed: number): string {
  return t("library:cd.burn.options.speedValue", {
    speed: Math.round(speed / SINGLE_SPEED),
  });
}

/** Codes whose text already says what to do. */
const SAYS_WHAT_TO_DO: ReadonlySet<CdBurnErrorCode> = new Set([
  "driveInUse",
  "tooLong",
  "testBurnUnsupported",
  "trackUnreadable",
  "trackTooShort",
  "storage",
]);

/** What went wrong and whether it cost the disc, without advice. */
function burnErrorCause(error: CdBurnError): string {
  if (error.code === "writeFailed") {
    const texts = error.discSpoiled ? "spoiled" : "errors";
    return error.sector == null
      ? t(`library:cd.burn.${texts}.writeFailed`)
      : t(`library:cd.burn.${texts}.writeFailedAt`, {
          time: formatTime(Math.max(0, error.sector) / CD_SECTORS_PER_SECOND),
        });
  }
  const cause = t(`library:cd.burn.errors.${error.code}`, {
    track: error.track ?? "",
  });
  return error.discSpoiled
    ? `${cause} ${t("library:cd.burn.spoiled.other")}`
    : cause;
}

/** What went wrong and what to do about it, in plain language. */
export function burnErrorText(error: CdBurnError): string {
  const parts = [burnErrorCause(error)];
  if (error.retry !== "none" && !SAYS_WHAT_TO_DO.has(error.code)) {
    parts.push(t(`library:cd.burn.advice.${error.retry}`));
  }
  return parts.join(" ");
}

type BurnStep =
  | "checking"
  | "preparingAudio"
  | "starting"
  | "tracks"
  | "finalizing"
  | "verifying"
  | "comparing";

/** The steps worth telling apart: the drive's own phases are finer. */
function burnStep({ phase, progress }: CdBurnState): BurnStep {
  switch (phase.name) {
    case "calibrating":
    case "leadIn":
      return "starting";
    case "track":
      return "tracks";
    case "leadOut":
    case "finishing":
      return "finalizing";
    case "verifying":
      return progress == null ? "verifying" : "comparing";
    default:
      return phase.name;
  }
}

/** What a running burn is doing. */
export function burnStepText(burn: CdBurnState): string {
  if (burn.cancelling) return t("library:cd.burn.screen.cancelling");
  const step = burnStep(burn);
  const testing = burn.pass === "test";
  if (step === "tracks") {
    const texts = testing ? "testPhase" : "phase";
    return burn.secondsLeft == null
      ? t(`library:cd.burn.${texts}.tracks`)
      : t(`library:cd.burn.${texts}.tracksTimeLeft`, {
          time: roughTime(burn.secondsLeft),
        });
  }
  if (testing && (step === "starting" || step === "finalizing")) {
    return t(`library:cd.burn.testPhase.${step}`);
  }
  return t(`library:cd.burn.phase.${step}`);
}

/** How far along the step is, from 0 to 1; null when it's short or unknown. */
export function burnStepProgress(burn: CdBurnState): number | null {
  if (burn.cancelling || burn.status === "needsDisc") return null;
  const step = burnStep(burn);
  return step === "starting" || step === "finalizing" ? null : burn.progress;
}

/** How much of the disc is written, from 0 to 1. A test burn writes nothing. */
export function discWritten(burn: CdBurnState): number {
  if (burn.status === "finished") return 1;
  if (burn.pass === "test") return 0;
  switch (burnStep(burn)) {
    case "tracks":
      return burn.progress ?? 0;
    case "finalizing":
    case "verifying":
    case "comparing":
      return 1;
    default:
      return 0;
  }
}

/** Counting single seconds promises more than the estimate can hold. */
function roughTime(seconds: number): string {
  return formatDurationNatural(
    seconds < 60 ? Math.ceil(seconds / 10) * 10 : Math.ceil(seconds / 60) * 60,
  );
}

/** Whether everything that was checked on the finished disc is right. */
export function burnVerified(verification: CdBurnVerification): boolean {
  return [
    verification.trackList,
    verification.cdText,
    verification.audio,
  ].every((check) => check === "passed" || check === "skipped");
}

/** Whether something on the disc was found to be wrong or unreadable. */
export function burnNeedsAttention(burn: CdBurnState): boolean {
  return (
    burn.status === "finished" &&
    burn.verification != null &&
    !burnVerified(burn.verification)
  );
}

function burnVerificationLines(
  verification: CdBurnVerification,
): { id: string; ok: boolean; text: string }[] {
  const { trackList, cdText, audio } = verification;
  const lines = [
    {
      id: "trackList",
      ok: trackList === "passed" || trackList === "skipped",
      text: t(`library:cd.burn.verification.trackList.${trackList}`),
    },
  ];
  if (cdText !== "skipped") {
    lines.push({
      id: "cdText",
      ok: cdText === "passed",
      text: t(`library:cd.burn.verification.cdText.${cdText}`),
    });
  }
  if (audio !== "skipped") {
    lines.push({
      id: "audio",
      ok: audio === "passed",
      text: t(`library:cd.burn.verification.audio.${audio}`),
    });
  }
  return lines;
}

/** What was found to be wrong with the finished disc, or null. */
export function burnAttentionText(burn: CdBurnState): string | null {
  if (!burnNeedsAttention(burn) || !burn.verification) return null;
  return burnVerificationLines(burn.verification)
    .filter((line) => !line.ok)
    .map((line) => line.text)
    .join(" ");
}

const TEXT_NOTES: Record<
  "title" | "performer",
  { changed: TranslationKey; dropped: TranslationKey }
> = {
  title: {
    changed: "library:cd.burn.textNote.changedTitle",
    dropped: "library:cd.burn.textNote.droppedTitle",
  },
  performer: {
    changed: "library:cd.burn.textNote.changedPerformer",
    dropped: "library:cd.burn.textNote.droppedPerformer",
  },
};

/** What becomes of a field; null for the ones the burn list doesn't have. */
function burnTextChangeNote(change: CdBurnTextChange): string | null {
  if (change.field !== "title" && change.field !== "performer") return null;
  const note = TEXT_NOTES[change.field];
  return change.written != null
    ? t(note.changed, { written: change.written })
    : t(note.dropped);
}

/** Characters a CD can't hold, and the plain ones that look the same. */
const LOOKALIKES: [RegExp, string][] = [
  [/[\u2018\u2019\u201A\u201B\u2032\u02BC]/g, "'"],
  [/[\u201C\u201D\u201E\u201F\u2033]/g, '"'],
  [/[\u2010-\u2015\u2212]/g, "-"],
  [/\u2026/g, "..."],
  [/[\u2022\u2027]/g, "\u00B7"],
];

/** As the CD-Text encoder makes it, for the characters that look alike. */
function plainLooking(text: string): string {
  const plain = LOOKALIKES.reduce(
    (out, [from, to]) => out.replace(from, to),
    text,
  );
  return plain.replace(/\s+/g, " ").trim();
}

/**
 * The remark for each burn list row whose text changes on the disc. A text
 * that only trades curly quotes, dashes and the like for plain ones isn't
 * worth one: it reads the same.
 */
export function burnTitleNotes(
  changes: CdBurnTextChange[],
  rows: readonly Pick<Track, "id" | "title" | "artist">[],
): Map<string, string> {
  const notes = new Map<string, string>();
  for (const change of changes) {
    const row = change.track > 0 ? rows[change.track - 1] : undefined;
    if (row == null) continue;
    const original = change.field === "title" ? row.title : row.artist;
    if (
      change.kind === "transliterated" &&
      change.written != null &&
      plainLooking(original ?? "") === change.written
    ) {
      continue;
    }
    const entryId = row.id;
    const note = burnTextChangeNote(change);
    if (note == null) continue;
    const before = notes.get(entryId);
    notes.set(entryId, before == null ? note : `${before}. ${note}`);
  }
  return notes;
}
