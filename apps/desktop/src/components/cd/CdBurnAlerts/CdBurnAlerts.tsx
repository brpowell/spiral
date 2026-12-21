import { Alert } from "@/components/common/Alert/Alert";
import { burnDowngrade } from "@/lib/cd/burnList";
import { formatDurationNatural } from "@/lib/format/format";
import { t } from "@/lib/i18n/i18n";
import type { CdWriteCapabilities } from "@/types/cd";
import "./CdBurnAlerts.css";

/**
 * What stands in the way of burning the list as planned: a list too long for
 * the disc, or a drive that can't do gapless or CD-Text. Nothing when clear.
 */
export function CdBurnAlerts({
  usedSeconds,
  freeSeconds,
  writeCapabilities,
}: {
  usedSeconds: number;
  /** Null while the disc's free space is unknown. */
  freeSeconds: number | null;
  writeCapabilities?: CdWriteCapabilities | null;
}) {
  const downgrade = burnDowngrade(writeCapabilities);
  const overSeconds =
    freeSeconds != null ? Math.ceil(usedSeconds - freeSeconds) : 0;
  if (overSeconds <= 0 && downgrade === "none") return null;
  return (
    <div className="cd-burn-alerts">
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
