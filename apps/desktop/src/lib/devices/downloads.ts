import { getIntlLocale } from "@/lib/i18n/appLocale";
import type { TrackDownloadStatus } from "@/types/libraryHost";

/** The statuses the device page filters by, in the order it lists them. */
export const DOWNLOAD_STATUSES: readonly TrackDownloadStatus[] = [
  "downloaded",
  "queued",
  "outOfDate",
  "removing",
  "notDownloaded",
];

/**
 * A track the page can send: not on the device, or on its way off (sending
 * it again keeps it).
 */
export function canSendTrack(status: TrackDownloadStatus): boolean {
  return status === "notDownloaded" || status === "removing";
}

/** A track the page can take off the device: there, or on its way. */
export function canRemoveTrack(status: TrackDownloadStatus): boolean {
  return (
    status === "downloaded" || status === "queued" || status === "outOfDate"
  );
}

const UNITS = ["byte", "kilobyte", "megabyte", "gigabyte", "terabyte"] as const;

/**
 * A size the way a phone reports storage: decimal units, such as "6.2 GB".
 */
export function formatStorageSize(
  bytes: number,
  locale: string = getIntlLocale(),
): string {
  let value = Math.max(0, bytes);
  let unit = 0;
  while (value >= 1000 && unit < UNITS.length - 1) {
    value /= 1000;
    unit += 1;
  }
  return new Intl.NumberFormat(locale, {
    style: "unit",
    unit: UNITS[unit],
    unitDisplay: "short",
    maximumFractionDigits: unit < 2 ? 0 : 1,
  }).format(value);
}
