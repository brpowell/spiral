import { Alert } from "@/components/common/Alert/Alert";
import { burnDowngrade, type BurnListProblem } from "@/lib/cd/burnList";
import { burnErrorText } from "@/lib/cd/cdBurnText";
import { formatDurationNatural } from "@/lib/format/format";
import { t } from "@/lib/i18n/i18n";
import type { CdWriteCapabilities } from "@/types/cd";
import type { CdBurnError } from "@/types/cdBurn";
import "./CdBurnAlerts.css";

function listProblemText(problem: BurnListProblem): string {
  return problem.kind === "tooManyTracks"
    ? t("library:cd.burn.problem.tooManyTracks")
    : t("library:cd.burn.problem.trackTooShort", { track: problem.number });
}

/**
 * What stands in the way of burning the list as planned: a drive that can't
 * burn this disc, a list no disc can hold or too long for this one, or a drive
 * that can't do gapless or CD-Text. Nothing when clear.
 */
export function CdBurnAlerts({
  usedSeconds,
  freeSeconds,
  writeCapabilities,
  listProblem = null,
  driveError = null,
}: {
  usedSeconds: number;
  /** Null while the disc's free space is unknown. */
  freeSeconds: number | null;
  writeCapabilities?: CdWriteCapabilities | null;
  listProblem?: BurnListProblem | null;
  /** Why the drive can't burn this disc at all. */
  driveError?: CdBurnError | null;
}) {
  const downgrade = driveError ? "none" : burnDowngrade(writeCapabilities);
  const overSeconds =
    freeSeconds != null ? Math.ceil(usedSeconds - freeSeconds) : 0;
  if (overSeconds <= 0 && downgrade === "none" && !listProblem && !driveError) {
    return null;
  }
  return (
    <div className="cd-burn-alerts">
      {driveError ? (
        <Alert variant="error">{burnErrorText(driveError)}</Alert>
      ) : null}
      {listProblem ? (
        <Alert variant="error">{listProblemText(listProblem)}</Alert>
      ) : null}
      {overSeconds > 0 ? (
        <Alert variant="error">
          {t("library:cd.burn.overBy", {
            time: formatDurationNatural(overSeconds),
          })}
        </Alert>
      ) : null}
      {downgrade !== "none" ? (
        <Alert variant="warning">
          {t(`library:cd.burn.downgrade.${downgrade}`)}
        </Alert>
      ) : null}
    </div>
  );
}
