import { t } from "@/lib/i18n/i18n";
import {
  useBackgroundTasksStore,
  type BackgroundTaskRunContext,
} from "@/store/useBackgroundTasksStore";
import {
  startConnectedDevices,
  useConnectedDevicesStore,
} from "@/store/useConnectedDevicesStore";
import {
  startPairedDevices,
  usePairedDevicesStore,
} from "@/store/usePairedDevicesStore";

function syncPercent(deviceId: string): number | undefined {
  return useConnectedDevicesStore.getState().syncing[deviceId];
}

/** The running toast's options, shared with Toast Lab. */
export function deviceSyncToastOptions(
  deviceId: string,
  run: (ctx: BackgroundTaskRunContext) => Promise<void>,
) {
  return {
    key: `device-sync-${deviceId}`,
    label: t("toasts:devices.syncing"),
    progressDisplay: "bar" as const,
    run,
  };
}

/** Shows a device's sync until it ends, or the device goes away. */
function showDeviceSyncToast(
  deviceId: string,
  signal: AbortSignal,
  onEnd: () => void,
): void {
  useBackgroundTasksStore.getState().runInBackground(
    deviceSyncToastOptions(
      deviceId,
      (ctx) =>
        new Promise<void>((resolve) => {
          ctx.dismissSilently();
          const unsubscribes: (() => void)[] = [];
          let ended = false;
          const update = () => {
            if (ended) return;
            const percent = syncPercent(deviceId);
            if (percent === undefined || signal.aborted) {
              ended = true;
              unsubscribes.forEach((unsubscribe) => unsubscribe());
              signal.removeEventListener("abort", update);
              onEnd();
              resolve();
              return;
            }
            const device = usePairedDevicesStore
              .getState()
              .devices.find(({ id }) => id === deviceId);
            if (device) ctx.setDetail(device.name);
            ctx.setProgress(percent, 100);
          };
          unsubscribes.push(
            useConnectedDevicesStore.subscribe(update),
            usePairedDevicesStore.subscribe(update),
          );
          signal.addEventListener("abort", update);
          update();
        }),
    ),
  );
}

/**
 * Shows a background toast for each device syncing, for just as long as its
 * page's header says it is. Returns a function that stops.
 */
export function startDeviceSyncToasts(): () => void {
  const stopping = new AbortController();
  const shown = new Set<string>();

  const check = () => {
    for (const deviceId of Object.keys(
      useConnectedDevicesStore.getState().syncing,
    )) {
      if (shown.has(deviceId)) continue;
      shown.add(deviceId);
      showDeviceSyncToast(deviceId, stopping.signal, () => {
        shown.delete(deviceId);
      });
    }
  };

  const unsubscribe = useConnectedDevicesStore.subscribe(check);
  void startPairedDevices();
  void startConnectedDevices();
  check();

  return () => {
    unsubscribe();
    stopping.abort();
  };
}
