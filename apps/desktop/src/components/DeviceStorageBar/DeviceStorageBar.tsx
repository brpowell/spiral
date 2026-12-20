import { useTranslation } from "react-i18next";
import { SegmentedBar } from "@/components/common/SegmentedBar/SegmentedBar";
import type { DeviceStorage } from "@/lib/devices/storage";
import { formatStorageSize } from "@/lib/format/formatBytes";

/**
 * A device's storage: this library's tracks, everything else, and free.
 * `adding` shows how it would be with that many more bytes downloaded.
 */
export function DeviceStorageBar({
  storage,
  adding = 0,
  className,
}: {
  storage: DeviceStorage;
  adding?: number;
  className?: string;
}) {
  const { t } = useTranslation("library");
  const part = (value: number) => ({
    value,
    valueLabel: formatStorageSize(value),
  });
  return (
    <SegmentedBar
      className={className}
      label={t("library:device.storage.label")}
      total={storage.total}
      segments={[
        {
          id: "spiral",
          label: t("library:device.storage.spiral"),
          color: "var(--color-accent)",
          ...part(storage.spiral),
        },
        ...(adding > 0
          ? [
              {
                id: "adding",
                label: t("library:device.storage.adding"),
                color:
                  "color-mix(in srgb, var(--color-accent) 50%, var(--color-surface))",
                ...part(adding),
              },
            ]
          : []),
        {
          id: "other",
          label: t("library:device.storage.other"),
          color: "var(--color-text-secondary)",
          ...part(storage.other),
        },
        {
          id: "free",
          label:
            adding > 0
              ? t("library:device.storage.freeAfter")
              : t("library:device.storage.free"),
          ...part(Math.max(0, storage.free - adding)),
        },
      ]}
    />
  );
}
