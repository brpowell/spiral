import { SegmentedBar } from "@/components/common/SegmentedBar/SegmentedBar";
import { formatDurationNatural } from "@/lib/format/format";
import { t } from "@/lib/i18n/i18n";

/**
 * A blank disc's space: the burn list, what's left, and how far over it is
 * when the list doesn't fit.
 */
export function CdBurnStorageBar({
  usedSeconds,
  freeSeconds,
  className,
}: {
  usedSeconds: number;
  freeSeconds: number;
  className?: string;
}) {
  const fits = usedSeconds <= freeSeconds;
  const part = (value: number) => ({
    value,
    valueLabel: formatDurationNatural(value),
  });
  return (
    <SegmentedBar
      className={className}
      label={t("library:cd.burn.storage.label")}
      total={freeSeconds}
      segments={[
        {
          id: "list",
          label: t("library:cd.burn.storage.list"),
          color: "var(--color-accent)",
          ...part(Math.min(usedSeconds, freeSeconds)),
        },
        ...(fits
          ? []
          : [
              {
                id: "over",
                label: t("library:cd.burn.storage.over"),
                color: "var(--color-danger)",
                ...part(usedSeconds - freeSeconds),
              },
            ]),
        {
          id: "free",
          label: t("library:cd.burn.storage.free"),
          ...part(Math.max(0, freeSeconds - usedSeconds)),
        },
      ]}
    />
  );
}
