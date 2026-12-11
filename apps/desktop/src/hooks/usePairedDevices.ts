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

const NONE: readonly PairedDevice[] = [];

/**
 * The devices paired with this library, connected or not, in list order.
 * Empty while `enabled` is false: builds without Devices never ask
 * the backend.
 */
export function usePairedDevices(enabled: boolean): readonly PairedDevice[] {
  const connected = useConnectedDevicesStore((s) => s.connected);
  const paired = usePairedDevicesStore((s) => s.devices);

  useEffect(() => {
    if (!enabled) return;
    void startConnectedDevices();
    void startPairedDevices();
  }, [enabled]);

  // A connected device missing from the list: it connected before its
  // pairing reached the list, or loading the list failed. Load it again,
  // once per change in who is missing.
  const missing = useMemo(() => {
    const known = new Set(paired.map((device) => device.id));
    return [...connected].filter((id) => !known.has(id)).join(",");
  }, [connected, paired]);
  useEffect(() => {
    if (enabled && missing !== "") {
      void refreshPairedDevices();
    }
  }, [enabled, missing]);

  return enabled ? paired : NONE;
}
