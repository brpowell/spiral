import { create } from "zustand";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { sortDevices } from "@/lib/devices/libraryHost";
import { LIBRARY_HOST_DEVICES_EVENT, listPairedDevices } from "@/lib/tauri";
import type { PairedDevice } from "@/types/libraryHost";

/**
 * The devices paired with this library, app-wide, in list order. The sidebar
 * reads it to name the connected devices; {@link startPairedDevices} loads it
 * and reloads whenever a device is paired, renamed or revoked.
 */
interface PairedDevicesState {
  devices: readonly PairedDevice[];
  loaded: boolean;
}

export const usePairedDevicesStore = create<PairedDevicesState>(() => ({
  devices: [],
  loaded: false,
}));

let started: Promise<void> | null = null;
/** Bumped by each reload so an older answer can't overwrite a newer one. */
let generation = 0;

/** Loads the paired devices again. Failures keep the last list. */
export async function refreshPairedDevices(): Promise<void> {
  const mine = ++generation;
  try {
    const devices = sortDevices(await listPairedDevices());
    if (mine === generation) {
      usePairedDevicesStore.setState({ devices, loaded: true });
    }
  } catch (error: unknown) {
    console.error("Couldn't load paired devices:", error);
  }
}

/**
 * Subscribes to device-list changes, then loads the list. Safe to call any
 * number of times: only the first does anything (unless it failed).
 */
export function startPairedDevices(): Promise<void> {
  started ??= (async () => {
    let unlisten: UnlistenFn | null = null;
    try {
      unlisten = await listen(LIBRARY_HOST_DEVICES_EVENT, () => {
        void refreshPairedDevices();
      });
      await refreshPairedDevices();
    } catch (error: unknown) {
      // Let a later call try again from scratch.
      unlisten?.();
      started = null;
      console.error("Couldn't subscribe to paired devices:", error);
    }
  })();
  return started;
}

/** For tests: forget the subscription and the list. */
export function resetPairedDevicesForTests() {
  started = null;
  generation = 0;
  usePairedDevicesStore.setState({ devices: [], loaded: false });
}
