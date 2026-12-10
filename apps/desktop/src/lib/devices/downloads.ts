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
 * A track whose file is on the device now: current, or an older version it
 * replaces at its next sync.
 */
export function isOnDevice(status: TrackDownloadStatus): boolean {
  return status === "downloaded" || status === "outOfDate";
}

/** A track waiting to be sent to the device: new, or a newer version. */
export function isWaiting(status: TrackDownloadStatus): boolean {
  return status === "queued" || status === "outOfDate";
}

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
