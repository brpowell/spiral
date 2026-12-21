import { t, type TranslationKey } from "@/lib/i18n/i18n";
import { CD_SECTORS_PER_SECOND } from "@/lib/cd/burnList";
import { formatDurationNatural, formatTime } from "@/lib/format/format";
import type {
  CdBurnError,
  CdBurnErrorCode,
  CdBurnPass,
  CdBurnPhase,
  CdBurnState,
  CdBurnTextChange,
  CdBurnVerification,
} from "@/types/cdBurn";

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

/** What went wrong, without advice. */
function burnErrorCause(error: CdBurnError): string {
  if (error.code === "writeFailed" && error.sector != null) {
    return t("library:cd.burn.errors.writeFailedAt", {
      time: formatTime(Math.max(0, error.sector) / CD_SECTORS_PER_SECOND),
    });
  }
  return t(`library:cd.burn.errors.${error.code}`, {
    track: error.track ?? "",
  });
}

/** What went wrong and what to do about it, in plain language. */
export function burnErrorText(error: CdBurnError): string {
  const parts = [burnErrorCause(error)];
  if (error.retry !== "none" && !SAYS_WHAT_TO_DO.has(error.code)) {
    parts.push(t(`library:cd.burn.advice.${error.retry}`));
  }
  return parts.join(" ");
}

export function burnPhaseText(
  phase: CdBurnPhase,
  pass: CdBurnPass,
  progress: number | null = null,
): string {
  const { name } = phase;
  if (name === "verifying" && progress != null) {
    return t("library:cd.burn.phase.comparing");
  }
  const values = { number: phase.number ?? 0, of: phase.of ?? 0 };
  if (
    pass === "test" &&
    (name === "leadIn" ||
      name === "track" ||
      name === "leadOut" ||
      name === "finishing")
  ) {
    return t(`library:cd.burn.testPhase.${name}`, values);
  }
  return t(`library:cd.burn.phase.${name}`, values);
}

/** The step a running burn is at. */
export function burnStepText(burn: CdBurnState): string {
  if (burn.status === "needsDisc") return t("library:cd.burn.screen.needsDisc");
  if (burn.cancelling) return t("library:cd.burn.screen.cancelling");
  return burnPhaseText(burn.phase, burn.pass, burn.progress);
}

/** While the drive writes: how long it has to go. */
export function burnTimeLeftText(burn: CdBurnState): string | null {
  const writing = ["leadIn", "track", "leadOut"].includes(burn.phase.name);
  if (!writing || burn.secondsLeft == null || burn.cancelling) return null;
  // Counting single seconds promises more than the estimate can hold.
  const seconds =
    burn.secondsLeft < 60
      ? Math.ceil(burn.secondsLeft / 10) * 10
      : Math.ceil(burn.secondsLeft / 60) * 60;
  return t("library:cd.burn.timeLeft", {
    time: formatDurationNatural(seconds),
  });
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

export function burnVerificationLines(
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

/** The remark for each burn list entry whose text changes on the disc. */
export function burnTitleNotes(
  changes: CdBurnTextChange[],
  entryIds: readonly string[],
): Map<string, string> {
  const notes = new Map<string, string>();
  for (const change of changes) {
    const entryId = change.track > 0 ? entryIds[change.track - 1] : undefined;
    const note = burnTextChangeNote(change);
    if (entryId == null || note == null) continue;
    const before = notes.get(entryId);
    notes.set(entryId, before == null ? note : `${before}. ${note}`);
  }
  return notes;
}
