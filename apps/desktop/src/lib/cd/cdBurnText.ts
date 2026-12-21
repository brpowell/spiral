import { t, type TranslationKey } from "@/lib/i18n/i18n";
import { CD_SECTORS_PER_SECOND } from "@/lib/cd/burnList";
import { formatDurationNatural, formatTime } from "@/lib/format/format";
import type {
  CdBurnDowngrade,
  CdBurnError,
  CdBurnErrorCode,
  CdBurnLogEvent,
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

/** What became of the disc, when the drive had started on it. */
export function burnDiscFate(error: CdBurnError): string | null {
  if (error.discSpoiled) return t("library:cd.burn.discSpoiled");
  const drivesOnly = ["checking", "preparingAudio", "verifying"];
  if (drivesOnly.includes(error.phase.name)) return null;
  return t("library:cd.burn.discStillBlank");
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

export function burnTimeLeftText(burn: CdBurnState): string | null {
  if (burn.secondsLeft == null || burn.cancelling) return null;
  // Counting single seconds promises more than the estimate can hold.
  const seconds =
    burn.secondsLeft < 60
      ? Math.ceil(burn.secondsLeft / 10) * 10
      : Math.ceil(burn.secondsLeft / 60) * 60;
  return t("library:cd.burn.screen.timeLeft", {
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

export function burnDowngradeText({ dropped }: CdBurnDowngrade): string {
  return t(
    dropped.includes("gapless")
      ? "library:cd.burn.downgrade.trackAtOnce"
      : "library:cd.burn.downgrade.noCdText",
  );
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

/** A line per changed field, saying whose it is. */
export function burnTextChangeLines(changes: CdBurnTextChange[]): string[] {
  return changes.flatMap((change) => {
    const note = burnTextChangeNote(change);
    if (note == null) return [];
    const what =
      change.track === 0
        ? t("library:cd.burn.textNote.disc")
        : t("library:cd.burn.textNote.track", { track: change.track });
    return [t("library:cd.burn.textNote.line", { what, note })];
  });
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

export function burnLogText(event: CdBurnLogEvent, pass: CdBurnPass): string {
  switch (event.kind) {
    case "pass":
      return t(
        event.pass === "test"
          ? "library:cd.burn.log.testBurn"
          : "library:cd.burn.log.realBurn",
      );
    case "phase":
      return burnPhaseText(event.phase, pass);
    case "speed": {
      const actual = burnSpeedLabel(event.actual);
      return event.requested == null
        ? t("library:cd.burn.log.speedMax", { actual })
        : t("library:cd.burn.log.speed", {
            actual,
            requested: burnSpeedLabel(event.requested),
          });
    }
    case "downgrade":
      return burnDowngradeText(event);
    case "underrunPauses":
      return t("library:cd.burn.log.underrun");
    case "discEjected":
      return t("library:cd.burn.log.discEjected");
    case "discReturned":
      return t("library:cd.burn.log.discReturned");
    case "error":
      return burnErrorText(event);
    case "verified":
      return t(
        burnVerified(event)
          ? "library:cd.burn.log.verified"
          : "library:cd.burn.log.notVerified",
      );
  }
}
