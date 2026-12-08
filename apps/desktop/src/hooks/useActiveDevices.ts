import { useEffect, useMemo } from "react";
import {
  startConnectedDevices,
  useConnectedDevicesStore,
} from "@/store/useConnectedDevicesStore";
import {
  refreshPairedDevices,
  startPairedDevices,
  usePairedDevicesStore,
} from "@/store/usePairedDevicesStore";
import type { PairedDevice } from "@/types/libraryHost";

/**
 * The paired devices connected to the library host right now, in list
 * order. Empty while `enabled` is false: builds without Devices never ask
 * the backend.
 */
export function useActiveDevices(enabled: boolean): readonly PairedDevice[] {
  const connected = useConnectedDevicesStore((s) => s.connected);
  const paired = usePairedDevicesStore((s) => s.devices);
  const pairedLoaded = usePairedDevicesStore((s) => s.loaded);

  useEffect(() => {
    if (!enabled) return;
    void startConnectedDevices();
    void startPairedDevices();
  }, [enabled]);

  // A device can connect before its pairing reaches the list: reload it.
  const missing = useMemo(() => {
    const known = new Set(paired.map((device) => device.id));
    return [...connected].filter((id) => !known.has(id)).join(",");
  }, [connected, paired]);
  useEffect(() => {
    if (enabled && pairedLoaded && missing !== "") {
      void refreshPairedDevices();
    }
  }, [enabled, pairedLoaded, missing]);

  return useMemo(
    () => (enabled ? paired.filter((device) => connected.has(device.id)) : []),
    [enabled, paired, connected],
  );
}
