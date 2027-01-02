import { listen } from "@tauri-apps/api/event";
import {
  LIBRARY_HOST_LISTENS_EVENT,
  type DeviceListenCounters,
} from "@/lib/tauri";
import { usePlayerStore } from "@/store/usePlayerStore";
import { usePopularityStore } from "@/store/usePopularityStore";

/** Show the plays a device just sent: new counters on their tracks, and fresh scores. */
export function applyDeviceListens(changed: DeviceListenCounters[]): void {
  // Skips move popularity scores without touching a counter.
  usePopularityStore.getState().invalidate();
  const byId = new Map(changed.map((c) => [c.trackId, c]));
  const { library, updateTracksInLibrary } = usePlayerStore.getState();
  updateTracksInLibrary(
    library.flatMap((track) => {
      const counters = byId.get(track.id);
      if (!counters) return [];
      const { playCount, lastPlayedAt } = counters;
      return [{ ...track, playCount, lastPlayedAt }];
    }),
  );
}

/** Follow plays arriving from devices. Returns the function that stops. */
export function startDeviceListens(): () => void {
  const unlisten = listen<DeviceListenCounters[]>(
    LIBRARY_HOST_LISTENS_EVENT,
    (event) => applyDeviceListens(event.payload),
  );
  return () => {
    void unlisten.then((stop) => stop());
  };
}
