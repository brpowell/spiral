import { useEffect } from "react";
import { create } from "zustand";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getConnectedDevices, LIBRARY_HOST_PRESENCE_EVENT } from "@/lib/tauri";
import type { ConnectedDevices } from "@/types/libraryHost";

/**
 * The paired devices connected to the library host right now, app-wide.
 * Preferences › Devices and the sidebar's devices list read it; whichever
 * mounts first calls {@link startConnectedDevices} (or uses
 * {@link useIsDeviceConnected}, which does), and it stays subscribed from
 * then on.
 */
interface ConnectedDevicesState {
  /** Connected device ids. */
  connected: ReadonlySet<string>;
  /** Devices syncing, by id: how far along, 0 to 100. */
  syncing: Readonly<Record<string, number>>;
  /** Whether the first load or event has arrived. */
  loaded: boolean;
}

export const useConnectedDevicesStore = create<ConnectedDevicesState>(() => ({
  connected: new Set(),
  syncing: {},
  loaded: false,
}));

let started: Promise<void> | null = null;

function apply(payload: ConnectedDevices) {
  useConnectedDevicesStore.setState(({ connected }) => ({
    // The same set while no device comes or goes: a sync's progress arrives
    // often, and the device lists needn't render for it.
    connected:
      connected.size === payload.connected.length &&
      payload.connected.every((id) => connected.has(id))
        ? connected
        : new Set(payload.connected),
    syncing: payload.syncing,
    loaded: true,
  }));
}

/**
 * Subscribes to presence changes, then loads the current set. Safe to call
 * any number of times: only the first does anything (unless it failed).
 */
export function startConnectedDevices(): Promise<void> {
  started ??= (async () => {
    // Events that arrive while the load is in flight are newer than it.
    let heardEvent = false;
    let unlisten: UnlistenFn | null = null;
    try {
      unlisten = await listen<ConnectedDevices>(
        LIBRARY_HOST_PRESENCE_EVENT,
        (event) => {
          heardEvent = true;
          apply(event.payload);
        },
      );
      const current = await getConnectedDevices();
      if (!heardEvent) apply(current);
    } catch (error: unknown) {
      // Let a later call try again from scratch.
      unlisten?.();
      started = null;
      console.error("Couldn't load connected devices:", error);
    }
  })();
  return started;
}

/** Whether the paired device `deviceId` is connected right now. */
export function useIsDeviceConnected(deviceId: string): boolean {
  useEffect(() => {
    void startConnectedDevices();
  }, []);
  return useConnectedDevicesStore((state) => state.connected.has(deviceId));
}

/** How far along the device's sync is, 0 to 100; null when it isn't syncing. */
export function useDeviceSyncPercent(deviceId: string): number | null {
  useEffect(() => {
    void startConnectedDevices();
  }, []);
  return useConnectedDevicesStore((state) => state.syncing[deviceId] ?? null);
}

/** For tests: forget the subscription and the set. */
export function resetConnectedDevicesForTests() {
  started = null;
  useConnectedDevicesStore.setState({
    connected: new Set(),
    syncing: {},
    loaded: false,
  });
}
