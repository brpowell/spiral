import { useCallback, useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { describeDevicesCommandError } from "@/lib/devices/libraryHost";
import { getDeviceDownloads, LIBRARY_HOST_DOWNLOADS_EVENT } from "@/lib/tauri";
import type {
  DeviceDownloads as DeviceDownloadsPage,
  DownloadTrack,
} from "@/types/libraryHost";

/** Rows the host returns per range, and ranges per read, as it allows. */
const PAGE_SIZE = 1000;
const MAX_RANGES = 64;

type Summary = Omit<DeviceDownloadsPage, "pages">;

export interface LoadedDownloads {
  summary: Summary;
  /** Every track with its status, in library order. */
  rows: DownloadTrack[];
}

/**
 * Every track with its status on the device: one read of 64,000 rows, then
 * more reads for a library bigger than that. Null for a revoked device.
 */
export async function readAllDownloads(
  deviceId: string,
): Promise<LoadedDownloads | null> {
  const rows: DownloadTrack[] = [];
  let offset = 0;
  for (;;) {
    const answer = await getDeviceDownloads(deviceId, {
      status: null,
      ranges: Array.from({ length: MAX_RANGES }, (_, i) => ({
        offset: offset + i * PAGE_SIZE,
        limit: PAGE_SIZE,
      })),
    });
    if (answer == null) return null;
    for (const page of answer.pages) rows.push(...page.tracks);
    offset += MAX_RANGES * PAGE_SIZE;
    if (offset >= answer.total) {
      const { pages: _pages, ...summary } = answer;
      return { summary, rows };
    }
  }
}

export interface DeviceDownloadsState {
  /** Null until the first read lands. */
  loaded: LoadedDownloads | null;
  /** Why the last read failed. */
  error: string | null;
  reload: () => Promise<void>;
}

/**
 * A device's downloads. Reloads whenever the host says a plan or held set
 * changed. A null `deviceId` (a device that can't store any) reads nothing.
 */
export function useDeviceDownloads(
  deviceId: string | null,
): DeviceDownloadsState {
  const [loaded, setLoaded] = useState<LoadedDownloads | null>(null);
  const [error, setError] = useState<string | null>(null);

  const reload = useCallback(async () => {
    if (deviceId == null) return;
    try {
      const answer = await readAllDownloads(deviceId);
      // Null: the device was revoked, and the page closes itself.
      if (answer == null) return;
      setLoaded(answer);
      setError(null);
    } catch (err) {
      setError(describeDevicesCommandError(err));
    }
  }, [deviceId]);

  useEffect(() => {
    setLoaded(null);
    void reload();
  }, [reload]);

  // The phone reported, or another edit landed.
  useEffect(() => {
    if (deviceId == null) return;
    let active = true;
    const unlisten = listen(LIBRARY_HOST_DOWNLOADS_EVENT, () => {
      if (active) void reload();
    });
    return () => {
      active = false;
      void unlisten.then((stop) => stop());
    };
  }, [deviceId, reload]);

  return { loaded, error, reload };
}
