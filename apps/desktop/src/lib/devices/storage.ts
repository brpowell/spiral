import type { DownloadTrack, PairedDevice } from "@/types/libraryHost";

/** How a device's storage is used, in bytes. Adds up to `total`. */
export interface DeviceStorage {
  total: number;
  /** Tracks downloaded from this library. */
  spiral: number;
  /** Everything else on the device. */
  other: number;
  free: number;
}

/**
 * How a device's storage is used, or null if it hasn't said how much it has.
 *
 * The device's numbers and its tracks are reported at different times, so
 * they can disagree: what the device says about itself wins.
 */
export function deviceStorage(
  device: Pick<PairedDevice, "freeBytes" | "totalBytes">,
  tracks: readonly Pick<DownloadTrack, "status" | "fileSize">[],
): DeviceStorage | null {
  const { freeBytes, totalBytes: total } = device;
  if (freeBytes == null || total == null || total <= 0) return null;
  const free = Math.min(freeBytes, total);
  const used = total - free;
  let held = 0;
  for (const { status, fileSize } of tracks) {
    // A track on its way off takes space until it goes.
    if (
      status === "downloaded" ||
      status === "outOfDate" ||
      status === "removing"
    ) {
      held += fileSize ?? 0;
    }
  }
  const spiral = Math.min(held, used);
  return { total, spiral, other: used - spiral, free };
}
