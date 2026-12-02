import {
  deviceHostFailedPayload,
  devicePairedPayload,
} from "@/lib/toast/toastPayloads";
import { useBackgroundTasksStore } from "@/store/useBackgroundTasksStore";
import type { LibraryHostError } from "@/types/libraryHost";

/** Says a device was paired, after Add device closes. */
export function showDevicePairedToast(name: string | null): void {
  useBackgroundTasksStore.getState().showToast(devicePairedPayload(name));
}

/** Says why devices can't connect, when the host fails to start. */
export function showDeviceHostFailedToast(error: LibraryHostError): void {
  useBackgroundTasksStore
    .getState()
    .showErrorToast(deviceHostFailedPayload(error));
}
