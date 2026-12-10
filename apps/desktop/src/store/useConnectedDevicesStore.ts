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
  /** The ids of the tracks being sent to each device, by its id. */
  downloading: Readonly<Record<string, ReadonlySet<string>>>;
  /** Whether the first load or event has arrived. */
  loaded: boolean;
}

export const useConnectedDevicesStore = create<ConnectedDevicesState>(() => ({
  connected: new Set(),
  syncing: {},
  downloading: {},
  loaded: false,
}));

let started: Promise<void> | null = null;

/**
 * `ids` as a set: `current` itself while they're the same. A sync's progress
 * arrives often, and what reads the sets needn't render for it.
 */
function asSet(
  ids: readonly string[],
  current: ReadonlySet<string> | undefined,
): ReadonlySet<string> {
  return current?.size === ids.length && ids.every((id) => current.has(id))
    ? current
    : new Set(ids);
}

function apply(payload: ConnectedDevices) {
  useConnectedDevicesStore.setState(({ connected, downloading }) => ({
    connected: asSet(payload.connected, connected),
    syncing: payload.syncing,
    downloading: Object.fromEntries(
      Object.entries(payload.downloading).map(([deviceId, trackIds]) => [
        deviceId,
        asSet(trackIds, downloading[deviceId]),
      ]),
    ),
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

const NONE: ReadonlySet<string> = new Set();

/** The ids of the tracks being sent to the device. */
export function useDeviceDownloading(deviceId: string): ReadonlySet<string> {
  useEffect(() => {
    void startConnectedDevices();
  }, []);
  return useConnectedDevicesStore(
    (state) => state.downloading[deviceId] ?? NONE,
  );
}

/** For tests: forget the subscription and the set. */
export function resetConnectedDevicesForTests() {
  started = null;
  useConnectedDevicesStore.setState({
    connected: new Set(),
    syncing: {},
    downloading: {},
    loaded: false,
  });
}
