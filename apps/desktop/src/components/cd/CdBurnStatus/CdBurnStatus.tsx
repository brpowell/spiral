import { CdBurnStorageBar } from "@/components/cd/CdBurnStorageBar/CdBurnStorageBar";
import { Alert } from "@/components/common/Alert/Alert";
import { burnDowngrade } from "@/lib/cd/burnList";
import { formatDurationNatural } from "@/lib/format/format";
import { t } from "@/lib/i18n/i18n";
import type { CdWriteCapabilities } from "@/types/cd";
import "./CdBurnStatus.css";

/**
 * Under a blank disc's title: how much of it the burn list takes, and what
 * stands in the way of burning it as planned.
 */
export function CdBurnStatus({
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
  return (
    <div className="cd-burn-status">
      {freeSeconds != null ? (
        <CdBurnStorageBar usedSeconds={usedSeconds} freeSeconds={freeSeconds} />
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
