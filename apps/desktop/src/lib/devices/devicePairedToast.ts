import { devicePairedPayload } from "@/lib/toast/toastPayloads";
import { useBackgroundTasksStore } from "@/store/useBackgroundTasksStore";

/** Says a device was paired, after Add device closes. */
export function showDevicePairedToast(name: string | null): void {
  useBackgroundTasksStore.getState().showToast(devicePairedPayload(name));
}
