import { useEffect } from "react";
import { create } from "zustand";
import { getDevicesAvailable } from "@/lib/tauri";

/**
 * Whether this build ships Settings › Devices, as the backend decides (debug
 * builds, or a release built with `SPIRAL_ENABLE_DEVICES`). There is no
 * frontend flag for it, so the UI never shows what the backend refuses.
 */
interface DevicesAvailableState {
  /** False until the backend says otherwise, so a release never flashes it. */
  available: boolean;
}

export const useDevicesAvailableStore = create<DevicesAvailableState>(() => ({
  available: false,
}));

let loading: Promise<void> | null = null;

/** Asks the backend once; the answer is fixed for the build. */
export function loadDevicesAvailable(): Promise<void> {
  loading ??= getDevicesAvailable()
    .then((available) => useDevicesAvailableStore.setState({ available }))
    .catch((error: unknown) => {
      // Let a later call ask again.
      loading = null;
      console.error("Couldn't check whether devices are available:", error);
    });
  return loading;
}

/** Whether to show Settings › Devices. Loads the answer on first use. */
export function useDevicesAvailable(): boolean {
  useEffect(() => {
    void loadDevicesAvailable();
  }, []);
  return useDevicesAvailableStore((state) => state.available);
}

/** For tests: forget the answer. */
export function resetDevicesAvailableForTests() {
  loading = null;
  useDevicesAvailableStore.setState({ available: false });
}
