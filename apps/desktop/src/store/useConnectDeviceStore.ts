import { create } from "zustand";

/**
 * Whether the app-wide Connect a Device dialog is open. File → Connect a
 * Device and Settings › Devices both open the same dialog, so only one
 * pairing window is ever up.
 */
interface ConnectDeviceState {
  open: boolean;
}

export const useConnectDeviceStore = create<ConnectDeviceState>(() => ({
  open: false,
}));

export function openConnectDevice(): void {
  useConnectDeviceStore.setState({ open: true });
}

export function closeConnectDevice(): void {
  useConnectDeviceStore.setState({ open: false });
}
