import { useTranslation } from "react-i18next";
import { SegmentedBar } from "@/components/common/SegmentedBar/SegmentedBar";
import type { DeviceStorage } from "@/lib/devices/storage";
import { formatStorageSize } from "@/lib/format/formatBytes";

/** A device's storage: this library's tracks, everything else, and free. */
export function DeviceStorageBar({
  storage,
  className,
}: {
  storage: DeviceStorage;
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
        {
          id: "other",
          label: t("library:device.storage.other"),
          color: "var(--color-text-secondary)",
          ...part(storage.other),
        },
        {
          id: "free",
          label: t("library:device.storage.free"),
          ...part(storage.free),
        },
      ]}
    />
  );
}
